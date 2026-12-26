//! Native directory grants, one writer session, and an isolated bridge to the temporary workspace.
mod analysis;
mod immich;
mod inbox;
mod local_vision;
pub(crate) mod motion;
mod protection;
pub(crate) mod review;
#[cfg(test)]
mod tests;
mod vault;
#[cfg(test)]
mod vision_tests;
use crate::{base64_jpeg, portable, thumb, ImagePermit, MEDIA};
use anyhow::{bail, ensure, Context, Result};
pub(crate) use protection::start_scheduler;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, to_value, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::Emitter;
use tauri_plugin_dialog::DialogExt;
use tidy_catalog::{
    decisions::{Change, Edit, Proposal, Revision},
    directory_identity, id,
    intake::InventoryOptions,
    publish::Revocation,
    Catalog,
};
use tidy_core::{paths::independent, staging::hash_path};

struct Grant {
    token: String,
    path: PathBuf,
    stamp: String,
}

#[derive(Default)]
struct Registry {
    grants: VecDeque<Grant>,
    current: Option<Session>,
    upgrade: Option<Upgrade>,
}
struct Upgrade {
    token: String,
    root: String,
    media: String,
    digest: String,
}
struct Session {
    token: String,
    catalog: Catalog,
    edits: HashMap<String, FrozenEdits>,
    exports: HashMap<String, String>,
    protecting: std::collections::HashSet<String>,
    playback: VecDeque<Arc<motion::Playback>>,
    blind: analysis::BlindPreviews,
    vision: local_vision::Config,
    review: review::Review,
}
struct FrozenEdits {
    generation: u64,
    operation: String,
    fingerprint: Vec<u8>,
    edits: Vec<Edit>,
}
#[cfg(test)]
static REGISTRY_TEST: Mutex<()> = Mutex::new(());
static STATE: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
struct Active {
    session: String,
    operation: String,
    cancelled: Arc<OnceLock<Revocation>>,
}
static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());

struct Progress(Arc<OnceLock<Revocation>>);
impl Progress {
    fn begin(session: &str, operation: &str) -> Result<Self> {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            !active
                .iter()
                .any(|a| a.session == session && a.operation == operation),
            "该操作正在运行"
        );
        let flag = Arc::new(OnceLock::new());
        active.push(Active {
            session: session.into(),
            operation: operation.into(),
            cancelled: Arc::clone(&flag),
        });
        Ok(Self(flag))
    }
    fn pending_publish(req: &Value) -> Result<Option<Self>> {
        if matches!(
            req["action"].as_str(),
            Some(
                "publish_advance"
                    | "analyze"
                    | "trial_report"
                    | "trial_comparison"
                    | "vision_analyze"
                    | "preference_fit"
                    | "preference_test"
            )
        ) {
            return Ok(Some(Self::begin(
                field(req, "session")?,
                field(req, "operation_id")?,
            )?));
        }
        Ok(None)
    }
    fn live(&self) -> bool {
        self.0.get().is_none()
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|a| !Arc::ptr_eq(&self.0, &a.cancelled));
    }
}

#[tauri::command]
pub(super) fn catalog_cancel(
    session: String,
    operation_id: String,
    item_id: Option<String>,
) -> Result<(), String> {
    if let Some(active) = ACTIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|p| p.session == session && p.operation == operation_id)
    {
        let _ = active
            .cancelled
            .set(item_id.map_or(Revocation::Plan, Revocation::Item));
        return Ok(());
    }
    Err("该操作未开始或已结束".into())
}

fn value<T: DeserializeOwned>(request: &Value, key: &str) -> Result<T> {
    Ok(serde_json::from_value(
        request
            .get(key)
            .with_context(|| format!("缺少参数 {key}"))?
            .clone(),
    )?)
}
fn field<'a>(request: &'a Value, key: &str) -> Result<&'a str> {
    request[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("无效参数 {key}"))
}

fn device_source(path: &Path) -> Result<bool> {
    let base = std::env::temp_dir().join("muffin-tidy-import");
    let complete = portable::is_completed_session(path);
    let base = dunce::canonicalize(&base).unwrap_or(base);
    ensure!(
        complete || independent(path, &base),
        "设备临时副本已失效或尚未完成，请重新接收或选择手工复制的来源"
    );
    Ok(complete)
}

#[derive(Deserialize)]
struct WorkspaceEdit {
    path: PathBuf,
    group: PathBuf,
    status: String,
    pending: bool,
    revision: String,
}
fn current_workspace(generation: u64) -> Result<PathBuf> {
    let registry = MEDIA.read().unwrap_or_else(|e| e.into_inner());
    ensure!(
        registry.committed == Some(generation),
        "工作集已变化，请重新选择来源"
    );
    let (path, stamp) = directory_identity(&registry.current.root)?;
    ensure!(
        path == registry.current.root && Some(stamp) == registry.current.root_stamp,
        "工作集来源已被替换，请重新扫描"
    );
    device_source(&path)?;
    Ok(path)
}

fn freeze(
    root: &Path,
    generation: u64,
    edits: Vec<WorkspaceEdit>,
    progress: &Progress,
) -> Result<Vec<Edit>> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut required = {
        let registry = MEDIA.read().unwrap_or_else(|e| e.into_inner());
        registry
            .current
            .assets
            .keys()
            .chain(registry.current.members.keys())
            .cloned()
            .collect::<HashSet<_>>()
    };
    for edit in edits {
        ensure!(progress.live(), "已取消");
        ensure!(
            matches!(edit.status.as_str(), "marked" | "removed" | "normal")
                && seen.insert(edit.path.clone()),
            "临时筛选记录有误"
        );
        let rel = edit
            .path
            .strip_prefix(root)?
            .to_str()
            .context("来源名称无效")?
            .replace('\\', "/");
        let mut frozen = Edit {
            group: edit.group.to_string_lossy().into_owned(),
            source_relpath: rel,
            status: edit.status,
            sha256: String::new(),
            pending: true,
        };
        if !edit.pending {
            ensure!(required.remove(&edit.path), "临时成员不在当前清单");
            let snapshot = {
                let registry = MEDIA.read().unwrap_or_else(|e| e.into_inner());
                ensure!(
                    registry.committed == Some(generation) && registry.current.root == root,
                    "临时筛选已过期"
                );
                let snapshot = registry
                    .current
                    .snapshot(&edit.group, None)
                    .context("不在扫描清单中")?;
                ensure!(
                    edit.path == snapshot.primary || Some(&edit.path) == snapshot.video.as_ref(),
                    "未授权的成员"
                );
                snapshot
            };
            let rev = match snapshot.revision.split_once('+') {
                Some((a, b)) => {
                    if edit.path == snapshot.primary {
                        a
                    } else {
                        b
                    }
                }
                None => &snapshot.revision,
            };
            if rev == edit.revision && snapshot.unchanged() {
                if let Ok(hash) = hash_path(&edit.path) {
                    if snapshot.still_authorized() {
                        frozen.sha256 = hex::encode(hash);
                        frozen.pending = false;
                    }
                }
            }
        }
        result.push(frozen);
    }
    ensure!(required.is_empty(), "临时清单不完整，请重新扫描");
    ensure!(current_workspace(generation)? == root, "工作集已变化");
    Ok(result)
}

impl Registry {
    fn grant(&mut self, dir: &Path) -> Result<Value> {
        let (path, stamp) = directory_identity(dir)?;
        let token = id();
        let info = json!({"path":path,"token":token});
        self.grants.push_back(Grant { path, stamp, token });
        if self.grants.len() > 128 {
            self.grants.pop_front();
        }
        Ok(info)
    }
    fn dir(&self, req: &Value, key: &str) -> Result<PathBuf> {
        let token = field(req, key)?;
        let grant = self
            .grants
            .iter()
            .find(|g| g.token == token)
            .context("请重新选择目录")?;
        let (path, stamp) = directory_identity(&grant.path)?;
        ensure!(
            stamp == grant.stamp && path == grant.path,
            "目录已替换，请重新选择"
        );
        Ok(path)
    }
    fn session(&self, req: &Value) -> Result<&Session> {
        let token = field(req, "session")?;
        self.current
            .as_ref()
            .filter(|s| s.token == token)
            .context("图库会话已过期")
    }
    fn start(&mut self, action: &str, req: &Value) -> Result<Value> {
        ensure!(self.current.is_none(), "请先关闭已打开的图库");
        let previous = self.upgrade.take();
        let root = self.dir(req, "root")?;
        let media = self.dir(req, "media")?;
        let cat = if req.get("upgrade_token").is_some() {
            let plan = previous.context("升级确认已过期，请重新打开")?;
            ensure!(
                action == "open"
                    && !value::<bool>(req, "create")?
                    && field(req, "upgrade_token")? == plan.token
                    && field(req, "root")? == plan.root
                    && field(req, "media")? == plan.media,
                "图库选择已变更，请重新核对升级信息"
            );
            Catalog::open_upgrading(&root, &media, &plan.digest)?
        } else if action == "restore" {
            Catalog::restore(
                &self.dir(req, "backup")?,
                field(req, "digest")?,
                &root,
                &media,
                value(req, "json_only")?,
            )?
        } else if value(req, "create")? {
            Catalog::create(&root, &media)?
        } else if let Some(plan) = Catalog::probe_upgrade(&root, &media)? {
            let token = id();
            self.upgrade = Some(Upgrade {
                token: token.clone(),
                root: field(req, "root")?.into(),
                media: field(req, "media")?.into(),
                digest: plan.digest,
            });
            return Ok(
                json!({"upgrade":{"token":token,"from_version":plan.from_version,
                "to_version":plan.to_version,"library_id":plan.library_id,"change_seq":plan.change_seq}}),
            );
        } else {
            Catalog::open(&root, &media)?
        };
        let token = id();
        let info = json!({"session":token,"library_id":cat.library_id(),"epoch":cat.epoch(),"root":root,"media":media,"change_seq":cat.change_seq()?});
        self.current = Some(Session {
            token,
            catalog: cat,
            edits: HashMap::new(),
            exports: HashMap::new(),
            protecting: Default::default(),
            playback: VecDeque::new(),
            blind: Default::default(),
            vision: Default::default(),
            review: Default::default(),
        });
        Ok(info)
    }

    fn handle(&mut self, req: &Value, emit: impl Fn(u64) + Sync) -> Result<Value> {
        let action = field(req, "action")?;
        match action {
            "open" | "restore" => return self.start(action, req),
            "cancel_upgrade" => {
                let token = field(req, "upgrade_token")?;
                if self.upgrade.as_ref().is_some_and(|u| u.token == token) {
                    self.upgrade = None;
                }
                return Ok(Value::Null);
            }
            "verify" => {
                return Ok(to_value(Catalog::verify_snapshot(
                    &self.dir(req, "backup")?,
                    field(req, "digest")?,
                )?)?)
            }
            _ => {}
        }
        self.session(req)?;
        if matches!(action, "inbox_list" | "receive_batch") {
            return inbox::handle(self, req, action, emit);
        }
        if action == "close" {
            ensure!(
                self.session(req)?.protecting.is_empty(),
                "正在核验备份，请在完成后关闭图库"
            );
            if let Some(s) = self.current.as_mut() {
                review::shutdown(s)?;
            }
            self.current = None;
            self.grants.clear();
            return Ok(Value::Null);
        }
        if action == "motion_release" {
            let token = field(req, "token")?;
            let session = self.current.as_mut().context("图库未打开")?;
            session.playback.retain(|grant| grant.token != token);
            return Ok(Value::Null);
        }
        let op = || field(req, "operation_id");
        let batch = || field(req, "batch_id");
        let path = match action {
            "plan_export" | "snapshot" => self.dir(req, "target")?,
            "inventory" | "import" if field(req, "source")? == "workspace" => {
                current_workspace(value(req, "generation")?)?
            }
            "inventory" | "import" => self.dir(req, "source")?,
            _ => PathBuf::new(),
        };
        let session = self.current.as_mut().context("图库未打开")?;
        let cat = &mut session.catalog;
        cat.check_roots()?;
        let response = match action {
            "portable_browse" | "portable_receive" | "portable_history" => {
                let control = Progress::begin(&session.token, op()?)?;
                portable::handle(cat, req, || !control.live(), &emit)?
            }
            "stats" => to_value(cat.stats()?)?,
            "batches" => to_value(cat.batches()?)?,
            "items" => {
                to_value(cat.items(batch()?, value(req, "offset")?, value(req, "limit")?)?)?
            }
            "inventory" | "import" => {
                let workspace = req["source"] == "workspace";
                let device = device_source(&path)?;
                let control = Progress::begin(&session.token, op()?)?;
                let mut last = None::<Instant>;
                let progress = |n| {
                    if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(120)) {
                        last = Some(Instant::now());
                        emit(n);
                    }
                    control.live()
                };
                if action == "inventory" {
                    let options = InventoryOptions {
                        include_hidden: value(req, "include_hidden")?,
                        include_unknown: value(req, "include_unknown")?,
                        device_copy: device,
                    };
                    let operation = op()?;
                    let fingerprint = Sha256::digest(serde_json::to_vec(&req)?).to_vec();
                    let frozen = session.edits.values().find(|f| f.operation == operation);
                    if let Some(old) = frozen {
                        ensure!(
                            old.fingerprint == fingerprint,
                            "同一盘点操作的迁入记录不能改变"
                        );
                    }
                    let edits = if workspace && frozen.is_none() {
                        Some(FrozenEdits {
                            operation: operation.into(),
                            fingerprint,
                            generation: value(req, "generation")?,
                            edits: freeze(
                                &path,
                                value(req, "generation")?,
                                value(req, "edits")?,
                                &control,
                            )?,
                        })
                    } else {
                        None
                    };
                    let workspace_id = format!("workspace:{}:{operation}", session.token);
                    let inventory = cat.inventory_source_with(
                        if workspace { &workspace_id } else { operation },
                        &path,
                        &options,
                        progress,
                    )?;
                    if let Some(edits) = edits {
                        session.edits.insert(inventory.batch_id.clone(), edits);
                    }
                    to_value(inventory)?
                } else {
                    if workspace {
                        let generation: u64 = value(req, "generation")?;
                        ensure!(
                            session
                                .edits
                                .get(batch()?)
                                .is_some_and(|e| e.generation == generation),
                            "请先盘点当前工作集"
                        );
                    }
                    let report = cat.start_import_with(op()?, batch()?, &path, progress)?;
                    cat.assemble(batch()?)?;
                    to_value(report)?
                }
            }
            "assemble" => {
                let pending = cat.unassembled_batches()?;
                for id in &pending {
                    cat.assemble(id)?;
                }
                json!(pending.len())
            }
            "page" => to_value(cat.page(&value(req, "query")?)?)?,
            "view" => to_value(cat.load_view()?)?,
            "focus" => {
                cat.save_view(&value(req, "view")?)?;
                Value::Null
            }
            "decide" => {
                to_value(cat.apply_decision(op()?, &value::<Vec<Change>>(req, "changes")?)?)?
            }
            "undo" => to_value(cat.undo_decision(op()?, field(req, "original_id")?)?)?,
            "merge" => {
                to_value(cat.revise_assets(op()?, &value::<Vec<Revision>>(req, "revisions")?)?)?
            }
            "migration" => {
                let edits = session
                    .edits
                    .get(batch()?)
                    .context("临时会话已结束，请重新盘点工作集")?;
                current_workspace(edits.generation)?;
                ensure!(
                    cat.import_report(batch()?)?.state == "succeeded",
                    "请先完成整批接收"
                );
                let edits = &edits.edits;
                if req.get("approved").is_some() {
                    to_value(cat.confirm_migration(
                        op()?,
                        batch()?,
                        edits,
                        &value::<Vec<Proposal>>(req, "approved")?,
                    )?)?
                } else {
                    to_value(cat.migration_preview(batch()?, edits)?)?
                }
            }
            "plan_export" => {
                let plan = cat.plan_export(op()?, &path, &serde_json::from_value(req.clone())?)?;
                session
                    .exports
                    .insert(plan.plan_id.clone(), plan.digest.clone());
                to_value(plan)?
            }
            "commit_export" => {
                let (plan, digest) = (field(req, "plan_id")?, field(req, "digest")?);
                ensure!(
                    session.exports.get(plan).is_some_and(|d| d == digest),
                    "需在本会话重新预演"
                );
                to_value(cat.commit_export(op()?, plan, digest)?)?
            }
            "snapshot" => to_value(cat.snapshot(op()?, &path)?)?,
            _ => bail!("未知图库操作"),
        };
        Ok(response)
    }
}

fn state() -> Result<std::sync::MutexGuard<'static, Registry>> {
    STATE
        .lock()
        .map_err(|_| anyhow::anyhow!("图库会话异常，请重新启动"))
}
fn preview_path(registry: &Registry, req: &Value) -> Result<PathBuf> {
    let session = registry.session(req)?;
    let cat = &session.catalog;
    let asset = cat.asset(field(req, "asset_id")?)?;
    ensure!(
        asset.asset_rev == value::<i64>(req, "asset_rev")? && asset.state != "retired",
        "请刷新资产版本"
    );
    let member = asset
        .members
        .iter()
        .find(|m| {
            if req["action"] == "analysis_crop" {
                asset.state == "complete"
                    && matches!(m.role.as_str(), "photo" | "still" | "embedded" | "raw")
            } else {
                !matches!(m.role.as_str(), "sidecar" | "other")
            }
        })
        .context("没有可预览的主文件")?;
    cat.file_path(&member.file_id)
}

fn dispatch(
    app: tauri::AppHandle,
    req: Value,
    pending: Option<Progress>,
    gate: Option<Arc<review::Gate>>,
) -> Result<Value> {
    let notify = |n: u64| {
        let _ = app.emit(
            "catalog-progress",
            json!({"session":req["session"],"operation_id":req["operation_id"],"current":n}),
        );
    };
    match field(&req, "action")? {
        name if name.starts_with("review_") => review::handle(&req, name, gate),
        name if name.starts_with("preference_") => {
            local_vision::handle(&req, name, pending, notify)
        }
        name @ ("vision_status" | "vision_disconnect" | "vision_configure" | "vision_analyze"
        | "trial_comparison") => local_vision::handle(&req, name, pending, notify),
        name @ ("analyze" | "analysis_edit" | "analysis_train" | "suggestions"
        | "analysis_crop" | "vision_swap" | "vision_selection" | "trial_open"
        | "trial_list" | "trial_choice" | "trial_report") => {
            analysis::handle_queued(&req, name, pending, notify)
        }
        name if name.starts_with("protect_") => protection::handle(&req, name),
        name if name.starts_with("publish_") || name == "publications" => {
            immich::handle(&mut *state()?, &req, name, pending)
        }
        "pick" => {
            let Some(folder) = app.dialog().file().blocking_pick_folder() else {
                return Ok(Value::Null);
            };
            state()?.grant(&folder.into_path()?)
        }
        "motion" => motion::authorize(&STATE, &req).map(Value::String),
        "preview" => {
            let _permit = ImagePermit::acquire();
            let path = preview_path(&*state()?, &req)?;
            let rev = crate::scanner::revision(&path, None)?;
            let image = if value(&req, "large")? {
                thumb::get_preview(&path)?
            } else {
                thumb::get_thumb(&path)?
            };
            ensure!(
                preview_path(&*state()?, &req)? == path
                    && crate::scanner::revision(&path, None)? == rev,
                "原件已变化，请重新加载"
            );
            Ok(Value::String(base64_jpeg(image)))
        }
        _ => state()?.handle(&req, notify),
    }
}

#[tauri::command]
pub(super) async fn catalog_call(app: tauri::AppHandle, request: Value) -> Result<Value, String> {
    use tauri::Manager;
    if let Ok(path) = app.path().app_cache_dir() {
        local_vision::set_cache(path);
    }
    // Register before the worker queue and catalog lock. A cancellation
    // arriving while the previous operation finishes must reach this call.
    let gate = review::queued(&request);
    let pending = Progress::pending_publish(&request).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        dispatch(app, request, pending, gate).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}
