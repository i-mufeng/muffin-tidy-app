//! Session-scoped offline candidate review. No access to publication operations.
use super::*;
mod preference;
use crate::vision::{
    cache::{Cache, Hit, Key},
    encoder::Pack,
    pixels::{Original, POLICY},
    DeviceFailure, Runner,
};
use tidy_catalog::{
    analysis::{
        semantic::{diversify, Embedding, Features, Strategy},
        shortlist::CandidateGroup,
    },
    decisions::{Asset, Query},
};
static INFERENCE: Mutex<()> = Mutex::new(());
static CACHE: OnceLock<PathBuf> = OnceLock::new();
pub(super) fn set_cache(root: PathBuf) {
    let _ = CACHE.set(root);
}
pub(super) fn cache_root(c: &Catalog) -> Result<PathBuf> {
    let root = CACHE.get().context("应用缓存目录不可用")?;
    let path = tidy_core::paths::resolve(root)?;
    ensure!(
        independent(&path, c.root()) && independent(&path, c.media()),
        "缓存目录与图库不独立"
    );
    Ok(path)
}
pub(super) fn clear(cat: &Catalog) -> Result<(PathBuf, String, String, i64)> {
    Ok((
        cache_root(cat)?,
        cat.library_id().into(),
        cat.epoch().into(),
        cat.vision_clear_generation()?,
    ))
}
pub(super) fn purge(data: (PathBuf, String, String, i64)) -> Result<()> {
    let (root, library, epoch, generation) = data;
    Cache::clear(&root, &library, &epoch, generation)
}

// Keep semantic score evidence on this native session only. A review can
// consume exactly the candidates visible in that projection, never UI scores.
struct Projection {
    seq: i64,
    fence: i64,
    snapshot: String,
    scores: HashMap<String, Option<f64>>,
}
#[derive(Default)]
pub(super) struct Config {
    projected: HashMap<String, Projection>,
    loaded: Option<Arc<Pack>>,
    revision: String,
    cuda: bool,
}
impl Config {
    pub(super) fn revision(&self) -> &str {
        &self.revision
    }
    pub(super) fn clear_ranks(&mut self) {
        self.projected.clear();
    }
    pub(super) fn ranks<'a>(
        &'a self,
        cat: &Catalog,
        token: &str,
        selected: &[Revision],
    ) -> Result<(&'a str, &'a HashMap<String, Option<f64>>)> {
        let evidence = self
            .projected
            .get(token)
            .context("个人排序已失效，请重新初筛")?;
        ensure!(
            evidence.seq == cat.change_seq()?
                && cat.analysis_generation()? == (false, evidence.fence)
                && cat.preference_contract()?.is_some()
                && evidence.scores.len() == selected.len()
                && selected
                    .iter()
                    .all(|r| evidence.scores.contains_key(&r.asset_id)),
            "个人排序或候选已变化，请重新初筛"
        );
        Ok((&evidence.snapshot, &evidence.scores))
    }
    fn status(&self) -> Value {
        match &self.loaded {
            None => json!({"installed":false}),
            Some(p) => json!({"installed":true,"revision":self.revision,"cuda":self.cuda,
                "cuda_available":p.cuda,"ort":p.ort,"package":p.digest,"model":p.model}),
        }
    }
}
fn configure(req: &Value) -> Result<Value> {
    let _single = INFERENCE
        .try_lock()
        .map_err(|_| anyhow::anyhow!("请先停止本地任务"))?;
    let cuda = value::<bool>(req, "cuda")?;
    let path = {
        let reg = state()?;
        let s = reg.session(req)?;
        let path = reg.dir(req, "package")?;
        ensure!(
            independent(&path, s.catalog.root())
                && independent(&path, s.catalog.media())
                && independent(&path, &cache_root(&s.catalog)?),
            "请选择独立模型包目录"
        );
        path
    };
    let loaded = Pack::open(&path).context("模型包校验失败，保留原来的分析方式")?;
    let mut reg = state()?;
    reg.session(req)?;
    ensure!(reg.dir(req, "package")? == path, "目录已变化");
    let session = reg.current.as_mut().context("请重新打开图库")?;
    if !session.vision.projected.is_empty() {
        review::invalidate(session, false)?;
    }
    let config = &mut session.vision;
    *config = Config {
        revision: id(),
        cuda: cuda && loaded.cuda,
        loaded: Some(Arc::new(loaded)),
        projected: HashMap::new(),
    };
    Ok(config.status())
}

#[derive(Clone)]
struct Job<'a> {
    req: &'a Value,
    progress: &'a Progress,
    seq: i64,
    fence: i64,
    generation: i64,
    revision: String,
}
impl Job<'_> {
    fn inspect<T>(&self, f: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
        ensure!(self.progress.live(), "分析已停止");
        let mut reg = state()?;
        reg.session(self.req)?;
        let s = reg.current.as_mut().context("会话已关闭")?;
        let cat = &mut s.catalog;
        ensure!(
            self.progress.live()
                && s.vision.revision == self.revision
                && cat.change_seq()? == self.seq
                && cat.analysis_generation()? == (false, self.fence)
                && cat.vision_clear_generation()? == self.generation,
            "分析已暂停或图库已变化，请刷新"
        );
        f(cat)
    }
    // A consumed P8 report survives cache clear and restore. Rebuild only
    // the default CPU frames for its members, without exposing other events.
    fn prepare_baseline(&self, key: &str) -> Result<()> {
        let groups = self.inspect(|c| {
            let trial = c
                .trial_list()?
                .into_iter()
                .find(|t| t.trial_id == key)
                .context("试验不存在")?;
            ensure!(
                trial.split == "dev" && matches!(trial.state.as_str(), "sealed" | "consumed"),
                "仅支持已封存的开发集"
            );
            Ok(trial.groups)
        })?;
        let profile = tidy_catalog::analysis::Profile::default();
        for r in groups.into_iter().flat_map(|g| g.members) {
            let task = self.inspect(|c| {
                let a = c.asset(&r.asset_id)?;
                ensure!(
                    a.asset_rev == r.asset_rev && a.decision != "reject",
                    "成员已变更，请重新核对"
                );
                c.analysis_task(
                    &Revision {
                        decision_rev: a.decision_rev,
                        ..r
                    },
                    &profile,
                )
            })?;
            if let Some(task) = task {
                self.yield_to_preview()?;
                let frame =
                    super::analysis::read_frame_live(&task.path, false, || self.progress.live())?;
                self.inspect(|c| c.finish_analysis(&task, frame.as_ref()))?;
            }
        }
        Ok(())
    }
    fn remember(&self, group: &mut CandidateGroup) -> Result<()> {
        let mut registry = state()?;
        registry.session(self.req)?;
        let s = registry.current.as_mut().context("会话已关闭")?;
        ensure!(
            self.progress.live()
                && self.revision == s.vision.revision
                && self.seq == s.catalog.change_seq()?
                && s.catalog.analysis_generation()? == (false, self.fence),
            "个人排序已过期"
        );
        let token = format!("personal:{}", id());
        let scores = group
            .members
            .iter()
            .filter(|m| group.candidates.contains(&m.asset.asset_id))
            .map(|m| (m.asset.asset_id.clone(), m.score))
            .collect();
        let snapshot = std::mem::replace(&mut group.snapshot_id, token.clone());
        s.vision.projected.insert(
            token,
            Projection {
                seq: self.seq,
                fence: self.fence,
                snapshot,
                scores,
            },
        );
        Ok(())
    }
    fn live(&self) -> bool {
        self.inspect(|_| Ok(())).is_ok()
    }
    // Poll only the cancellation token during a wait. Check the session,
    // catalog and model fences once at the work boundary, outside the queue.
    fn yield_to_preview(&self) -> Result<()> {
        crate::vision::yield_to_preview(&|| self.progress.live())?;
        self.inspect(|_| Ok(()))
    }
    fn throttle_model(&self) -> Result<()> {
        crate::vision::throttle_model(&|| self.progress.live())?;
        self.inspect(|_| Ok(()))
    }
}
struct Source {
    file: String,
    sha: String,
    role: String,
    original: Original,
}
fn still(asset: &Asset) -> Option<&tidy_catalog::decisions::Member> {
    asset
        .members
        .iter()
        .find(|m| matches!(m.role.as_str(), "photo" | "still" | "embedded"))
}
impl Source {
    fn open(job: &Job, asset: &Asset) -> Result<Self> {
        let member = still(asset).context("静态主图不可用")?;
        let file = member.file_id.clone();
        let (path, sha) = job.inspect(|c| {
            ensure!(
                asset.decision != "reject" && asset.state == "complete",
                "成员不可比较"
            );
            Ok((c.file_path(&file)?, c.file_digest(&file)?))
        })?;
        job.yield_to_preview()?;
        let original = Original::open_live(&path, &sha, &|| job.live())?;
        Ok(Self {
            file,
            sha,
            role: member.role.clone(),
            original,
        })
    }
}
struct Work<'a> {
    job: Job<'a>,
    pack: &'a Pack,
    engine: Runner<'a>,
    cache: Cache,
    retry: bool,
    hits: usize,
}

impl Work<'_> {
    fn batch(&mut self, src: &mut [Source], features: &mut Features) -> Result<()> {
        self.job.yield_to_preview()?;
        let lane = self.engine.lane.context(DeviceFailure)?;
        let keys = src
            .iter()
            .map(|s| {
                Key::new(
                    &s.sha,
                    &s.role,
                    None,
                    POLICY,
                    &self.pack.model,
                    &self.pack.digest,
                    lane.backend.name(),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let hits = self.cache.read(&keys, self.retry)?;
        let mut needs = vec![];
        let mut tensors = vec![];
        let contract = self.pack.contract(lane.backend);
        for (i, (s, hit)) in src.iter_mut().zip(hits).enumerate() {
            let k = &keys[i];
            if !matches!(hit, Hit::Missing) {
                let digest = k.payload_digest(if let Hit::Vector(v) = &hit {
                    Some(v.as_slice())
                } else {
                    None
                });
                if self.job.inspect(|c| {
                    c.vision_cache_accepted(
                        &s.file,
                        &s.sha,
                        k.digest(),
                        &digest,
                        self.job.generation,
                    )
                })? {
                    let Hit::Vector(v) = hit else {
                        bail!("近期解码失败，可显式重试")
                    };
                    features.insert(s.file.clone(), Embedding::new(&contract, &v)?);
                    self.hits += 1;
                    continue;
                }
            }
            ensure!(self.job.live(), "任务已停止");
            let decoded = {
                self.job.throttle_model()?;
                let _permit = ImagePermit::background_while(|| self.job.progress.live())
                    .context("任务已停止")?;
                ensure!(self.job.live(), "任务已停止");
                s.original.tensor()
            };
            match decoded {
                Ok(t) => {
                    needs.push(i);
                    tensors.push(t);
                }
                Err(_) => {
                    self.cache.write(&[(k.clone(), None)], || self.job.live())?;
                    self.job.inspect(|c| {
                        c.accept_vision_cache(
                            &s.file,
                            &s.sha,
                            k.digest(),
                            &k.payload_digest(None),
                            self.job.fence,
                            self.job.generation,
                        )
                    })?;
                    bail!("原图无法解码");
                }
            }
        }
        if tensors.is_empty() {
            return Ok(());
        }
        self.job.throttle_model()?;
        let result = self.engine.predict(tensors, &|| self.job.live())?;
        ensure!(result.len() == needs.len(), "推理输出数目不符");
        let rows = needs
            .iter()
            .zip(result)
            .map(|(&i, v)| (keys[i].clone(), Some(v)))
            .collect::<Vec<_>>();
        self.job.yield_to_preview()?;
        self.cache.write(&rows, || self.job.live())?;
        for (i, (key, v)) in needs.into_iter().zip(rows) {
            let s = &src[i];
            let v = v.context("推理输出为空")?;
            self.job.inspect(|c| {
                c.accept_vision_cache(
                    &s.file,
                    &s.sha,
                    key.digest(),
                    &key.payload_digest(Some(&v)),
                    self.job.fence,
                    self.job.generation,
                )
            })?;
            features.insert(s.file.clone(), Embedding::new(&contract, &v)?);
        }
        Ok(())
    }

    // All handles are held across the group, even on cache hits. A failed EP
    // discards the partial projection and starts from the first member.
    fn group(&mut self, assets: &[&Asset], emit: &impl Fn(u64), base: usize) -> Result<Features> {
        self.engine.lane.context(DeviceFailure)?;
        let mut sources = assets
            .iter()
            .map(|a| Source::open(&self.job, a))
            .collect::<Result<Vec<_>>>()?;
        loop {
            let lane = self.engine.lane.context(DeviceFailure)?;
            let mut features = Features::new();
            let mut done = 0;
            let result = sources.chunks_mut(lane.batch).try_for_each(|src| {
                self.batch(src, &mut features)?;
                done += src.len();
                emit((base + done) as u64);
                Ok::<_, anyhow::Error>(())
            });
            ensure!(self.job.live(), "任务已停止");
            match result {
                Ok(()) => return Ok(features),
                Err(e) if e.is::<DeviceFailure>() => self.engine.retry(),
                Err(e) => return Err(e),
            }
        }
    }
    fn candidates(
        &mut self,
        mut groups: Vec<CandidateGroup>,
        emit: &impl Fn(u64),
    ) -> Result<Value> {
        let mut results = vec![];
        let personal = self.job.req["profile"] == "cpu"
            && self.job.inspect(|c| c.preference_contract())?.is_some();
        if personal {
            let mut registry = state()?;
            registry.session(self.job.req)?;
            let s = registry.current.as_mut().context("会话已关闭")?;
            // Discard old pages before this batch so its first tokens cannot
            // be evicted by the last group in the same reply.
            if s.vision.projected.len() + groups.len() > 2048 {
                s.vision.clear_ranks();
            }
        }
        let mut done = 0;
        for group in &mut groups {
            ensure!(self.job.live(), "任务已停止");
            let items = group
                .members
                .iter()
                .filter(|m| m.excluded.is_none() && m.score.is_some())
                .map(|m| &m.asset)
                .collect::<Vec<_>>();
            let mut backend = "rules";
            let mut note = "无需压缩或已手动指定";
            if (items.len() > 4 && group.priority < 4) || (personal && items.len() >= 2) {
                let n = items.len();
                let inferred = self.group(&items, emit, done);
                done += n;
                match inferred {
                    Ok(features)
                        if personal
                            && self
                                .job
                                .inspect(|c| c.preference_project(group, &features))? =>
                    {
                        backend = self.engine.lane.context(DeviceFailure)?.backend.name();
                        note = "个人审美 · 同版语义模型";
                        self.job.remember(group)?;
                    }
                    Ok(_) if personal => note = "未匹配语义契约或已手动指定，保留原候选",
                    Ok(features) if diversify(group, &features, Strategy::QualityPool) => {
                        backend = self.engine.lane.context(DeviceFailure)?.backend.name();
                        note = "技术与构图多样性";
                    }
                    Ok(_) => note = "组内特征不完整，保留原候选",
                    Err(e) if e.is::<DeviceFailure>() => note = "推理后端不可用，保留原候选",
                    Err(_) => note = "原件、解码或缓存不可用，保留原候选",
                }
            }
            self.job.inspect(|_| Ok(()))?;
            results.push(json!({"group":group,"backend":backend,"note":note}));
        }
        Ok(
            json!({"groups":results,"hits":self.hits,"computed":self.engine.computed,
            "retries":self.engine.retries,"infer_us":self.engine.infer_us,"seq":self.job.seq}),
        )
    }
}

fn selected(c: &Catalog, req: &Value) -> Result<Vec<CandidateGroup>> {
    let query: Query = value(req, "query")?;
    let (_, profile) = super::analysis::backend(req)?;
    if req.get("selected").is_some() {
        let rows: Vec<Revision> = value(req, "selected")?;
        return c.vision_selection(&query, &profile, &rows);
    }
    ensure!(query.limit <= 12, "请选择可见页");
    let anchors: Vec<String> = value(req, "snapshots")?;
    let preferred: HashMap<String, Vec<Revision>> = value(req, "preferred")?;
    c.vision_page_with_preferences(&query, &profile, &anchors, &preferred)
}

pub(super) fn handle(
    req: &Value,
    action: &str,
    progress: Option<Progress>,
    emit: impl Fn(u64),
) -> Result<Value> {
    if action.starts_with("preference_") {
        return preference::handle(req, action, progress, emit);
    }
    if action == "vision_configure" {
        return configure(req);
    }
    let trial = action == "trial_comparison";
    let _single = if matches!(action, "vision_analyze" | "trial_comparison") {
        Some(
            INFERENCE
                .try_lock()
                .map_err(|_| anyhow::anyhow!("另一项推理仍在运行"))?,
        )
    } else {
        None
    };
    let (pack, cuda, revision, seq, fence, generation, scope) = {
        let mut registry = state()?;
        registry.session(req)?;
        let s = registry.current.as_mut().context("会话已关闭")?;
        match action {
            "vision_status" => return Ok(s.vision.status()),
            "vision_disconnect" => {
                if !s.vision.projected.is_empty() {
                    review::invalidate(s, false)?;
                }
                s.vision = Config::default();
                return Ok(s.vision.status());
            }
            "trial_comparison" => {
                if let Some(saved) = s.catalog.saved_comparison(field(req, "trial_id")?)? {
                    return Ok(to_value(saved)?);
                }
            }
            "vision_analyze" => {}
            _ => bail!("未知选片操作"),
        }
        let c = &s.catalog;
        let pack = Arc::clone(
            s.vision
                .loaded
                .as_ref()
                .context("请先选择已校验的离线模型包")?,
        );
        let (paused, fence) = c.analysis_generation()?;
        ensure!(!paused, "请先恢复分析");
        let seq = c.change_seq()?;
        ensure!(
            value::<i64>(req, "seq")? == seq && field(req, "revision")? == s.vision.revision,
            "配置或视图已更新"
        );
        (
            pack,
            s.vision.cuda,
            s.vision.revision.clone(),
            seq,
            fence,
            c.vision_clear_generation()?,
            (
                cache_root(c)?,
                c.library_id().to_owned(),
                c.epoch().to_owned(),
            ),
        )
    };
    pack.recheck()?;
    let progress = progress.context("本地任务未登记")?;
    let job = Job {
        req,
        progress: &progress,
        revision,
        seq,
        fence,
        generation,
    };
    let cache = Cache::open(&scope.0, &scope.1, &scope.2, generation)?;
    let mut work = Work {
        job,
        cache,
        pack: &pack,
        engine: Runner::new(&pack, cuda),
        hits: 0,
        retry: req["retry"] == true,
    };
    if trial {
        let key = field(req, "trial_id")?;
        work.job.prepare_baseline(key)?;
        let groups = work.job.inspect(|c| c.comparison_inputs(key))?;
        let mut features = Features::new();
        let mut base = 0;
        for group in &groups {
            let members = group.iter().collect::<Vec<_>>();
            if let Ok(values) = work.group(&members, &emit, base) {
                features.extend(values);
            }
            ensure!(work.job.live(), "本地对照已停止");
            base += group.len();
        }
        return work.job.inspect(|c| {
            Ok(to_value(c.trial_comparison_cancellable(
                key,
                &features,
                || {
                    ensure!(progress.live(), "本地对照已停止");
                    Ok(())
                },
            )?)?)
        });
    }
    let groups = work.job.inspect(|c| selected(c, req))?;
    work.candidates(groups, &emit)
}
