//! Device batches use a fresh, single-use tree grant. The process-local PIDLs
//! below are never serialized to the UI, database or snapshot.
use anyhow::{Context, Result};
use serde_json::{json, to_value, Value};
use tidy_catalog::Catalog;

#[cfg(windows)]
mod shell;
#[cfg(any(windows, test))]
mod tree;
#[cfg(windows)]
pub(super) use shell::original_name;

pub(crate) fn handle(
    cat: &mut Catalog,
    req: &Value,
    cancelled: impl Fn() -> bool + Sync,
    emit: impl Fn(u64) + Sync,
) -> Result<Value> {
    cat.check_roots()?;
    let action = req["action"].as_str().context("缺少设备操作")?;
    if action == "portable_history" {
        return Ok(if let Some(batch) = req["batch_id"].as_str() {
            to_value(cat.portable_items(batch, req["offset"].as_u64().unwrap_or(0), 100)?)?
        } else {
            json!({"supported":cfg!(windows),"batches":cat.portable_history()?})
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (cancelled, emit);
        anyhow::bail!("分批接收仅支持 Windows，请先将原件复制到本地目录")
    }
    #[cfg(windows)]
    {
        use anyhow::ensure;
        use std::sync::{LazyLock, Mutex};
        static GRANT: LazyLock<Mutex<tree::Grant>> = LazyLock::new(Default::default);
        let _guard = super::import_control::begin_import().map_err(anyhow::Error::msg)?;
        std::thread::scope(|s| {
            s.spawn(|| {
                let _sta = shell::Sta::enter()?;
                let session = req["session"].as_str().context("缺少图库会话")?;
                let mut grant = GRANT
                    .lock()
                    .map_err(|_| anyhow::anyhow!("设备浏览状态不可用"))?;
                let mut shell = shell::Shell;
                if action == "portable_browse" {
                    return Ok(to_value(grant.browse(
                        &mut shell,
                        session,
                        req["parent"].as_str(),
                    )?)?);
                }
                ensure!(
                    action == "portable_receive" && req["authorized"] == true,
                    "请明确确认设备来源"
                );
                let selection: Vec<String> = serde_json::from_value(req["selection"].clone())?;
                let mut selected = std::mem::take(&mut *grant);
                drop(grant);
                let op = req["operation_id"].as_str().context("缺少操作编号")?;
                let scan = selected.scan(&mut shell, session, &selection, &cancelled)?;
                ensure!(!cancelled(), "已取消设备枚举");
                let mut source = shell::Source(scan.handles);
                let mut last = None;
                let report = cat.receive_portable(
                    op,
                    &scan.device,
                    &scan.entries,
                    req["resume"].as_str(),
                    &mut source,
                    |n| {
                        if last != Some(n) {
                            emit(n);
                            last = Some(n)
                        }
                        !cancelled()
                    },
                )?;
                cat.assemble(&report.batch_id)?;
                Ok(to_value(report)?)
            })
            .join()
            .map_err(|_| anyhow::anyhow!("设备读取线程退出，请检查已接收记录"))?
        })
    }
}
