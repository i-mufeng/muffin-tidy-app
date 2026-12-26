//! Native-only cover and motion review. No IPC accepts a path, model, secret, body or verdict.
mod gate;
mod preview;
mod store;
#[cfg(test)]
mod tests;
mod transport;
use super::*;
use crate::vision::{
    deepseek,
    derivative::{self, Cover},
};
pub(crate) use gate::{queued, Gate};
use preview::Slot;
use store::{Record, Store, Trial};
use tauri::http::{Request as HttpRequest, Response};
use tidy_catalog::review::{
    Adjustment, Frozen, Group, Limits, Mode, Outcome, Plan, Request, Usage, Verdict,
};
const LABELS: [&str; 4] = ["A", "B", "C", "D"];
fn digest(value: &impl serde::Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
#[cfg(not(test))]
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
#[cfg(test)]
fn now() -> i64 {
    1797700000
}

#[derive(Default)]
pub(super) struct Review {
    page: Option<Page>,
    operations: HashMap<String, Operation>,
    visible: HashMap<String, Visible>,
    // Opaque set digest and label order only, never an authorization.
    paired_orders: HashMap<String, Vec<usize>>,
    preparing: bool,
}
struct Operation {
    digest: String,
    succeeded: bool,
}
struct Visible {
    record: Record,
    labels: Vec<Value>,
    seq: i64,
}
struct Page {
    plan: Arc<Plan>,
    gate: Arc<Gate>,
    slots: Vec<Slot>,
    confirmed: bool,
    expires: i64,
    pilot: Option<String>,
}
impl Page {
    fn find(&self, key: &str) -> Result<usize> {
        self.plan
            .requests
            .iter()
            .position(|r| r.request_id == key)
            .context("请求不在该计划")
    }
    fn check(&self, plan: &str) -> Result<()> {
        ensure!(
            self.plan.plan_id == plan && self.gate.live("") && self.expires > now(),
            "预演已失效，请重新预演"
        );
        Ok(())
    }
}
fn with_session<T>(req: &Value, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let mut reg = state()?;
    reg.session(req)?;
    f(reg.current.as_mut().context("图库已关闭")?)
}
fn retire(s: &mut Session) -> Result<()> {
    if let Some(page) = &s.review.page {
        page.gate.lock()?.all = true;
        if page.confirmed {
            s.catalog
                .review_cancel(&id(), &page.plan.plan_id, None, now())?;
        }
    }
    s.review.page = None;
    Ok(())
}
pub(super) fn shutdown(s: &mut Session) -> Result<()> {
    gate::revoke(Some(&s.token), None, None);
    s.review.page = None;
    s.review.visible.clear();
    s.review.paired_orders.clear();
    s.catalog.review_close()
}
// Unexpected reload/close cannot leave a reusable approval.
pub(crate) fn webview_gone() {
    gate::revoke(None, None, None);
    if let Ok(mut r) = state() {
        if let Some(s) = r.current.as_mut() {
            let _ = shutdown(s);
        }
    }
}
pub(super) fn invalidate(s: &mut Session, erase: bool) -> Result<()> {
    s.vision.clear_ranks();
    retire(s)?;
    s.review.visible.clear();
    s.review.paired_orders.clear();
    if erase {
        let _ = Store::open(&s.catalog).and_then(|d| d.clear());
    }
    Ok(())
}
fn sweep(s: &mut Session) -> Result<()> {
    if let Some(p) = &s.review.page {
        if now() >= p.expires
            || !p.gate.live("")
            || p.plan.seq != s.catalog.change_seq()?
            || p.plan.generation != s.catalog.review_generation()?
        {
            retire(s)?;
        }
    }
    Ok(())
}
pub(crate) fn start_sweeper() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(2));
        if let Ok(mut reg) = STATE.try_lock() {
            if let Some(s) = reg.current.as_mut().filter(|s| s.review.page.is_some()) {
                let _ = sweep(s);
            }
        }
    });
}

fn image(reg: &Registry, req: &HttpRequest<Vec<u8>>) -> Option<Vec<u8>> {
    if req.method() != "GET" || req.uri().query().is_some() {
        return None;
    }
    let token = req.uri().path().strip_prefix('/')?;
    let s = reg.current.as_ref()?;
    let p = s.review.page.as_ref()?;
    if p.expires <= now()
        || p.plan.seq != s.catalog.change_seq().ok()?
        || p.plan.generation != s.catalog.review_generation().ok()?
    {
        return None;
    }
    for (slot, request) in p.slots.iter().zip(&p.plan.requests) {
        if let Some(i) = slot.tokens.iter().position(|v| v == token) {
            let guard = p.gate.lock().ok()?;
            guard.check(&request.request_id).ok()?;
            if guard.sent.contains(&request.request_id) {
                return None;
            }
            return Some(slot.covers.get(i)?.jpeg.to_vec());
        }
    }
    None
}
pub(crate) fn serve(req: HttpRequest<Vec<u8>>, res: tauri::UriSchemeResponder) {
    tauri::async_runtime::spawn_blocking(move || {
        let data = state().ok().and_then(|reg| image(&reg, &req));
        res.respond(
            Response::builder()
                .status(if data.is_some() { 200 } else { 403 })
                .header("Content-Type", "image/jpeg")
                .header("Cache-Control", "no-store, private")
                .header("X-Content-Type-Options", "nosniff")
                .body(data.unwrap_or_default())
                .expect("fixed review headers"),
        )
    });
}
fn reason(code: &str) -> &'static str {
    match code {
        "auth" => "凭据验证未通过，请重新绑定",
        "balance" => "余额不足，请核对服务商账户",
        "rate_limit" => "服务商限流，请等待后重新预演",
        "transport" | "timeout" => "连接中断或超时，复核账单后再操作",
        "contract" => "模型或响应契约已变化，已停止发送",
        "invalid" => "未得到完整有效的排序，保留本地结果",
        "server" => "服务暂不可用",
        "parameters" => "服务商未接受请求参数",
        "cache_hit" => "已从本机复用结果",
        "missing_usage" | "unknown" => "无法确认计费，请核对账单",
        "expired" => "授权已过期",
        "cancelled" => "已停止，已发请求仍可能计费",
        "not_delivered" => "未交给传输进程",
        "overrun" | "budget" => "估计费用超出额度，请重新设限",
        "legacy_requires_evaluation" => "升级后请先评估原有配置",
        _ => "本次授权不可用，请重新核对",
    }
}
// Record.verdict already uses the shuffled display labels, for both a
// cache hit and a new delivery. Mapping it a second time swaps the subjects.
fn opinions(v: &Visible) -> Option<tidy_catalog::analysis::fusion::Advice> {
    if !(2..=4).contains(&v.labels.len()) || v.record.masks.iter().any(|&m| m != 0) {
        return None;
    }
    let mut local = vec![];
    let mut mapping = vec![];
    for (i, item) in v.labels.iter().enumerate() {
        let name = item["label"].as_str()?;
        if name != LABELS[i] || !item["asset_id"].is_string() {
            return None;
        }
        let rank = item["local_rank"].as_u64().unwrap_or(u64::MAX);
        local.push((
            rank,
            (
                name.to_owned(),
                item["local_score"].as_f64().map(|v| v / 100.),
            ),
        ));
        mapping.push(name.to_owned());
    }
    local.sort_by_key(|(rank, _)| *rank);
    let local = local.into_iter().map(|(_, pair)| pair).collect::<Vec<_>>();
    Some(tidy_catalog::analysis::fusion::compare(
        &local,
        &mapping,
        Some(&v.record.verdict),
    ))
}
fn status(s: &mut Session) -> Result<Value> {
    sweep(s)?;
    let c = &s.catalog;
    let at = now();
    let seq = c.change_seq()?;
    let v = c.review_status(at)?;
    // Keep filenames and local scores only for the ledger's visible window.
    let displayed: HashSet<_> = v.requests.iter().map(|r| r.request_id.as_str()).collect();
    s.review
        .visible
        .retain(|key, row| row.seq == seq && displayed.contains(key.as_str()));
    let store = Store::open(c).ok();
    let pilot = store
        .as_ref()
        .and_then(|x| x.pilot(c).ok())
        .unwrap_or_default();
    let remaining = store
        .as_ref()
        .and_then(|d| d.cooldown().ok())
        .unwrap_or(0)
        .saturating_sub(at)
        .max(0);
    let ready = pilot.ready() && v.configured && v.enabled && v.quote_valid && remaining == 0;
    let mut jobs = vec![];
    for r in &v.requests {
        let charge = v
            .charges
            .iter()
            .find(|q| q.plan_id == r.plan_id && q.request_no == r.request_no);
        let page = s
            .review
            .page
            .as_ref()
            .filter(|p| p.plan.plan_id == r.plan_id && p.gate.live(&r.request_id));
        let seen = s.review.visible.get(&r.request_id).filter(|row| {
            row.seq == seq && matches!(r.state.as_str(), "ranked" | "cached" | "abstained")
        });
        let seen = match (seen, store.as_ref()) {
            (Some(v), Some(db)) => {
                // Even an A → B → A provider rotation invalidates A's old
                // ranks. Require the exact live sidecar and catalog receipt.
                match db.record(c, &v.record.set, at)? {
                    Some(current) if current.receipt()? == v.record.receipt()? => Some(v),
                    _ => None,
                }
            }
            _ => None,
        };
        let labels = seen.map(|v| v.labels.clone()).or_else(|| {
            page.and_then(|p| p.slots.get(r.request_no as usize))
                .map(Slot::labels)
        });
        let scope = labels.as_ref().map(|items| {
            if items.iter().any(|v| {
                v["frames"]
                    .as_array()
                    .is_some_and(|frames| !frames.is_empty())
            }) {
                "with_frames"
            } else {
                "cover_only"
            }
        });
        let row_note = r.reason.as_deref().map(reason).or_else(|| {
            (seen.is_none() && matches!(r.state.as_str(), "ranked" | "abstained" | "cached"))
                .then_some("当前会话无法展示建议，请核对费用。查看已有缓存不会重新发送。")
        });
        jobs.push(json!({"plan_id":r.plan_id,"request_id":r.request_id,"number":r.request_no+1,
           "version":r.version,"state":r.state,"note":row_note,"charge_state":charge.map(|q|&q.state),"budget_day":charge.map(|q|&q.budget_day),"labels":labels,"scope":scope,"result":seen.map(|v|&v.record.verdict),"fusion":seen.and_then(opinions),
           "expires_at":page.map(|p|p.expires),"amount_micro":charge.map_or(0,|q|q.settled_micros.unwrap_or(q.reserved_micros)),
           "input_tokens":charge.and_then(|q|q.prompt_tokens),"output_tokens":charge.and_then(|q|q.completion_tokens)}));
    }
    let unknown=v.charges.iter().filter(|q|q.state=="unknown").map(|q|json!({"attempt_id":q.attempt_id,"version":q.version,"amount_micro":q.reserved_micros,"number":q.request_no+1,"plan_id":q.plan_id,"budget_day":q.budget_day})).collect::<Vec<_>>();
    let note = if store.is_none() {
        Some("本机复评缓存不可用，禁止外发。可停用或断开凭据。".into())
    } else if remaining > 0 {
        Some(format!("服务限流，至少等待 {remaining} 秒再重新预演"))
    } else if !v.quote_valid {
        Some("计价版本已过期或时钟异常，暂停外发".to_owned())
    } else {
        v.paused_reason.as_deref().map(reason).map(str::to_owned)
    };
    Ok(
        json!({"seq":seq,"can_send":ready,"configured":v.configured,"enabled":v.enabled,
        "cleanup_pending":!c.review_pending()?.is_empty(),"model":deepseek::MODEL,"revision":v.generation.to_string(),
        "batch_micro":v.limits.batch_micros,"day_micro":v.limits.day_micros,"day_calls":v.limits.day_requests,
        "used_micro":v.settled_micros,"reserved_micro":v.reserved_micros,"unknown_micro":v.unknown_micros,"remaining_micro":v.remaining_micros,
        "used_calls":v.used_count,"reserved_calls":v.reserved_count,"remaining_calls":v.remaining_count,"jobs":jobs,
        "unknown":unknown,"note":note,"pilot":pilot.view(),"price_rev":v.price_rev}),
    )
}

fn clean(c: &mut Catalog) -> Result<()> {
    for reference in c.review_pending()? {
        if c.review_binding()?.as_ref() != Some(&reference)
            && vault::delete_deepseek(c.library_id(), &reference).is_ok()
        {
            c.review_cleaned(&reference)?;
        }
    }
    Ok(())
}
fn configure(req: &Value) -> Result<Value> {
    let op = field(req, "operation_id")?;
    let action = field(req, "update")?;
    let revision = with_session(req, |s| {
        invalidate(s, false)?;
        s.catalog.review_generation()
    })?;
    let secret = if action == "connect" {
        Some(vault::prompt_deepseek()?)
    } else {
        None
    };
    with_session(req, |s| {
        let c = &mut s.catalog;
        let prior = c.review_status(now())?;
        ensure!(revision == prior.generation, "配置已变化，请重新打开设置");
        let old = c.review_binding()?;
        let mut pending = vault::Pending::new();
        let mut binding = old.clone();
        let mut enabled = prior.enabled;
        let mut limits = prior.limits;
        match action {
            "clear" => {
                c.review_clear(op, now())?;
                Store::open(c)?.clear()?;
                return status(s);
            }
            "cleanup" => {
                clean(c)?;
                return status(s);
            }
            "connect" => {
                let next = id();
                let login = secret.as_ref().context("凭据录入已取消")?;
                deepseek::check_key(&login.password)?;

                pending.store_deepseek(c.library_id(), &next, login)?;
                binding = Some(next);
                enabled = false;
            }
            "disconnect" => {
                binding = None;
                enabled = false;
            }
            "enable" => {
                ensure!(cfg!(windows), "当前平台不支持系统凭据");
                ensure!(Store::open(c)?.cooldown()? <= now(), "限流尚未结束");
                enabled = true;
            }
            "disable" => enabled = false,
            "limits" => {
                limits = Limits {
                    batch_micros: value(req, "batch_micro")?,
                    day_micros: value(req, "day_micro")?,
                    day_requests: value(req, "day_calls")?,
                };
                ensure!(
                    limits.batch_micros > 0
                        && limits.batch_micros <= limits.day_micros
                        && limits.day_micros <= 1_000_000_000
                        && (1..=100_000).contains(&limits.day_requests),
                    "限额超出范围"
                );
            }
            _ => bail!("未知配置操作"),
        }

        c.review_configure(op, binding.as_deref(), enabled, &limits, now())?;
        pending.commit();
        clean(c)?;
        if old != binding {
            let _ = Store::open(c).and_then(|d| d.clear());
        }
        status(s)
    })
}

fn cancel(s: &mut Session, req: &Value) -> Result<()> {
    let plan = field(req, "plan_id")?;
    let key = req["request_id"].as_str();
    if let Some(page) = s.review.page.as_mut().filter(|p| p.plan.plan_id == plan) {
        if page.confirmed {
            s.catalog
                .review_cancel(field(req, "operation_id")?, plan, key, now())?;
        }
        if let Some(key) = key {
            let i = page.find(key)?;
            page.slots[i].release();
            s.review.visible.remove(key);
        } else {
            s.review.page = None;
        }
    }
    Ok(())
}

pub(super) fn handle(req: &Value, action: &str, gate: Option<Arc<Gate>>) -> Result<Value> {
    if action == "review_status" {
        return with_session(req, status);
    }
    let op = field(req, "operation_id")?;
    let repeat = with_session(req, |s| {
        ensure!(op.len() <= 128, "无效操作编号");
        let body = digest(req)?;
        if let Some(last) = s.review.operations.get(op) {
            ensure!(last.digest == body, "同一操作编号内容不同");
            ensure!(action != "review_preview", "请重新预演");
            // A failed or still-running IPC has no success receipt. Never
            // report it as successful or execute a possible handoff twice.
            ensure!(last.succeeded, "该操作尚未成功，请刷新复评状态");
            return Ok(true);
        }
        ensure!(s.review.operations.len() < 100_000, "请重新打开图库");
        if action == "review_preview" {
            ensure!(!s.review.preparing, "预演正在生成");
            s.review.preparing = true;
        }
        s.review.operations.insert(
            op.to_owned(),
            Operation {
                digest: body,
                succeeded: false,
            },
        );
        Ok(false)
    })?;
    if repeat {
        return with_session(req, status);
    }
    let result = match action {
        "review_preview" => {
            let r = gate
                .context("缺少复评令牌")
                .and_then(|gate| preview::create(req, gate));
            let _ = with_session(req, |s| {
                s.review.preparing = false;
                Ok(())
            });
            return r;
        }
        "review_configure" => configure(req),
        "review_confirm" => transport::confirm(req),
        "review_advance" => transport::advance(req),
        _ => with_session(req, |s| {
            match action {
                "review_cancel" | "review_end" => cancel(s, req)?,
                "review_reset" => retire(s)?,
                "review_verify_pilot" => {
                    let store = Store::open(&s.catalog)?;
                    let mut trial = store.pilot(&s.catalog)?;
                    let amount = value::<i64>(req, "amount_micro")?;
                    ensure!(
                        trial.valid == 3
                            && trial.reverse
                            && !trial.verified
                            && (0..=1_000_000_000).contains(&amount)
                            && s.catalog.review_status(now())?.unknown_micros == 0,
                        "请完成三组试点并核对未决费用"
                    );
                    trial.verified = true;
                    trial.verification = Some((op.into(), amount));
                    trial.billed_micro = Some(amount);
                    store.save_pilot(&mut s.catalog, &trial)?;
                }
                "review_exclude" => {
                    invalidate(s, false)?;
                    let rows: Vec<Revision> = value(req, "selected")?;
                    s.catalog
                        .review_exclude(op, &rows, value(req, "exclude")?, now())?;
                    Store::open(&s.catalog)?.clear()?;
                }
                "review_reconcile" => {
                    let reason = match field(req, "reason")? {
                        "billed" => Adjustment::BillVerified,
                        "not_billed" => Adjustment::NotBilled,
                        _ => bail!("未知对账原因"),
                    };
                    s.catalog.review_reconcile(
                        op,
                        field(req, "attempt_id")?,
                        value(req, "version")?,
                        value(req, "amount_micro")?,
                        reason,
                        now(),
                    )?;
                }
                _ => bail!("未知复评操作"),
            }
            status(s)
        }),
    }?;
    with_session(req, |s| {
        s.review
            .operations
            .get_mut(op)
            .context("复评操作已失效")?
            .succeeded = true;
        Ok(result)
    })
}
