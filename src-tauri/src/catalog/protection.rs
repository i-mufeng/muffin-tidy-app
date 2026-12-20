//! Automatic jobs use a short database cut and return a fenced receipt after
//! the child process and the independent read-back have both finished.
use super::{field, state, value, vault, Registry};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, to_value, Value};
use std::{path::PathBuf, time::Duration};
use tidy_catalog::{id, protection::*, Catalog};

fn executable() -> Result<PathBuf> {
    let binary = std::env::current_exe()?;
    let path = binary
        .parent()
        .context("无法确定程序位置")?
        .join("restic.exe");
    let hash = tidy_core::staging::hash_path(&path)
        .context("请在程序旁放置 Restic 0.20.0 Windows x64 官方版并命名为 restic.exe")?;
    ensure!(
        hex::encode(hash) == "2683eb2b061f11568b9132ac0242f183ba4b3a0ed7630f1186a57e889c82a0e2",
        "Restic 文件不符合已验证的 Windows x64 版本"
    );
    Ok(path)
}
fn destination(reg: &Registry, req: &Value) -> Result<Destination> {
    match (req["disk"].as_str(), req["rest"].as_str()) {
        (Some(_), None) => Ok(Destination::Disk(reg.dir(req, "disk")?)),
        (None, Some(s)) => {
            let u = url::Url::parse(s).context("REST 仓库地址无效")?;
            ensure!(
                s.starts_with("https://")
                    && u.host_str().is_some()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && !s.contains(['@', '#', '?', '%', '\\'])
                    && !s.chars().any(|c| c.is_control() || c.is_whitespace())
                    && !s.split('/').any(|s| matches!(s, "." | "..")),
                "只支持不含凭据、查询和跳转的 HTTPS 仓库地址"
            );
            Ok(Destination::Rest(u.to_string()))
        }
        _ => bail!("请选择一处仓库"),
    }
}
fn location(dest: &Destination) -> String {
    match dest {
        Destination::Disk(p) => p.to_string_lossy().into_owned(),
        Destination::Rest(s) => s.clone(),
    }
}
fn settings(req: &Value, key_ref: String) -> Result<Settings> {
    Ok(Settings {
        key_ref,
        interval_hours: value(req, "interval_hours")?,
        upload_kib: value(req, "upload_kib")?,
        download_kib: value(req, "download_kib")?,
    })
}
fn prompt(
    dest: &Destination,
    authenticate: bool,
    persist: Option<(&str, &str, &mut vault::Pending)>,
) -> Result<Restic> {
    let exe = executable()?;
    let location = location(dest);
    let mut persist = persist;
    let label = if persist.is_some() {
        "保存在此电脑的 Windows 凭据管理器，请另存恢复密钥。"
    } else {
        "仅本次提取使用。"
    };
    let password = vault::prompt(
        "Restic · 仓库密码",
        &format!("{location}\n在用户名处填写仓库标记，密码处填写仓库加密口令。{label}"),
    )?;
    let mut tool = Restic::new(&exe, RESTIC_VERSION, password.password.to_string())?;
    if authenticate {
        ensure!(
            matches!(dest, Destination::Rest(_)),
            "本地磁盘不使用 REST 账号"
        );
        let account = vault::prompt(
            "Restic · REST 服务账号",
            &format!("{location}\n请填写 REST 服务用户名和密码。{label}"),
        )?;
        tool = tool.with_rest_credentials(account.user.clone(), account.password.to_string())?;
        if let Some((library, key, pending)) = persist.as_mut() {
            pending.save("rest", library, &location, key, &account)?;
        }
    }
    if let Some((library, key, pending)) = persist {
        pending.save("restic", library, &location, key, &password)?;
    }
    Ok(tool)
}
fn saved_tool(library: &str, t: &TargetStatus) -> Result<Restic> {
    let location = location(&t.destination);
    let key = &t.settings.key_ref;
    let pass = vault::load("restic", library, &location, key)?;
    let mut tool = Restic::new(&executable()?, RESTIC_VERSION, pass.password.to_string())?;
    if key.starts_with("auth-") {
        let auth = vault::load("rest", library, &location, key)?;
        tool = tool.with_rest_credentials(auth.user, auth.password.to_string())?;
    }
    Ok(tool)
}
fn lookup(cat: &Catalog, target_id: &str) -> Result<TargetStatus> {
    cat.protection_status()?
        .into_iter()
        .find(|s| s.target_id == target_id)
        .context("目标已失效")
}
// Keep the session alive through native preflight and receipt persistence,
// even when a scheduled job has no active foreground panel.
struct Running<'a> {
    token: &'a str,
    target: &'a str,
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = state() {
            if let Some(s) = guard.current.as_mut().filter(|s| s.token == self.token) {
                s.protecting.remove(self.target);
            }
        }
    }
}
fn run(
    token: &str,
    target_id: &str,
    verify: Option<&str>,
    force: bool,
) -> Result<Option<TargetStatus>> {
    let (library, status) = {
        let mut guard = state()?;
        let session = guard
            .current
            .as_mut()
            .filter(|s| s.token == token)
            .context("图库已关闭")?;
        let status = lookup(&session.catalog, target_id)?;
        if !force
            && (status.settings.interval_hours == 0
                || (!status.pending_changes
                    && status.latest.is_some()
                    && status.state == "verified")
                || status.next_due > chrono::Utc::now().timestamp())
        {
            return Ok(None);
        }
        ensure!(
            status.state != "running" && session.protecting.insert(target_id.into()),
            "该仓库已有运行中的任务"
        );
        (session.catalog.library_id().to_owned(), status)
    };
    let _running = Running {
        token,
        target: target_id,
    };
    let tool = saved_tool(&library, &status);
    let offline = tool
        .as_ref()
        .is_ok_and(|t| t.check_target(&status).is_err());
    let (job, tool) = {
        let mut guard = state()?;
        let session = guard
            .current
            .as_mut()
            .filter(|s| s.token == token)
            .context("图库已关闭")?;
        let key = &status.settings.key_ref;
        ensure!(
            &lookup(&session.catalog, target_id)?.settings.key_ref == key,
            "目标已重新绑定"
        );
        let tool = match tool {
            Ok(tool) => tool,
            Err(e) => {
                session
                    .catalog
                    .mark_protection_unavailable(target_id, key, force)?;
                return Err(e);
            }
        };
        if offline {
            let current = session
                .catalog
                .mark_protection_offline(target_id, key, force)?;
            return Ok(Some(current));
        }
        let job = match verify {
            Some(generation) => session.catalog.begin_verification(target_id, generation)?,
            None => {
                let Some(job) = session.catalog.begin_protection(target_id, force)? else {
                    return if force {
                        Ok(Some(lookup(&session.catalog, target_id)?))
                    } else {
                        Ok(None)
                    };
                };
                job
            }
        };
        (job, tool)
    };
    let result = job.execute(&tool);
    let mut guard = state()?;
    let session = guard
        .current
        .as_mut()
        .filter(|s| s.token == token)
        .context("拒绝旧会话回执")?;
    Ok(Some(session.catalog.finish_protection(result)?))
}
pub(super) fn handle(req: &Value, action: &str) -> Result<Value> {
    if action == "protect_extract" {
        let (dest, index, output) = {
            let guard = state()?;
            ensure!(guard.current.is_none(), "请先关闭活动图库");
            (
                destination(&guard, req)?,
                guard.dir(req, "index")?,
                guard.dir(req, "output")?,
            )
        };
        ensure!(
            tidy_core::paths::independent(&index, &output),
            "引导和提取目录必须互相独立"
        );
        let digest = field(req, "digest")?;
        Restic::read_card(&index, digest)?;
        let tool = prompt(&dest, req["authenticate"] == true, None)?;
        {
            let guard = state()?;
            ensure!(
                guard.current.is_none()
                    && destination(&guard, req)? == dest
                    && guard.dir(req, "index")? == index
                    && guard.dir(req, "output")? == output,
                "提取目录发生变化"
            );
        }
        return Ok(to_value(
            tool.extract_with_index(&dest, &index, digest, &output)?,
        )?);
    }
    let token = field(req, "session")?;
    let target = || field(req, "target_id");
    if matches!(action, "protect_run" | "protect_verify") {
        let verify = (action == "protect_verify")
            .then(|| field(req, "generation_id"))
            .transpose()?;
        return Ok(to_value(
            run(token, target()?, verify, true)?.context("当前没有可执行任务")?,
        )?);
    }
    let mut reg = state()?;
    let session = reg.session(req)?;
    let cat = &session.catalog;
    let library = cat.library_id().to_owned();
    let response = match action {
        "protect_bind" | "protect_rebind" => {
            let rebind = action == "protect_rebind";
            let dest = if rebind {
                lookup(cat, target()?)?.destination
            } else {
                destination(&reg, req)?
            };
            if !rebind {
                if let Destination::Disk(dir) = &dest {
                    ensure!(&cat.destination(dir)? == dir, "请重新选择仓库目录");
                }
            }
            let authenticate = req["authenticate"] == true;
            let key = if authenticate {
                format!("auth-{}", id())
            } else {
                id()
            };
            let mut pending = vault::Pending::new();
            let tool = prompt(&dest, authenticate, Some((&library, &key, &mut pending)))?;
            if !rebind {
                ensure!(destination(&reg, req)? == dest, "仓库位置发生变化");
            }
            let cat = &mut reg.current.as_mut().context("图库已关闭")?.catalog;
            let saved = if rebind {
                cat.rebind_protection(&tool, target()?, key)?
            } else {
                cat.bind_protection(&tool, dest, settings(req, key)?, value(req, "initialize")?)?
            };
            pending.commit();
            to_value(saved)?
        }
        "protect_status" => to_value(cat.protection_status()?)?,
        "protect_missing" => to_value(cat.protection_missing(
            target()?,
            value(req, "offset")?,
            value(req, "limit")?,
        )?)?,
        "protect_configure" => {
            let t = lookup(cat, target()?)?;
            let options = settings(req, t.settings.key_ref)?;
            to_value(
                reg.current
                    .as_mut()
                    .context("图库已关闭")?
                    .catalog
                    .configure_protection(target()?, options)?,
            )?
        }
        "protect_index" => {
            let output = reg.dir(req, "output")?;
            let t = lookup(cat, target()?)?;
            let generation = field(req, "generation_id")?;
            let card = t
                .history
                .iter()
                .find(|h| h.generation_id == generation && h.phase == "verified")
                .and_then(|h| h.card.as_ref())
                .context("需要已核验的备份代次")?;
            cat.destination(&output)?;
            let tool = saved_tool(&library, &t)?;
            drop(reg);
            let digest = tool.export_index(&t.destination, card, &output)?;
            let guard = state()?;
            ensure!(guard.dir(req, "output")? == output, "导出目录已变化");
            guard.session(req)?.catalog.record_protection_index(
                target()?,
                generation,
                &output,
                &digest,
            )?;
            to_value(digest)?
        }
        _ => bail!("未知保护操作"),
    };
    Ok(response)
}
pub(crate) fn start_scheduler(app: tauri::AppHandle) {
    use tauri::Emitter;
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(30));
        let mut due = {
            let Ok(guard) = super::STATE.try_lock() else {
                continue;
            };
            let Some(session) = guard.current.as_ref() else {
                continue;
            };
            let Ok(targets) = session.catalog.protection_status() else {
                continue;
            };
            let now = chrono::Utc::now().timestamp();
            targets
                .into_iter()
                .filter(|t| {
                    t.state != "running"
                        && t.settings.interval_hours > 0
                        && t.next_due <= now
                        && (t.pending_changes || t.latest.is_none() || t.state != "verified")
                })
                .filter(|t| !session.protecting.contains(&t.target_id))
                .map(|t| {
                    (
                        matches!(t.destination, Destination::Rest(_)),
                        session.token.clone(),
                        t.target_id,
                    )
                })
                .collect::<Vec<_>>()
        };
        // Serialize full-library staging. An offline remote must not delay
        // a due independent disk on the same pass.
        due.sort_by_key(|(remote, _, _)| *remote);
        for (_, token, id) in due {
            let outcome = run(&token, &id, None, false);
            let ok = matches!(outcome,Ok(Some(ref t)) if t.state=="verified");
            let _ = app.emit(
                "catalog-protection",
                json!({"session":token,"target_id":id,"verified":ok}),
            );
        }
    });
}
