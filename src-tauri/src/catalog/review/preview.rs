use super::*;
use std::fs::File;
use tidy_catalog::decisions::Query;
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    snapshot_id: Option<String>,
    selected: Vec<Revision>,
    mode: Mode,
    refresh: bool,
}
#[derive(Clone)]
struct Original {
    file: String,
    path: PathBuf,
    sha: String,
}
#[derive(Clone)]
pub(super) struct Item {
    pub frozen: Option<Frozen>,
    files: Vec<Original>,
    pub name: String,
    pub local_rank: Option<usize>,
}
impl Item {
    fn resolve(cat: &Catalog, row: &Revision, rank: Option<usize>) -> Result<Self> {
        let frozen = cat.review_freeze(row)?;
        let owner = cat.asset(&row.asset_id)?;
        let mut files = Vec::new();
        let name = owner
            .members
            .iter()
            .find(|m| m.file_id == frozen.file_id)
            .context("缺少主图")?
            .name
            .clone();
        for m in owner.members {
            files.push(Original {
                path: cat.file_path(&m.file_id)?,
                sha: cat.file_digest(&m.file_id)?,
                file: m.file_id,
            });
        }
        files.sort_by_key(|x| x.file != frozen.file_id);
        Ok(Self {
            frozen: Some(frozen),
            files,
            name,
            local_rank: rank,
        })
    }
}
// Leases survive the final short handoff, never the network wait.
pub(super) fn verify(items: &[Item], live: &impl Fn() -> bool) -> Result<Vec<File>> {
    let mut held = vec![];
    for item in items {
        for (i, f) in item.files.iter().enumerate() {
            ensure!(live(), "复评已撤销");
            let handle = if i == 0 {
                derivative::verify(&f.path, &f.sha, live)
            } else {
                crate::vision::verified_live(&f.path, &f.sha, u64::MAX, live)
            };
            held.push(handle.map_err(|_| anyhow::anyhow!("原件或关联文件已变化，请重新核对"))?);
        }
    }
    Ok(held)
}
pub(super) fn current(c: &Catalog, items: &[Item]) -> Result<()> {
    for item in items {
        if let Some(m) = &item.frozen {
            ensure!(c.review_freeze(&m.revision)? == *m, "成员已变化");
            for f in &item.files {
                ensure!(c.file_path(&f.file)? == f.path, "文件位置已变化");
            }
        }
    }
    Ok(())
}
pub(super) fn permutation(n: usize) -> Vec<usize> {
    // Independent random UUIDv4 keys give exchangeable order statistics.
    loop {
        let mut keys = (0..n).map(|i| (id(), i)).collect::<Vec<_>>();
        keys.sort_unstable();
        if keys.windows(2).all(|w| w[0].0 != w[1].0) {
            return keys.into_iter().map(|x| x.1).collect();
        }
    }
}
pub(super) struct Slot {
    pub items: Vec<Item>,
    pub covers: Vec<Cover>,
    pub tokens: Vec<String>,
    pub mapping: Vec<usize>,
    pub cached: Option<Record>,
    pub note: Option<&'static str>,
}
impl Slot {
    pub fn labels(&self) -> Vec<Value> {
        self.items.iter().enumerate().map(|(i,item)|json!({"label":LABELS[i],"name":item.name,"local_rank":item.local_rank})).collect()
    }
    pub fn release(&mut self) {
        self.covers.clear();
        self.tokens.clear();
        self.cached = None;
    }
    fn present(&self, request: &Request) -> Value {
        let mut pictures = self.labels();
        for ((pic, img), token) in pictures.iter_mut().zip(&self.covers).zip(&self.tokens) {
            pic["url"] = json!(format!("http://mtidy-review.localhost/{token}"));
            pic["width"] = json!(img.width);
            pic["height"] = json!(img.height);
            pic["bytes"] = json!(img.jpeg.len());
        }
        json!({"request_id":request.request_id,"mode":request.group.mode,"pictures":pictures,"reserve_micro":request.reserved_micros,
            "note":self.note,"cached_at":self.cached.as_ref().map(|c|c.received),"refresh":request.group.refresh})
    }
}

struct Ready {
    selected: Selection,
    items: Vec<Item>,
    covers: Vec<Cover>,
    key: String,
}

fn pilot_items(kind: &str, trial: &Trial) -> Result<Vec<Item>> {
    let count = match kind {
        "pair" if !trial.pair => 2,
        "four" if trial.pair && !trial.four => 4,
        "reverse" if trial.four && !trial.reverse => 4,
        _ => bail!("试点阶段已完成或前一步尚未通过"),
    };
    Ok((0..count)
        .map(|i| Item {
            frozen: None,
            files: vec![],
            name: format!("合成样本 {}", i + 1),
            local_rank: None,
        })
        .collect())
}

pub(super) fn create(req: &Value, gate: Arc<Gate>) -> Result<Value> {
    let live = || gate.live("");
    let pilot = req.get("pilot").and_then(Value::as_str).map(str::to_owned);
    let seq = value::<i64>(req, "seq")?;
    let query: Query = value(req, "query")?;
    let mut groups: Vec<Selection> = value(req, "groups")?;
    let profile = field(req, "profile")?;
    ensure!(
        matches!(profile, "cpu" | "gpu" | "cpu_fallback"),
        "分析配置不可用"
    );
    let context = digest(&(
        "review-cover-page-v1",
        seq,
        &query.filter,
        &query.sort,
        profile,
        &groups,
        &pilot,
        derivative::POLICY,
        deepseek::CONTRACT,
    ))?;
    let mut prepared = vec![];
    let (snapshot, namespace, trial) = with_session(req, |s| {
        ensure!(live() && seq == s.catalog.change_seq()?, "范围已变化");
        retire(s)?;
        let c = &s.catalog;
        let store = Store::open(c)?;
        let trial = store.pilot(c)?;
        let status = c.review_status(now())?;
        let scope = digest(&(
            c.library_id(),
            c.epoch(),
            c.review_binding()?,
            status.cache_generation,
            derivative::POLICY,
            deepseek::CONTRACT,
            deepseek::MODEL,
        ))?;
        if let Some(kind) = &pilot {
            ensure!(groups.is_empty(), "试点不可混用个人照片");
            let items = pilot_items(kind, &trial)?;
            prepared.push(Ready {
                selected: Selection {
                    snapshot_id: None,
                    selected: vec![],
                    mode: Mode::Send,
                    refresh: true,
                },
                items,
                covers: vec![],
                key: String::new(),
            });
        } else {
            ensure!((1..=8).contains(&groups.len()), "每次预演一至八组");
            let visible = c
                .matching(&query)?
                .into_iter()
                .map(|a| a.asset_id)
                .collect::<HashSet<_>>();
            let mut used = HashSet::new();
            for (index, group) in groups.drain(..).enumerate() {
                ensure!(
                    (2..=4).contains(&group.selected.len())
                        && (!group.refresh || group.mode == Mode::Send),
                    "每组需两到四张静态封面"
                );
                let mut items = vec![];
                for (i, r) in group.selected.iter().enumerate() {
                    ensure!(
                        visible.contains(&r.asset_id) && used.insert(r.asset_id.clone()),
                        "仅允许当前筛选中不重复的成员"
                    );
                    items.push(
                        Item::resolve(c, r, group.snapshot_id.as_ref().map(|_| i + 1))
                            .with_context(|| format!("第 {} 组无法预演", index + 1))?,
                    );
                }
                items.sort_by(|a, b| {
                    a.frozen
                        .as_ref()
                        .map(|m| &m.revision.asset_id)
                        .cmp(&b.frozen.as_ref().map(|m| &m.revision.asset_id))
                });
                prepared.push(Ready {
                    selected: group,
                    items,
                    covers: vec![],
                    key: String::new(),
                });
            }
        }
        Ok(((status.generation, c.analysis_generation()?), scope, trial))
    })?;
    let mut bytes = 0;
    for (index, group) in prepared.iter_mut().enumerate() {
        for (i, item) in group.items.iter().enumerate() {
            ensure!(live(), "复评已撤销");
            let _permit = ImagePermit::background();
            let cover = if let Some(main) = item.files.first() {
                let _held = verify(std::slice::from_ref(item), &live)?;
                derivative::derive(&main.path, &main.sha, &live)
                    .map_err(|_| anyhow::anyhow!("第 {} 组未通过静态 JPEG / PNG 校验", index + 1))?
            } else {
                derivative::synthetic(i)?
            };
            bytes += cover.jpeg.len();
            ensure!(bytes <= 48 * 1024 * 1024, "预演超过限制");
            cover.validate()?;
            group.covers.push(cover);
        }
        let keys = group
            .items
            .iter()
            .zip(&group.covers)
            .map(|(i, v)| (&i.frozen, &v.sha, v.width, v.height, "cover"))
            .collect::<Vec<_>>();
        group.key = digest(&("static-set-v1", &namespace, &pilot, keys))?;
    }
    // Cache lookup is local and bounded. No image is ever sent by preview.
    let records = with_session(req, |s| {
        let store = Store::open(&s.catalog)?;
        prepared
            .iter()
            .map(|p| store.record(&s.catalog, &p.key, now()))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut slots = vec![];
    let mut specs = vec![];
    for (p, cached) in prepared.into_iter().zip(records) {
        ensure!(live(), "复评已撤销");
        let mut mode = p.selected.mode;
        let refresh = p.selected.refresh;
        let n = p.items.len();
        let mut order = if pilot.as_deref() == Some("reverse") {
            trial.order.iter().copied().rev().collect()
        } else if let Some(row) = cached.as_ref().filter(|_| !refresh) {
            row.mapping.clone()
        } else {
            permutation(n)
        };
        ensure!(
            order.len() == n && (0..n).all(|i| order.contains(&i)),
            "排列无效"
        );
        if pilot.is_none() && refresh && cached.as_ref().is_some_and(|r| r.mapping == order) {
            order.reverse()
        }
        let items = order
            .iter()
            .map(|&i| p.items[i].clone())
            .collect::<Vec<_>>();
        let covers = order
            .iter()
            .map(|&i| p.covers[i].clone())
            .collect::<Vec<_>>();
        let request_key = deepseek::build(&covers)?.digest();
        let cached = cached.filter(|c| c.mapping == order && c.request == request_key && !refresh);
        let mut note = None;
        if mode == Mode::CacheOnly && cached.is_none() {
            mode = Mode::LocalOnly;
            note = Some("缓存不可用，留在本地");
        }
        if mode == Mode::Send && cached.is_some() {
            mode = Mode::CacheOnly;
        }
        if mode == Mode::Send && refresh && pilot.is_none() {
            note = Some("强制刷新，可能重复计费")
        }
        let receipt = if mode == Mode::CacheOnly {
            cached.as_ref().map(Record::receipt).transpose()?
        } else {
            None
        };
        specs.push(Group {
            members: items.iter().filter_map(|x| x.frozen.clone()).collect(),
            jpeg_sha: covers.iter().map(|x| x.sha.clone()).collect(),
            set_key: p.key,
            request_key,
            mode,
            refresh,
            cache_digest: receipt,
        });
        slots.push(Slot {
            items,
            covers,
            tokens: (0..n).map(|_| id()).collect(),
            mapping: order,
            cached,
            note,
        });
    }
    with_session(req, |s| {
        let c = &s.catalog;
        let at = now();
        ensure!(
            live()
                && s.review.page.is_none()
                && c.change_seq()? == seq
                && (c.review_status(at)?.generation, c.analysis_generation()?) == snapshot,
            "预演已失效，请重新选择"
        );
        let plan = if pilot.is_some() {
            c.review_pilot_plan(&s.token, &context, specs, at)?
        } else {
            c.review_plan(&s.token, &context, specs, at)?
        };
        let display = slots
            .iter()
            .zip(&plan.requests)
            .map(|(s, r)| s.present(r))
            .collect::<Vec<_>>();
        let response = json!({"plan_id":plan.plan_id,"digest":plan.digest,"expires_at":plan.expires_at,"model":deepseek::MODEL,
            "reserve_micro":plan.total_micros,"groups":display,"calls":plan.requests.iter().filter(|r|r.group.mode==Mode::Send).count()});
        {
            let mut flags = gate.lock()?;
            flags.check("")?;
            flags.plan = plan.plan_id.clone();
        }
        s.review.page = Some(Page {
            expires: plan.expires_at,
            plan: Arc::new(plan),
            slots,
            gate: gate.clone(),
            pilot,
            confirmed: false,
        });
        Ok(response)
    })
}
