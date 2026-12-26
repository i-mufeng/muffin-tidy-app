use super::*;
use crate::vision::frames;
use std::fs::File;
use tidy_catalog::decisions::Query;
use tidy_catalog::review::{estimate, Frame};
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    snapshot_id: Option<String>,
    selected: Vec<Revision>,
    mode: Mode,
    refresh: bool,
    #[serde(default)]
    frames: Vec<SelectedFrame>,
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
    video: Option<(usize, bool)>,
    frames: Vec<Frame>,
    selection_no: Option<usize>,
    pub local_rank: Option<usize>,
    local_score: Option<f64>,
}
impl Item {
    fn resolve(
        cat: &Catalog,
        row: &Revision,
        number: usize,
        rank: Option<(usize, f64)>,
    ) -> Result<Self> {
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
        let video = if frozen.motion_sha.is_some() {
            let (file, embedded) = motion::review_file(cat, &row.asset_id, row.asset_rev)?;
            Some((
                files
                    .iter()
                    .position(|m| m.file == file)
                    .context("未找到视频")?,
                embedded,
            ))
        } else {
            None
        };
        Ok(Self {
            frames: vec![],
            video,
            frozen: Some(frozen),
            files,
            name,
            selection_no: Some(number),
            local_rank: rank.map(|r| r.0),
            local_score: rank.map(|r| r.1),
        })
    }
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SelectedFrame {
    asset_id: String,
    slot: u8,
}

impl Item {
    fn pictures(
        &mut self,
        idx: usize,
        selected: &[SelectedFrame],
        live: &impl Fn() -> bool,
    ) -> Result<Vec<Cover>> {
        let Some(main) = self.files.first() else {
            return Ok(vec![derivative::synthetic(idx)?]);
        };
        let mut leases = verify(std::slice::from_ref(self), live)?;
        let cover = derivative::from_file(&mut leases[0], &main.path, live)
            .map_err(|_| anyhow::anyhow!("封面方向、格式或色彩无法核验，已留在本机"))?;
        let mut pictures = vec![cover];
        let frozen = self.frozen.as_ref().context("缺少冻结版本")?;
        let slots = selected
            .iter()
            .filter(|f| f.asset_id == frozen.revision.asset_id)
            .map(|f| f.slot)
            .collect::<Vec<_>>();
        if slots.is_empty() {
            return Ok(pictures);
        }
        let (pos, embedded) = self.video.context("此项没有可用的实况视频")?;
        let source_sha = frozen.motion_sha.as_ref().context("缺少视频摘要")?;
        ensure!(&self.files[pos].sha == source_sha, "视频版本已变化");
        let segment = motion::review_bytes(&mut leases[pos], embedded, live)?;
        let decoded = frames::extract(&segment, live)?;
        for (n, frame) in decoded.into_iter().enumerate() {
            let slot = (n + 1) as u8;
            if !slots.contains(&slot) {
                continue;
            }
            ensure!(live(), "预演已停止");
            let pixel_sha = hex::encode(Sha256::digest(frame.pixels.as_raw()));
            let jpeg = derivative::encode(&frame.pixels)?;
            self.frames.push(Frame {
                asset_index: idx,
                slot,
                pts_100ns: frame.pts_100ns,
                rotation: frame.rotation,
                decoder: frames::DECODER.to_owned(),
                source_sha: source_sha.clone(),
                pixel_sha,
                jpeg_sha: jpeg.sha.clone(),
            });
            pictures.push(jpeg);
        }
        ensure!(self.frames.len() == slots.len(), "选择的帧无法提取");
        Ok(pictures)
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
        self.items.iter().enumerate().map(|(i,item)|{
            let frames=item.frames.iter().map(|f|json!({"slot":f.slot,"pts_100ns":f.pts_100ns})).collect::<Vec<_>>();
            json!({"label":LABELS[i],"name":item.name,"selection_no":item.selection_no,"local_rank":item.local_rank,"local_score":item.local_score,
                "asset_id":item.frozen.as_ref().map(|f|&f.revision.asset_id),"frames":frames})
        }).collect()
    }
    pub fn release(&mut self) {
        self.covers.clear();
        self.tokens.clear();
        self.cached = None;
    }
    fn present(&self, request: &Request) -> Result<Value> {
        let mut pictures = self.labels();
        let mut images = self.covers.iter().zip(&self.tokens);
        let mut add = |pic: &mut Value| -> Result<()> {
            let (img, token) = images.next().context("预演图片不完整")?;
            pic["url"] = json!(format!("http://mtidy-review.localhost/{token}"));
            pic["width"] = json!(img.width);
            pic["height"] = json!(img.height);
            pic["bytes"] = json!(img.jpeg.len());
            Ok(())
        };
        for pic in &mut pictures {
            add(pic)?;
            for frame in pic["frames"].as_array_mut().context("预演帧不完整")? {
                add(frame)?;
            }
        }
        ensure!(images.next().is_none(), "预演包含未选择的图片");
        let extra = if request.group.mode == Mode::Send {
            request.reserved_micros - estimate(pictures.len())?
        } else {
            0
        };
        Ok(
            json!({"request_id":request.request_id,"mode":request.group.mode,"pictures":pictures,"reserve_micro":request.reserved_micros,
            "frame_micro":extra,"scope":if request.group.frames.is_empty(){"cover_only"}else{"with_frames"},
            "note":self.note,"cached_at":self.cached.as_ref().map(|c|c.received),"refresh":request.group.refresh}),
        )
    }
}

struct Ready {
    selected: Selection,
    items: Vec<Item>,
    covers: Vec<Vec<Cover>>,
    key: String,
    pair_key: String,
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
            video: None,
            frames: vec![],
            files: vec![],
            name: format!("合成样本 {}", i + 1),
            selection_no: None,
            local_rank: None,
            local_score: None,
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
                    frames: vec![],
                },
                items,
                covers: vec![],
                key: String::new(),
                pair_key: String::new(),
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
                let mut unique = HashSet::new();
                ensure!(
                    group.frames.len() <= 8
                        && group.frames.iter().all(|f| matches!(f.slot, 1 | 2)
                            && group.selected.iter().any(|r| r.asset_id == f.asset_id)
                            && unique.insert((&f.asset_id, f.slot))),
                    "附帧范围不符或重复"
                );
                // Neither the click order nor the order of protected shortlist
                // slots is the local ranking. Read scores before label shuffle.
                let analysis_profile = if profile == "cpu_fallback" {
                    tidy_catalog::analysis::Profile::default()
                } else {
                    super::super::analysis::backend(req)?.1
                };
                let key = group.snapshot_id.as_deref().unwrap_or_default();
                let (anchor, scores) = if key.starts_with("personal:") {
                    ensure!(profile == "cpu", "请用原始分析配置重新初筛");
                    let (anchor, scores) = s.vision.ranks(c, key, &group.selected)?;
                    (anchor, Some(scores))
                } else {
                    (key, None)
                };
                let scope = if !anchor.is_empty() {
                    vec![c.vision_swap(&query, &analysis_profile, anchor, &group.selected)?]
                } else {
                    c.vision_selection(&query, &analysis_profile, &group.selected)?
                };
                let mut ranked = scope
                    .into_iter()
                    .flat_map(|g| g.members)
                    .filter(|m| {
                        group
                            .selected
                            .iter()
                            .any(|r| r.asset_id == m.asset.asset_id)
                    })
                    .collect::<Vec<_>>();
                if let Some(scores) = scores {
                    for member in &mut ranked {
                        member.score = *scores
                            .get(&member.asset.asset_id)
                            .context("初筛候选已变化")?;
                    }
                }
                ranked.sort_by(|a, b| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.asset.capture_time.cmp(&b.asset.capture_time))
                        .then_with(|| a.asset.asset_id.cmp(&b.asset.asset_id))
                });
                let mut items = vec![];
                for (i, r) in group.selected.iter().enumerate() {
                    ensure!(
                        visible.contains(&r.asset_id) && used.insert(r.asset_id.clone()),
                        "仅允许当前筛选中不重复的成员"
                    );
                    items.push(
                        Item::resolve(
                            c,
                            r,
                            i + 1,
                            ranked
                                .iter()
                                .enumerate()
                                .find(|(_, m)| m.asset.asset_id == r.asset_id)
                                .and_then(|(n, m)| m.score.map(|score| (n + 1, score))),
                        )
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
                    pair_key: String::new(),
                });
            }
        }
        Ok((
            (
                status.generation,
                c.analysis_generation()?,
                s.vision.revision().to_owned(),
            ),
            scope,
            trial,
        ))
    })?;
    let mut bytes = 0;
    for (index, group) in prepared.iter_mut().enumerate() {
        let mut keys = vec![];
        for (i, item) in group.items.iter_mut().enumerate() {
            ensure!(live(), "复评已撤销");
            let _permit = ImagePermit::background_while(live).context("复评已撤销")?;
            let pictures = item
                .pictures(i, &group.selected.frames, &live)
                .map_err(|e| {
                    if let Some(detail) = frames::reason(&e) {
                        return anyhow::anyhow!(
                            "第 {} 组，{}。请重新选择或预演纯封面",
                            index + 1,
                            detail
                        );
                    }
                    let reason = e.to_string();
                    let note = if reason.contains("封面方向") {
                        "封面格式、方向或颜色未通过校验"
                    } else if !group.selected.frames.is_empty() {
                        "实况取帧未通过校验，请核对视频、时长和系统解码器，或重新预演纯封面"
                    } else {
                        "原件或配对信息无法核验"
                    };
                    anyhow::anyhow!("第 {} 组，{}", index + 1, note)
                })?;
            for pic in &pictures {
                bytes += pic.jpeg.len();
                ensure!(bytes <= 48 * 1024 * 1024, "预演超过限制，请减少组数");
                pic.validate()?;
            }
            let v = &pictures[0];
            keys.push((
                item.frozen.clone(),
                v.sha.clone(),
                v.width,
                v.height,
                "cover",
            ));
            group.covers.push(pictures);
        }
        group.pair_key = digest(&("static-set-v1", &namespace, &pilot, &keys))?;
        group.key = if group.selected.frames.is_empty() {
            group.pair_key.clone()
        } else {
            let details = group
                .items
                .iter()
                .flat_map(|x| &x.frames)
                .collect::<Vec<_>>();
            ensure!(
                details.len() == group.selected.frames.len(),
                "存在未识别的附帧"
            );
            digest(&(deepseek::MOTION_CONTRACT, &namespace, keys, details))?
        };
    }
    // Cache lookup is local and bounded. No image is ever sent by preview.
    let records = with_session(req, |s| {
        let store = Store::open(&s.catalog)?;
        prepared
            .iter()
            .map(|p| {
                Ok((
                    store.record(&s.catalog, &p.key, now())?,
                    s.review.paired_orders.get(&p.pair_key).cloned(),
                ))
            })
            .collect::<Result<Vec<_>>>()
    })?;
    let mut slots = vec![];
    let mut specs = vec![];
    let mut pairings = vec![];
    for (p, (cached, paired)) in prepared.into_iter().zip(records) {
        ensure!(live(), "复评已撤销");
        let mut mode = p.selected.mode;
        let refresh = p.selected.refresh;
        let n = p.items.len();
        let mut order = if pilot.as_deref() == Some("reverse") {
            trial.order.iter().copied().rev().collect()
        } else if let Some(row) = cached.as_ref().filter(|_| !refresh) {
            row.mapping.clone()
        } else if let Some(order) = paired.filter(|_| !refresh) {
            order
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
        if pilot.is_none() && p.items.iter().any(|i| i.video.is_some()) {
            pairings.push((p.pair_key, order.clone()));
        }
        let mut items = Vec::with_capacity(n);
        let mut frames = vec![];
        let mut covers = vec![];
        let mut jpeg_sha = vec![];
        let mut masks = vec![0u8; n];
        for (label, &i) in order.iter().enumerate() {
            let mut item = p.items[i].clone();
            jpeg_sha.push(p.covers[i][0].sha.clone());
            covers.extend(p.covers[i].iter().cloned());
            for frame in &mut item.frames {
                frame.asset_index = label;
                masks[label] |= 1 << (frame.slot - 1);
                frames.push(frame.clone());
            }
            items.push(item);
        }
        let request_key = deepseek::build_views(&covers, &masks)?.digest();
        let cached = cached.filter(|c| {
            c.mapping == order && c.masks == masks && c.request == request_key && !refresh
        });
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
            jpeg_sha,
            frames,
            set_key: p.key,
            request_key,
            mode,
            refresh,
            cache_digest: receipt,
        });
        slots.push(Slot {
            items,
            tokens: (0..covers.len()).map(|_| id()).collect(),
            covers,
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
                && (
                    c.review_generation()?,
                    c.analysis_generation()?,
                    s.vision.revision().to_owned()
                ) == snapshot,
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
            .collect::<Result<Vec<_>>>()?;
        let response = json!({"plan_id":plan.plan_id,"digest":plan.digest,"expires_at":plan.expires_at,"model":deepseek::MODEL,
            "reserve_micro":plan.total_micros,"groups":display,"calls":plan.requests.iter().filter(|r|r.group.mode==Mode::Send).count()});
        {
            let mut flags = gate.lock()?;
            flags.check("")?;
            flags.plan = plan.plan_id.clone();
        }
        // A paired cover vs. motion comparison must not change label order.
        // Old observations keep their original cache mapping, even after reload.
        if s.review.paired_orders.len() + pairings.len() > 4096 {
            s.review.paired_orders.clear();
        }
        s.review.paired_orders.extend(pairings);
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
