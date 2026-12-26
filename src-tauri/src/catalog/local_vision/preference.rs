//! Native-only orchestration. IPC carries a revision and the report the
//! user actually saw, never labels, coefficients, paths or scores.
use super::*;
use tidy_catalog::analysis::{preference::Gate, Profile};

fn gate(req: &Value) -> Result<Gate> {
    Ok(Gate {
        seq: value(req, "seq")?,
        model_key: field(req, "model_key")?.to_owned(),
        report_digest: field(req, "report_digest")?.to_owned(),
    })
}

pub(super) fn handle(
    req: &Value,
    action: &str,
    progress: Option<Progress>,
    emit: impl Fn(u64),
) -> Result<Value> {
    let test = action == "preference_test";
    if !test && action != "preference_fit" {
        let mut r = state()?;
        r.session(req)?;
        let s = r.current.as_mut().context("会话已关闭")?;
        if action == "preference_status" {
            return Ok(to_value(s.catalog.preference_status()?)?);
        }
        let op = field(req, "operation_id")?;
        let result = match action {
            "preference_activate" => s.catalog.preference_activate(op, &gate(req)?)?,
            "preference_rollback" => s.catalog.preference_rollback(op, &gate(req)?)?,
            "preference_forget" => s.catalog.preference_forget(op, value(req, "seq")?)?,
            _ => bail!("未知偏好操作"),
        };
        review::invalidate(s, false)?;
        return Ok(to_value(result)?);
    }
    let _single = INFERENCE
        .try_lock()
        .map_err(|_| anyhow::anyhow!("另一项推理仍在运行"))?;
    let progress = progress.context("任务未登记")?;
    let (job, assets, pack) = {
        let mut r = state()?;
        r.session(req)?;
        let s = r.current.as_mut().context("会话已关闭")?;
        let c = &s.catalog;
        let seq = value::<i64>(req, "seq")?;
        ensure!(c.change_seq()? == seq, "请重新加载图库");
        let (paused, fence) = c.analysis_generation()?;
        ensure!(!paused && progress.live(), "请恢复分析并重新开始");
        let semantic = if test {
            ensure!(req["real_events"] == true, "请确认使用独立真实测试事件");
            let g = gate(req)?;
            let status = c.preference_status()?;
            let run = status.candidate.context("候选已失效")?;
            ensure!(
                run.current
                    && run.report_digest == g.report_digest
                    && run.model_key == g.model_key
                    && run.test.is_none(),
                "候选或报告已变化"
            );
            ensure!(
                status.compressed_groups >= 100 && status.compressed_events >= 30,
                "独立压缩组或事件不足"
            );
            run.branch == "semantic"
        } else {
            match field(req, "branch")? {
                "technical" => false,
                "semantic" => true,
                _ => bail!("未知训练分支"),
            }
        };
        let generation = c.vision_clear_generation()?;
        let pack = if semantic || c.preference_contract()?.is_some() {
            let loaded = s.vision.loaded.clone().context("请先配置离线语义包")?;
            ensure!(field(req, "revision")? == s.vision.revision, "推理包已变化");
            Some((
                loaded,
                s.vision.cuda,
                cache_root(c)?,
                c.library_id().to_owned(),
                c.epoch().to_owned(),
            ))
        } else {
            None
        };
        (
            Job {
                req,
                progress: &progress,
                seq,
                fence,
                generation,
                revision: s.vision.revision.clone(),
            },
            c.preference_inputs(test)?,
            pack,
        )
    };
    let profile = Profile::default();
    for (i, a) in assets.iter().enumerate() {
        let revision = Revision {
            asset_id: a.asset_id.clone(),
            asset_rev: a.asset_rev,
            decision_rev: a.decision_rev,
        };
        // A same-length rewrite can retain the cache timestamp. Check even
        // cache hits against the managed file's digest outside the registry.
        // Missing locations are handled by analysis_task, which evicts stale
        // descriptors without removing the member from the reference set.
        let source = job.inspect(|c| {
            let Some(member) = a.members.iter().find(|m| {
                matches!(m.role.as_str(), "photo" | "still" | "embedded" | "raw")
                    && a.state == "complete"
            }) else {
                return Ok(None);
            };
            let Ok(path) = c.file_path(&member.file_id) else {
                return Ok(None);
            };
            Ok(Some((
                path,
                c.file_digest(&member.file_id)?,
                u64::try_from(member.bytes)?,
            )))
        })?;
        let _held = source
            .as_ref()
            .map(|(path, sha, bytes)| {
                crate::vision::verified_live(path, sha, *bytes, &|| job.live())
            })
            .transpose()?;
        if let Some(task) = job.inspect(|c| c.analysis_task(&revision, &profile))? {
            ensure!(
                source
                    .as_ref()
                    .is_some_and(|(path, _, _)| path == &task.path),
                "主图已变化，请刷新图库"
            );
            job.yield_to_preview()?;
            let frame =
                super::super::analysis::read_frame_live(&task.path, false, || job.progress.live())?;
            job.inspect(|c| c.finish_analysis(&task, frame.as_ref()))?;
        }
        if i % 10 == 0 || i + 1 == assets.len() {
            emit((i + 1) as u64);
        }
    }
    let features = if let Some((pack, cuda, root, library, epoch)) = &pack {
        pack.recheck()?;
        let cache = Cache::open(root, library, epoch, job.generation)?;
        let mut work = Work {
            job: job.clone(),
            cache,
            pack,
            engine: Runner::new(pack, *cuda),
            hits: 0,
            retry: false,
        };
        let mut map = Features::new();
        // Bound open handles. If the execution provider changes, discard the
        // partial pass instead of combining representations from two lanes.
        for chunk in assets.chunks(16) {
            let members = chunk
                .iter()
                .filter(|a| a.state == "complete" && still(a).is_some())
                .collect::<Vec<_>>();
            if members.is_empty() {
                continue;
            }
            let base = assets.len() + map.len();
            match work.group(&members, &emit, base) {
                Ok(values) => map.extend(values),
                Err(e) if e.is::<DeviceFailure>() => bail!("推理后端不可用，请重新核对配置"),
                Err(_) => {
                    for a in members {
                        ensure!(job.live(), "推理已中止");
                        if let Ok(values) = work.group(&[a], &emit, assets.len() + map.len()) {
                            map.extend(values);
                        }
                    }
                }
            }
        }
        ensure!(job.live(), "任务已停止");
        pack.recheck()?;
        Some(map)
    } else {
        None
    };
    let features = features.as_ref();
    let cancelled = || !progress.live();
    let result = if test {
        let g = gate(req)?;
        job.inspect(|c| c.preference_test(&g, features, cancelled))?
    } else {
        let training_features = features.filter(|_| req["branch"] == "semantic");
        let prepared = job.inspect(|c| c.preference_prepare(job.seq, training_features))?;
        let fitted = prepared.fit(|| !job.live())?;
        job.inspect(|c| c.preference_finish(fitted, features, cancelled))?
    };
    Ok(to_value(result)?)
}
