//! Interactive comparison and restartable local descriptor extraction.
use super::*;
use tidy_catalog::{
    analysis::{trials::TrialChoice, AnalysisEdit, Frame, Profile},
    decisions::Query,
};
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
static GPU: LazyLock<Mutex<Option<gpu::Gpu>>> = LazyLock::new(|| Mutex::new(gpu::Gpu::new().ok()));

pub(super) fn backend(request: &Value) -> Result<(&'static str, Profile)> {
    match field(request, "profile")? {
        "cpu" => Ok(("cpu", Profile::default())),
        "gpu" => {
            #[cfg(windows)]
            if GPU.lock().is_ok_and(|g| g.is_some()) {
                return Ok((
                    "gpu",
                    Profile {
                        model_id: "d3d11-spatial-edges-v1".into(),
                        preprocessing_rev: "oriented-luma512-triangle64-v1".into(),
                    },
                ));
            }
            Ok(("cpu_fallback", Profile::default()))
        }
        _ => bail!("未知分析方式"),
    }
}

fn descriptor(img: &image::GrayImage, hardware: bool) -> Option<Vec<f32>> {
    if !hardware {
        return Some(Vec::new());
    }
    #[cfg(windows)]
    {
        let mut slot = GPU.lock().ok()?;
        if let Ok(out) = slot.as_mut()?.descriptor(img) {
            return Some(out);
        }
        *slot = None;
    }
    #[cfg(not(windows))]
    let _ = img;
    None
}

#[cfg(test)]
pub(super) fn read_frame(path: &Path, hardware: bool) -> Result<Option<Frame>> {
    read_frame_live(path, hardware, || true)
}

pub(super) fn read_frame_live(
    path: &Path,
    hardware: bool,
    live: impl Fn() -> bool,
) -> Result<Option<Frame>> {
    // Hand the decoder to interactive requests first, including rule-only
    // CPU and D3D11 analysis that does not run through the semantic worker.
    crate::vision::yield_to_preview(&live)?;
    let _permit = ImagePermit::background_while(live).context("分析已停止")?;
    let src = match thumb::decode_analysis(path, 512) {
        Ok(src) => src,
        Err(e) if e.is::<rayon::ThreadPoolBuildError>() => return Err(e),
        Err(_) => return Ok(None),
    };
    let img = if src.width().max(src.height()) > 512 {
        src.thumbnail(512, 512)
    } else {
        src
    }
    .into_luma8();
    let embedding = descriptor(&img, hardware).context("GPU 已断开")?;
    Ok(Some(Frame {
        width: img.width(),
        height: img.height(),
        luma: img.into_raw(),
        orientation: 1,
        device: crate::scanner::camera_label(path),
        embedding,
    }))
}

/// Decoded originals are never retained. A choice requires successful, current
/// previews of the *whole* group, even if the webview sent only a winner.
#[derive(Default)]
pub(super) struct BlindPreviews {
    groups: VecDeque<PreviewGroup>,
}
mod motion_blind;
enum Viewed {
    Cover(StaticSource, String),
    Motion(motion_blind::Inputs),
}

/// Resolve identities with the catalog held. Hash the open handle only after
/// releasing the registry, and retain it through decoding or vote commit.
#[derive(Clone, PartialEq, Eq)]
struct StaticSource {
    path: PathBuf,
    digest: String,
    bytes: u64,
}
impl StaticSource {
    fn resolve(cat: &Catalog, asset_id: &str, asset_rev: i64) -> Result<Self> {
        let asset = cat.asset(asset_id)?;
        ensure!(
            asset.asset_rev == asset_rev && asset.state == "complete",
            "静态主图版本已变化"
        );
        let member = asset
            .members
            .iter()
            .find(|m| matches!(m.role.as_str(), "photo" | "still" | "embedded" | "raw"))
            .context("缺少静态主图")?;
        Ok(Self {
            path: cat.file_path(&member.file_id)?,
            digest: cat.file_digest(&member.file_id)?,
            bytes: member.bytes.try_into()?,
        })
    }

    fn lock(&self) -> Result<std::fs::File> {
        crate::vision::verified_live(&self.path, &self.digest, self.bytes, &|| true)
    }
}
struct PreviewGroup {
    group: (String, String),
    revisions: HashMap<String, (i64, Viewed)>,
}
impl BlindPreviews {
    fn remember(&mut self, req: &Value, rev: Viewed) -> Result<()> {
        let group = (
            field(req, "trial_id")?.to_owned(),
            field(req, "group_id")?.to_owned(),
        );
        // Late decodes after a skip must not evict the active group's proof.
        let prior = self
            .groups
            .iter()
            .position(|p| p.group == group)
            .and_then(|i| self.groups.remove(i));
        self.groups
            .push_front(prior.unwrap_or_else(|| PreviewGroup {
                group,
                revisions: HashMap::new(),
            }));
        self.groups.truncate(4);
        let current = self.groups.front_mut().context("缺少盲评预览")?;
        let asset = field(req, "asset_id")?;
        ensure!(
            current.revisions.len() < 1024 || current.revisions.contains_key(asset),
            "盲评组超出上限"
        );
        current
            .revisions
            .insert(asset.into(), (value(req, "asset_rev")?, rev));
        Ok(())
    }
}

fn choose(req: &Value) -> Result<Value> {
    let registry = state()?;
    let mut dynamic = vec![];
    let mut covers = vec![];
    registry.session(req)?;
    let choice: TrialChoice = value(req, "choice")?;
    let session = registry.current.as_ref().context("图库已关闭")?;
    if matches!(choice.action.as_str(), "choose" | "none") {
        let previews = session
            .blind
            .groups
            .iter()
            .find(|p| p.group.0 == choice.trial_id && p.group.1 == choice.group_id)
            .context("请先完整查看当前盲评组")?;
        let trial = session
            .catalog
            .trial_list()?
            .into_iter()
            .find(|t| t.trial_id == choice.trial_id)
            .context("缺少试验")?;
        let group = trial
            .groups
            .into_iter()
            .find(|g| g.group_id == choice.group_id)
            .context("盲评组已失效")?;
        for r in group.members {
            let (version, stamp) = previews
                .revisions
                .get(&r.asset_id)
                .context("请先查看全组原片")?;
            ensure!(*version == r.asset_rev, "预览版本无效");
            match (trial.motion, stamp) {
                (false, Viewed::Cover(source, s)) => covers.push((r, source.clone(), s.clone())),
                (true, Viewed::Motion(input)) => {
                    dynamic.push((r, input.clone()));
                }
                _ => bail!("请核对全组盲评所需的全部画面"),
            }
        }
    }
    let (_held, _held_covers);
    let mut registry = if dynamic.is_empty() && covers.is_empty() {
        registry
    } else {
        drop(registry);
        _held_covers = covers
            .iter()
            .map(|(_, source, stamp)| {
                let guard = source.lock()?;
                ensure!(
                    crate::scanner::revision(&source.path, None)? == *stamp,
                    "预览已失效，请重新查看全组原片"
                );
                Ok(guard)
            })
            .collect::<Result<Vec<_>>>()?;
        _held = dynamic
            .iter()
            .map(|(_, i)| i.lock())
            .collect::<Result<Vec<_>>>()?;
        state()?
    };
    registry.session(req)?;
    let session = registry.current.as_mut().context("图库已关闭")?;
    for (r, source, _) in covers {
        ensure!(
            StaticSource::resolve(&session.catalog, &r.asset_id, r.asset_rev)? == source,
            "静态原件已变化"
        );
    }
    for (r, i) in dynamic {
        ensure!(
            motion_blind::Inputs::resolve(&session.catalog, &r)? == i,
            "动态原件已变化"
        );
    }
    Ok(to_value(
        session
            .catalog
            .trial_choice(field(req, "operation_id")?, &choice)?,
    )?)
}

fn crop(req: &Value) -> Result<Value> {
    let (x, y, zoom): (f64, f64, f64) = (value(req, "x")?, value(req, "y")?, value(req, "zoom")?);
    ensure!(
        (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) && (1.0..=16.0).contains(&zoom),
        "比较范围无效"
    );
    let _permit = ImagePermit::acquire();
    let source = if req.get("trial_id").is_some() {
        let reg = state()?;
        Some(StaticSource::resolve(
            &reg.session(req)?.catalog,
            field(req, "asset_id")?,
            value(req, "asset_rev")?,
        )?)
    } else {
        None
    };
    let _held = source.as_ref().map(StaticSource::lock).transpose()?;
    let path = match source.as_ref() {
        Some(s) => s.path.clone(),
        None => preview_path(&*state()?, req)?,
    };
    let rev = crate::scanner::revision(&path, None)?;
    let limit = if req.get("trial_id").is_some() {
        ensure!(zoom == 1.0, "完整组盲评必须查看整张照片");
        512
    } else {
        1600
    };
    let mut src = thumb::decode_original(&path, (f64::from(limit) * zoom) as u32)?;
    let window = |n: u32, c: f64| {
        let size = (f64::from(n) / zoom).round().max(1.0) as u32;
        let start = (f64::from(n) * c - f64::from(size) * 0.5)
            .round()
            .clamp(0.0, f64::from(n - size));
        (start as u32, size)
    };
    if zoom > 1.0 {
        let (left, w) = window(src.width(), x);
        let (top, h) = window(src.height(), y);
        src = src.crop(left, top, w, h);
    }
    let bytes = thumb::encode_resized(src, limit)?;
    ensure!(
        preview_path(&*state()?, req)? == path && crate::scanner::revision(&path, None)? == rev,
        "原件已变化，请重新加载"
    );
    if let Some(source) = source {
        let mut registry = state()?;
        ensure!(
            StaticSource::resolve(
                &registry.session(req)?.catalog,
                field(req, "asset_id")?,
                value(req, "asset_rev")?
            )? == source,
            "静态原件已变化"
        );
        registry
            .current
            .as_mut()
            .context("图库已关闭")?
            .blind
            .remember(req, Viewed::Cover(source, rev))?;
    }
    Ok(Value::String(base64_jpeg(bytes)))
}

fn update<T>(req: &Value, f: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
    let mut registry = state()?;
    registry.session(req)?;
    f(&mut registry.current.as_mut().context("图库已关闭")?.catalog)
}

// Direct tests bypass Tauri's registration step.
#[cfg(test)]
pub(super) fn handle(req: &Value, action: &str, emit: impl Fn(u64)) -> Result<Value> {
    handle_queued(req, action, Progress::pending_publish(req)?, emit)
}

pub(super) fn handle_queued(
    req: &Value,
    action: &str,
    pending: Option<Progress>,
    emit: impl Fn(u64),
) -> Result<Value> {
    let ready = || pending.as_ref().is_none_or(Progress::live);
    ensure!(ready(), "任务在排队时已停止");
    let op = || field(req, "operation_id");
    if action == "analysis_crop" {
        if req["motion"] == true {
            return motion_blind::preview(req);
        }
        return crop(req);
    }
    state()?.session(req)?;
    ensure!(ready(), "任务在排队时已停止");
    match action {
        "trial_open" => {
            return update(req, |cat| {
                let plan = value(req, "plan")?;
                Ok(to_value(if req["motion"] == true {
                    cat.trial_open_motion(op()?, &plan)?
                } else {
                    cat.trial_open(op()?, &plan)?
                })?)
            })
        }
        "trial_list" => return update(req, |cat| Ok(to_value(cat.trial_list()?)?)),
        "trial_choice" => return choose(req),
        "trial_report" => {
            let control = pending.context("缺少报告任务令牌")?;
            let trial_id = field(req, "trial_id")?;
            let profile = Profile::default();
            let trial = update(req, |cat| {
                ensure!(control.live(), "已停止，尚未生成报告");
                cat.trial_list()?
                    .into_iter()
                    .find(|t| t.trial_id == trial_id)
                    .context("未找到试验")
            })?;
            ensure!(
                !trial.motion
                    && trial.split == "dev"
                    && matches!(trial.state.as_str(), "sealed" | "consumed"),
                "仅支持已封存的开发集"
            );
            if trial.state == "sealed" {
                // Freeze the same CPU baseline even when interactive analysis used D3D.
                for (i, r) in trial.groups.iter().flat_map(|g| &g.members).enumerate() {
                    ensure!(control.live(), "已停止，尚未生成报告");
                    if let Some(task) = update(req, |cat| {
                        let current = cat.asset(&r.asset_id)?;
                        ensure!(
                            current.asset_rev == r.asset_rev && current.decision != "reject",
                            "成员已变更，请重新核对"
                        );
                        cat.analysis_task(
                            &Revision {
                                decision_rev: current.decision_rev,
                                ..r.clone()
                            },
                            &profile,
                        )
                    })? {
                        let frame = read_frame_live(&task.path, false, || control.live())?;
                        ensure!(control.live(), "已停止，尚未生成报告");
                        update(req, |cat| cat.finish_analysis(&task, frame.as_ref()))?;
                    }
                    if i % 10 == 0 {
                        emit(i as u64 + 1);
                    }
                }
                ensure!(control.live(), "已停止，尚未生成报告");
            }
            return update(req, |cat| {
                ensure!(control.live(), "已停止，尚未生成报告");
                Ok(to_value(cat.trial_report(trial_id, &profile)?)?)
            });
        }
        _ => {}
    }
    if action == "analysis_edit" {
        let edit: AnalysisEdit = value(req, "edit")?;
        let (reply, purge) = update(req, |cat| {
            let seq = cat.review_analysis(op()?, &edit)?;
            Ok((
                seq,
                (edit.action == "clear").then(|| local_vision::clear(cat)),
            ))
        })?;
        if edit.action != "resume" {
            let mut registry = state()?;
            registry.session(req)?;
            review::invalidate(
                registry.current.as_mut().context("请重新打开图库")?,
                edit.action == "clear",
            )?;
        }
        if let Some(data) = purge {
            data.and_then(local_vision::purge)
                .context("已使旧缓存失效，磁盘清理未完成")?;
        }
        return Ok(json!(reply));
    }
    let (mut name, mut profile) = backend(req)?;
    if action == "analysis_train" {
        let mut registry = state()?;
        registry.session(req)?;
        let session = registry.current.as_mut().context("图库已关闭")?;
        let result = session
            .catalog
            .train_analysis(op()?, value(req, "seq")?, &profile)?;
        review::invalidate(session, false)?;
        return Ok(to_value(result)?);
    }
    let query: Query = value(req, "query")?;
    if action == "vision_selection" {
        let selected: Vec<Revision> = value(req, "selected")?;
        return update(req, |cat| {
            Ok(to_value(
                cat.vision_selection(&query, &profile, &selected)?,
            )?)
        });
    }
    if action == "vision_swap" {
        let selected: Vec<Revision> = value(req, "selected")?;
        return update(req, |cat| {
            Ok(to_value(cat.vision_swap(
                &query,
                &profile,
                field(req, "snapshot_id")?,
                &selected,
            )?)?)
        });
    }
    if action == "analyze" {
        let control = pending.context("缺少分析任务令牌")?;
        let rows = update(req, |cat| {
            ensure!(control.live(), "任务在排队时已停止");
            Ok(cat
                .matching(&query)?
                .into_iter()
                .map(|a| Revision {
                    asset_id: a.asset_id,
                    asset_rev: a.asset_rev,
                    decision_rev: a.decision_rev,
                })
                .collect::<Vec<_>>())
        })?;
        let mut last = None::<Instant>;
        let mut count = 0;
        while count < rows.len() && control.live() {
            if let Some(task) = update(req, |cat| cat.analysis_task(&rows[count], &profile))? {
                let frame = match read_frame_live(&task.path, name == "gpu", || control.live()) {
                    Ok(f) => f,
                    Err(_) if !control.live() => break,
                    Err(e) if e.is::<rayon::ThreadPoolBuildError>() => return Err(e),
                    Err(_) if name == "gpu" => {
                        // Reprocess the same query in a separate cache namespace on device loss.
                        name = "cpu_fallback";
                        profile = Profile::default();
                        count = 0;
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                if !control.live() {
                    break;
                }
                update(req, |cat| cat.finish_analysis(&task, frame.as_ref()))?;
            }
            count += 1;
            if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(120)) {
                emit(count as u64);
                last = Some(Instant::now());
            }
        }
        if !control.live() {
            update(req, |cat| {
                cat.review_analysis(
                    &id(),
                    &AnalysisEdit {
                        action: "pause".into(),
                        seq: cat.change_seq()?,
                        revisions: vec![],
                        choice: None,
                        elapsed_ms: None,
                    },
                )
            })?;
        }
    } else {
        ensure!(action == "suggestions", "未知分析命令")
    }
    let mut data = update(req, |cat| {
        Ok(to_value(cat.vision_candidates(&query, &profile)?)?)
    })?;
    data["backend"] = json!(name);
    data["model_id"] = json!(profile.model_id);
    Ok(data)
}

#[test]
fn queued_analysis_cancellation_survives_worker_dispatch() -> Result<()> {
    for action in ["analyze", "trial_report"] {
        let session = id();
        let op = id();
        let request = json!({"action":action, "session":session, "operation_id":op});
        let pending = Progress::pending_publish(&request)?;
        assert!(Progress::pending_publish(&request).is_err());
        catalog_cancel(session.clone(), op.clone(), None).map_err(anyhow::Error::msg)?;
        // The token must stop dispatch before it even needs an open catalog.
        let error = handle_queued(&request, action, pending, |_| panic!("unexpected progress"))
            .unwrap_err();
        assert_eq!(error.to_string(), "任务在排队时已停止");
        assert!(catalog_cancel(session, op, None).is_err());
    }
    Ok(())
}

#[test]
fn late_preview_after_skipping_does_not_discard_the_next_group() -> Result<()> {
    let mut cache = BlindPreviews::default();
    for (g, a) in [("current", "1"), ("previous", "2"), ("current", "3")] {
        cache.remember(
            &json!({"trial_id":"t","group_id":g,"asset_id":a,"asset_rev":1}),
            Viewed::Cover(
                StaticSource {
                    path: "test.jpg".into(),
                    digest: id(),
                    bytes: 1,
                },
                id(),
            ),
        )?;
    }
    assert_eq!(cache.groups.front().unwrap().revisions.len(), 2);
    Ok(())
}

#[test]
fn real_pixels_without_placeholders() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("fixture.jpg");
    std::fs::write(&file, b"invalid jpeg")?;
    assert!(read_frame(&file, false)?.is_none());
    image::RgbImage::from_pixel(1536, 768, image::Rgb([90, 120, 90])).save(&file)?;
    let f = read_frame(&file, false)?.context("decode")?;
    assert_eq!((f.width, f.height), (512, 256));
    assert!(f.embedding.is_empty());
    let video = temp.path().join("fixture.mp4");
    std::fs::copy(&file, &video)?;
    assert!(read_frame(&video, false)?.is_none());
    assert!(backend(&json!({"profile":"unknown"})).is_err());
    assert!(crop(&json!({"zoom":32,"x":0.5,"y":0.5})).is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "measures native uncached decoder latency on a D3D11 workstation"]
fn compare_interactive_latency() -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("generated.jpg");
    image::RgbImage::from_fn(1280, 800, |x, y| {
        image::Rgb([(x / 5) as u8, (y / 3) as u8, ((x + y) / 8) as u8])
    })
    .save(&path)?;
    let sample = || -> Result<()> {
        let _p = ImagePermit::acquire();
        let image = thumb::decode_original(&path, 800)?;
        let bytes = thumb::encode_resized(image, 800)?;
        ensure!(bytes.len() > 1024, "empty output");
        Ok(())
    };
    sample()?;
    ensure!(
        read_frame(&path, true)?.is_some_and(|f| f.embedding.len() == 192),
        "D3D11 required"
    );
    for (n, gap_ms) in [(24usize, 0u64), (100, 16)] {
        for (mode, hardware) in [("idle", None), ("cpu", Some(false)), ("gpu", Some(true))] {
            let mut times = Vec::new();
            let finished = AtomicBool::new(false);
            let count = AtomicUsize::new(0);
            let mut completed = 0;
            let start = Instant::now();
            std::thread::scope(|scope| -> Result<()> {
                let worker = scope.spawn(|| -> Result<()> {
                    if let Some(hardware) = hardware {
                        while !finished.load(Ordering::Acquire) {
                            ensure!(read_frame(&path, hardware)?.is_some(), "decode failure");
                            count.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Ok(())
                });
                let run = (|| -> Result<()> {
                    for _ in 0..n {
                        if gap_ms > 0 {
                            std::thread::sleep(Duration::from_millis(gap_ms));
                        }
                        let t = Instant::now();
                        sample()?;
                        times.push(t.elapsed().as_millis());
                    }
                    Ok(())
                })();
                completed = count.load(Ordering::Acquire);
                finished.store(true, Ordering::Release);
                worker.join().expect("background worker")?;
                run
            })?;
            times.sort_unstable();
            eprintln!(
                "latency {mode} n={n} gap={gap_ms}ms p50={}ms p95={}ms in_window={completed} analyzed={} elapsed={}ms",
                times[n / 2 - 1],
                times[(n * 95).div_ceil(100) - 1],
                count.load(Ordering::Relaxed),
                start.elapsed().as_millis()
            );
            ensure!(
                gap_ms == 0 || hardware.is_none() || completed > 0,
                "no rule analysis completed between previews"
            );
        }
    }
    Ok(())
}
