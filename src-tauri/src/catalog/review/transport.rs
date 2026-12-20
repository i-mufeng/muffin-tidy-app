//! Blocking transport is owned by one claimed request. Neither the registry
//! lock nor the job gate is held while a response is outstanding.
use super::*;
use tidy_catalog::review::Claim;

fn authorized(c: &Catalog, store: &Store, plan: &Plan) -> Result<()> {
    ensure!(store.cooldown()? <= now(), "尚在服务限流等待期");
    ensure!(
        plan.pilot || store.pilot(c)?.ready(),
        "请先完成合成试点并核对账单"
    );
    Ok(())
}

pub(super) fn confirm(req: &Value) -> Result<Value> {
    let key = field(req, "plan_id")?;
    let digest = field(req, "digest")?;
    let (gate, items) = with_session(req, |s| {
        let p = s.review.page.as_ref().context("请重新预演")?;
        p.check(key)?;
        ensure!(
            p.plan.digest == digest && !p.confirmed,
            "确认已使用或计划不符"
        );
        Ok((
            p.gate.clone(),
            p.slots
                .iter()
                .flat_map(|v| v.items.clone())
                .collect::<Vec<_>>(),
        ))
    })?;
    let _held = preview::verify(&items, &|| gate.live(""))?;
    with_session(req, |s| {
        let p = s.review.page.as_mut().context("请重新预演")?;
        p.check(key)?;
        ensure!(
            Arc::ptr_eq(&gate, &p.gate) && !p.confirmed && p.plan.digest == digest,
            "计划已更换"
        );
        let c = &mut s.catalog;
        let store = Store::open(c)?;
        let at = now();
        if p.plan.total_micros > 0 {
            authorized(c, &store, &p.plan)?;
        }
        preview::current(c, &items)?;
        let mut cache = vec![];
        for r in &p.plan.requests {
            ensure!(gate.live(&r.request_id), "请求已撤销，请重新预演");
            if r.group.mode == Mode::CacheOnly {
                let saved = store
                    .record(c, &r.group.set_key, at)?
                    .context("缓存失效，请重新预演")?;
                ensure!(
                    saved.masks == r.group.view_masks()?
                        && saved.request == r.group.request_key
                        && r.group.cache_digest.as_ref() == Some(&saved.receipt()?),
                    "缓存更改，请重新预演"
                );
                cache.push((r.request_id.clone(), saved));
            }
        }
        let flags = gate.lock()?;
        flags.check("")?;
        ensure!(flags.stopped.is_empty(), "授权范围已改变");
        c.review_confirm(field(req, "operation_id")?, &s.token, &p.plan, at)?;
        p.confirmed = true;
        p.expires = (at + 600).min((at + 28800).div_euclid(86400) * 86400 + 86400 - 28800);
        for (key, record) in cache {
            let i = p.find(&key)?;
            s.review.visible.insert(
                key,
                Visible {
                    record,
                    labels: p.slots[i].labels(),
                    seq: p.plan.seq,
                },
            );
        }
        for (slot, r) in p.slots.iter_mut().zip(&p.plan.requests) {
            if r.group.mode != Mode::Send {
                slot.release();
            }
        }
        drop(flags);
        status(s)
    })
}

type SendOnce = Box<dyn FnOnce() -> deepseek::Reply + Send>;
#[cfg(test)]
pub(super) type Hook = fn(usize) -> deepseek::Reply;
#[cfg(test)]
pub(super) static FAKE: Mutex<Option<Hook>> = Mutex::new(None);

fn prepare(body: deepseek::Request, library: &str, binding: &str, _n: usize) -> Result<SendOnce> {
    #[cfg(test)]
    if let Some(hook) = *FAKE.lock().unwrap() {
        return Ok(Box::new(move || hook(_n)));
    }
    let secret = vault::load_deepseek(library, binding)?;
    let http = deepseek::prepare(body, &secret.password)?;
    Ok(Box::new(move || http.send()))
}

struct Work {
    plan: Arc<Plan>,
    gate: Arc<Gate>,
    pos: usize,
    items: Vec<preview::Item>,
    covers: Vec<Cover>,
    mapping: Vec<usize>,
    labels: Vec<Value>,
    pilot: Option<String>,
    library: String,
    binding: String,
}
impl Work {
    fn open(s: &Session, plan: &str, key: &str) -> Result<Self> {
        let p = s.review.page.as_ref().context("预演已失效")?;
        p.check(plan)?;
        let pos = p.find(key)?;
        let slot = &p.slots[pos];
        ensure!(
            p.confirmed
                && p.gate.live(key)
                && p.plan.requests[pos].group.mode == Mode::Send
                && !slot.covers.is_empty(),
            "没有待交付的授权"
        );
        Ok(Self {
            plan: p.plan.clone(),
            gate: p.gate.clone(),
            pos,
            items: slot.items.clone(),
            covers: slot.covers.clone(),
            mapping: slot.mapping.clone(),
            labels: slot.labels(),
            pilot: p.pilot.clone(),
            library: s.catalog.library_id().into(),
            binding: s.catalog.review_binding()?.context("复评凭据已移除")?,
        })
    }
    fn item(&self) -> &Request {
        &self.plan.requests[self.pos]
    }
    fn live(&self) -> bool {
        self.gate.live(&self.item().request_id)
    }
    fn dispatch(
        &self,
        req: &Value,
    ) -> Result<Option<(Claim, std::thread::JoinHandle<deepseek::Reply>)>> {
        let r = self.item();
        let g = &r.group;
        let masks = g.view_masks()?;
        let body = deepseek::build_views(&self.covers, &masks)?;
        let hashes = g.jpeg_sha.iter().enumerate().flat_map(|(i, sha)| {
            std::iter::once(sha).chain(
                g.frames
                    .iter()
                    .filter(move |f| f.asset_index == i)
                    .map(|f| &f.jpeg_sha),
            )
        });
        ensure!(
            body.digest() == g.request_key && self.covers.iter().map(|v| &v.sha).eq(hashes),
            "成品或请求内容已变化"
        );
        let send = prepare(body, &self.library, &self.binding, masks.len())?;
        let _leases = preview::verify(&self.items, &|| self.live())?;
        with_session(req, |s| {
            let p = s.review.page.as_mut().context("计划已失效")?;
            p.check(&self.plan.plan_id)?;
            ensure!(
                Arc::ptr_eq(&p.plan, &self.plan) && p.confirmed && self.live(),
                "没有可用授权"
            );
            let c = &mut s.catalog;
            preview::current(c, &self.items)?;
            let store = Store::open(c)?;
            authorized(c, &store, &self.plan)?;
            ensure!(
                c.review_binding()?.as_ref() == Some(&self.binding),
                "凭据已更改"
            );
            let cached = store.record(c, &g.set_key, now())?.filter(|_| !g.refresh);
            if let Some(row) = &cached {
                if row.masks != masks || row.request != g.request_key || row.mapping != self.mapping
                {
                    c.review_cancel(&id(), &self.plan.plan_id, Some(&r.request_id), now())?;
                    p.slots[self.pos].release();
                    bail!("存在其他排列的缓存，请重新预演")
                }
            }
            let receipt = cached.as_ref().map(Record::receipt).transpose()?;
            let claimed = c.review_claim(
                field(req, "operation_id")?,
                &s.token,
                &self.plan,
                &r.request_id,
                value(req, "version")?,
                receipt.as_deref(),
                now(),
            )?;
            let Some(claim) = claimed else {
                if let Some(record) = cached {
                    s.review.visible.insert(
                        r.request_id.clone(),
                        Visible {
                            record,
                            labels: self.labels.clone(),
                            seq: self.plan.seq,
                        },
                    );
                }
                p.slots[self.pos].release();
                return Ok(None);
            };
            p.slots[self.pos].release();
            // Single handoff. A cancellation which wins this lock precludes
            // thread creation. Only a proven non-handoff may release money.
            let action = if now() < p.expires {
                self.gate.handoff(&r.request_id, send)
            } else {
                Err(anyhow::anyhow!("复评已超时"))
            };
            match action {
                Ok(worker) => Ok(Some((claim, worker))),
                Err(e) => {
                    c.review_unsent(&claim, now())?;
                    Err(e)
                }
            }
        })
    }

    fn finish(&self, req: &Value, claim: Claim, reply: deepseek::Reply) -> Result<Value> {
        let r = self.item();
        // Re-read all source digests outside STATE. Changes after handoff
        // invalidate the verdict, never the provider's usage.
        let files = preview::verify(&self.items, &|| self.live());
        with_session(req, |s| {
            let c = &mut s.catalog;
            let store = Store::open(c).ok();
            let at = now();
            let flags = self.gate.lock()?;
            let allow = files.is_ok()
                && flags.check(&r.request_id).is_ok()
                && s.review
                    .page
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&p.plan, &self.plan) && at < p.expires)
                && preview::current(c, &self.items).is_ok();
            let error = reply.failure();
            let mut outcome = Outcome {
                usage: reply.usage,
                verdict: reply.result,
                cache_digest: None,
                error,
            };
            let mut staged = None;
            let mut cache_failed = false;
            if let (true, Some(model)) = (allow, reply.model.as_deref()) {
                cache_failed = !store
                    .as_ref()
                    .is_some_and(|db| db.observe(model, reply.fingerprint.as_deref()).is_ok());
            }
            if let (true, Some(db), Some(verdict), Some(model)) = (
                allow && !cache_failed && error.is_none(),
                &store,
                &outcome.verdict,
                reply.model,
            ) {
                let row = Record {
                    set: r.group.set_key.clone(),
                    request: r.group.request_key.clone(),
                    mapping: self.mapping.clone(),
                    masks: r.group.view_masks()?,
                    verdict: verdict.clone(),
                    received: at,
                    model,
                    fingerprint: reply.fingerprint,
                };
                if db.stage(&row).is_ok() {
                    outcome.cache_digest = Some(row.receipt()?);
                    staged = Some(row);
                } else {
                    cache_failed = true;
                }
            }
            let result = c.review_finish(&self.plan, &claim, &outcome, allow, at)?;
            drop(flags);
            if cache_failed {
                // The disposable DB may still contain the previous model's
                // rows. Invalidate their receipts in the primary DB and
                // withdraw unsent work, without losing the settled usage.
                s.review.visible.clear();
                c.review_clear(&id(), at)?;
            }
            let accepted = matches!(result.state.as_str(), "ranked" | "abstained");
            if let Some(db) = store {
                if let Some(wait) = reply.retry_after {
                    db.pause_until(at.saturating_add(i64::try_from(wait).unwrap_or(i64::MAX)))?;
                }
                if let Some(kind) = &self.pilot {
                    if c.review_binding()?.as_ref() == Some(&self.binding)
                        && result.state != "discarded"
                    {
                        let mut trial = db.pilot(c)?;
                        trial.record(
                            kind,
                            &self.mapping,
                            outcome.usage.as_ref(),
                            outcome.verdict.as_ref().filter(|_| accepted),
                        );
                        db.save_pilot(c, &trial)?;
                    }
                }
                if let Some(record) = staged.filter(|_| accepted) {
                    s.review.visible.insert(
                        r.request_id.clone(),
                        Visible {
                            record,
                            labels: self.labels.clone(),
                            seq: self.plan.seq,
                        },
                    );
                }
            }
            let mut view = status(s)?;
            if cache_failed && view["note"].is_null() {
                view["note"] = json!(
                    "复评缓存写入失败，旧缓存已失效，未发送的组已停止。请核对费用后重新预演。"
                );
            }
            Ok(view)
        })
    }
}

pub(super) fn advance(req: &Value) -> Result<Value> {
    let plan = field(req, "plan_id")?;
    let key = field(req, "request_id")?;
    let mut work = with_session(req, |s| Work::open(s, plan, key))?;
    let started = work.dispatch(req);
    work.covers.clear();
    let (claim, worker) = match started {
        Ok(Some(v)) => v,
        Ok(None) => return with_session(req, status),
        Err(e) => {
            // Cancel only the failed reservation. A duplicate advance never
            // takes away a different group's authorization.
            let _ = with_session(req, |s| {
                if s.catalog.review_status(now())?.requests.iter().any(|r| {
                    r.request_id == key
                        && r.plan_id == plan
                        && r.state == "reserved"
                        && Some(r.version) == req["version"].as_i64()
                }) {
                    s.catalog.review_cancel(&id(), plan, Some(key), now())?;
                    if let Some(p) = &mut s.review.page {
                        if p.plan.plan_id == plan {
                            let i = p.find(key)?;
                            p.slots[i].release();
                        }
                    }
                }
                Ok(())
            });
            return Err(e);
        }
    };
    let reply = worker
        .join()
        .unwrap_or_else(|_| deepseek::parse(599, b"", work.items.len()));
    work.finish(req, claim, reply)
}
