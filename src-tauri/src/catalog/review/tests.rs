//! Full V08-V12 bridge with a generated v4 library and a counted transport.
use super::*;
#[cfg(windows)]
mod motion;
use std::sync::atomic::{AtomicUsize, Ordering};
static CALLS: AtomicUsize = AtomicUsize::new(0);
fn fake(n: usize) -> deepseek::Reply {
    CALLS.fetch_add(1, Ordering::SeqCst);
    let order = &LABELS[..n];
    let evidence = order
        .iter()
        .map(|id| json!({"id":id,"view":"cover","tags":["framing"]}))
        .collect::<Vec<_>>();
    let content = json!({"v":1,"result":"rank","order":order,"evidence":evidence}).to_string();
    let envelope = json!({"model":"deepseek-flash","usage":{"prompt_tokens":100,"completion_tokens":12},
        "choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]});
    deepseek::parse(200, &serde_json::to_vec(&envelope).unwrap(), n)
}
// The hook runs on the transport thread. Calling the bridge here would
// deadlock if network I/O still owned STATE or the short handoff gate.
fn revoke_after_handoff(n: usize) -> deepseek::Reply {
    let req = {
        let reg = state().unwrap();
        let s = reg.current.as_ref().unwrap();
        let page = s.review.page.as_ref().unwrap();
        json!({"session":s.token,"action":"review_cancel","operation_id":id(),
            "plan_id":page.plan.plan_id,"request_id":page.plan.requests[0].request_id})
    };
    handle(&req, "review_cancel", queued(&req)).unwrap();
    fake(n)
}
struct Cleanup;
impl Drop for Cleanup {
    fn drop(&mut self) {
        *transport::FAKE.lock().unwrap() = None;
        if let Ok(mut reg) = state() {
            *reg = Registry::default();
        }
    }
}
#[test]
fn synthetic_pilot_real_derivatives_and_replays() -> Result<()> {
    let _lock = REGISTRY_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir()?;
    let [root, media, source, cache] =
        ["index", "media", "input", "cache"].map(|n| tmp.path().join(n));
    for path in [&root, &media, &source, &cache] {
        std::fs::create_dir(path)?;
    }
    for i in 0..4 {
        let frame =
            image::RgbImage::from_fn(180, 128, |x, y| image::Rgb([x as u8, y as u8, i * 50]));
        frame.save(source.join(format!("private-{i}.jpg")))?;
    }
    let mut reg = Registry::default();
    let index = reg.grant(&root)?;
    let originals = reg.grant(&media)?;
    let src = reg.grant(&source)?;
    let opened = reg.handle(
        &json!({"action":"open","create":true,"root":index["token"],"media":originals["token"]}),
        |_| {},
    )?;
    let session = &opened["session"];
    let batch=reg.handle(&json!({"action":"inventory","session":session,"operation_id":id(),"source":src["token"],"include_unknown":false,"include_hidden":false}),|_|{})?;
    reg.handle(&json!({"action":"import","session":session,"operation_id":id(),"source":src["token"],"batch_id":batch["batch_id"]}),|_|{})?;
    let before = reg.handle(
        &json!({"action":"page","session":session,"query":{"filter":"all"}}),
        |_| {},
    )?;
    let members=before["items"].as_array().unwrap().iter().map(|a|json!({"asset_id":a["asset_id"],"asset_rev":a["asset_rev"],"decision_rev":a["decision_rev"]})).collect::<Vec<_>>();
    assert_eq!(members.len(), 4);
    local_vision::set_cache(cache.clone());
    *state()? = reg;
    let _cleanup = Cleanup;
    *transport::FAKE.lock().unwrap() = Some(fake);
    CALLS.store(0, Ordering::SeqCst);
    let call = |action: &str, mut req: Value| {
        req["session"] = session.clone();
        req["action"] = json!(action);
        if !req["operation_id"].is_string() {
            req["operation_id"] = json!(id());
        }
        handle(&req, action, queued(&req)).with_context(|| action.to_string())
    };
    let preview = |kind: Option<&str>, refresh: bool| {
        call(
            "review_preview",
            json!({"seq":before["seq"],"query":{"filter":"all"},
        "profile":"cpu","pilot":kind,"groups":if kind.is_some(){vec![]}else{vec![json!({"selected":members,"mode":"send","refresh":refresh})]}}),
        )
    };
    let confirm = |p: &Value| {
        call(
            "review_confirm",
            json!({"plan_id":p["plan_id"],"digest":p["digest"]}),
        )
    };
    let advance = |p: &Value| json!({"plan_id":p["plan_id"],"request_id":p["groups"][0]["request_id"],"version":1,"operation_id":id()});
    // Even a malformed queued preview must release the preparing guard.
    let missing_gate = json!({"action":"review_preview","session":session,"operation_id":id()});
    assert!(handle(&missing_gate, "review_preview", None).is_err());
    let draft = preview(None, false)?;
    let rejected = json!({"plan_id":draft["plan_id"],"digest":draft["digest"],"operation_id":id()});
    assert!(call("review_confirm", rejected.clone()).is_err());
    assert!(call("review_confirm", rejected).is_err());
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    with_session(&json!({"session":session}), |s| {
        s.catalog.review_configure(
            &id(),
            Some("mock-only"),
            true,
            &Limits {
                batch_micros: 1_000_000,
                day_micros: 5_000_000,
                day_requests: 100,
            },
            now(),
        )
    })?;
    let mut four = vec![];
    for (i, kind) in ["pair", "four", "reverse"].iter().enumerate() {
        let p = preview(Some(kind), false)?;
        let pics = p["groups"][0]["pictures"].as_array().unwrap();
        let names = pics.iter().map(|v| v["name"].clone()).collect::<Vec<_>>();
        if i == 1 {
            four = names.clone();
        }
        if i == 2 {
            four.reverse();
            assert_eq!(names, four);
        }
        let get = HttpRequest::builder()
            .uri(pics[0]["url"].as_str().unwrap())
            .body(vec![])?;
        assert!(image(&*state()?, &get).is_some());
        let s = confirm(&p)?;
        assert_eq!(s["reserved_calls"], 1);
        let args = advance(&p);
        call("review_advance", args.clone())?;
        let after = call("review_advance", args)?;
        assert_eq!(after["pilot"]["valid"], i + 1, "{after}");
        assert!(image(&*state()?, &get).is_none());
        assert_eq!(CALLS.load(Ordering::SeqCst), i + 1);
    }
    assert!(confirm(&preview(None, false)?).is_err());
    let accepted = call("review_verify_pilot", json!({"amount_micro":840}))?;
    assert_eq!(accepted["can_send"], true);
    super::super::analysis::handle(
        &json!({"action":"analyze","session":session,
        "operation_id":id(),"profile":"cpu","query":{"filter":"all"}}),
        "analyze",
        |_| {},
    )?;
    let p = preview(None, false)?;
    confirm(&p)?;
    let answer = call("review_advance", advance(&p))?;
    assert_eq!(answer["used_calls"], 4);
    assert_eq!(answer["jobs"][0]["state"], "ranked", "{answer}");
    assert_eq!(answer["jobs"][0]["fusion"]["reason"], "shadow");
    assert_eq!(answer["jobs"][0]["fusion"]["cloud"], "A");
    let cached = preview(None, false)?;
    assert_eq!(cached["calls"], 0);
    assert_eq!(cached["groups"][0]["mode"], "cache_only");
    let read = confirm(&cached)?;
    assert_eq!(read["jobs"][0]["result"], answer["jobs"][0]["result"]);
    assert_eq!(read["jobs"][0]["labels"], answer["jobs"][0]["labels"]);
    assert_eq!(read["jobs"][0]["fusion"], answer["jobs"][0]["fusion"]);
    assert!(call("review_advance", advance(&cached)).is_err());
    // A new provider fingerprint invalidates an otherwise live cache hit.
    with_session(&json!({"session":session}), |s| {
        let key = id();
        let prior = &s.review.visible[read["jobs"][0]["request_id"].as_str().unwrap()];
        s.review.visible.insert(
            key.clone(),
            Visible {
                record: prior.record.clone(),
                labels: prior.labels.clone(),
                seq: prior.seq,
            },
        );
        let db = Store::open(&s.catalog)?;
        db.observe(deepseek::MODEL, Some("next-build"))?;
        db.observe(deepseek::MODEL, None)?;
        let stale = status(s)?;
        assert!(!s.review.visible.contains_key(&key));
        assert!(stale["jobs"][0]["result"].is_null() && stale["jobs"][0]["fusion"].is_null());
        Ok(())
    })?;
    assert_eq!(preview(None, false)?["calls"], 1);
    let refresh = preview(None, true)?;
    confirm(&refresh)?;
    call("review_cancel", json!({"plan_id":refresh["plan_id"]}))?;
    assert!(call("review_advance", advance(&refresh)).is_err());
    // Swapping an original between confirmation and delivery fails closed
    // even if the filesystem's coarse size and modified date do not change.
    let replaced = preview(None, true)?;
    confirm(&replaced)?;
    let path = with_session(&json!({"session":session}), |s| {
        let c = &s.catalog;
        let rev: Revision = serde_json::from_value(members[0].clone())?;
        c.file_path(&c.review_freeze(&rev)?.file_id)
    })?;
    assert!(dunce::canonicalize(&path)?.starts_with(dunce::canonicalize(&media)?));
    let original = std::fs::read(&path)?;
    let stamp = filetime::FileTime::from_last_modification_time(&std::fs::metadata(&path)?);
    let mut modified = original.clone();
    modified[22] ^= 1;
    std::fs::write(&path, modified)?;
    filetime::set_file_mtime(&path, stamp)?;
    assert!(call("review_advance", advance(&replaced)).is_err());
    std::fs::write(&path, original)?;
    filetime::set_file_mtime(&path, stamp)?;
    assert_eq!(CALLS.load(Ordering::SeqCst), 4);

    *transport::FAKE.lock().unwrap() = Some(revoke_after_handoff);
    let two = call(
        "review_preview",
        json!({"seq":before["seq"],"query":{"filter":"all"},"profile":"cpu",
        "groups":[{"selected":members[..2],"mode":"send","refresh":false},{"selected":members[2..],"mode":"send","refresh":false}]}),
    )?;
    confirm(&two)?;
    let stopped = call("review_advance", advance(&two))?;
    assert_eq!(stopped["used_calls"], 5);
    assert_eq!(stopped["reserved_calls"], 0);
    let first = stopped["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["request_id"] == two["groups"][0]["request_id"])
        .unwrap();
    assert_eq!(first["state"], "discarded", "{stopped}");
    assert_eq!(first["charge_state"], "settled");
    assert!(first["result"].is_null());
    let second =
        json!({"plan_id":two["plan_id"],"request_id":two["groups"][1]["request_id"],"version":1});
    assert!(call("review_advance", second).is_err());
    let late = preview(None, true)?;
    confirm(&late)?;
    webview_gone();
    assert!(call("review_advance", advance(&late)).is_err());
    assert_eq!(CALLS.load(Ordering::SeqCst), 5);
    let after = state()?.handle(
        &json!({"action":"page","session":session,"query":{"filter":"all"}}),
        |_| {},
    )?;
    assert_eq!(after["items"], before["items"]);
    let db = crate::vision::cache::review_path(&cache)?;
    // An unavailable model-version write must not make an old verdict
    // reappear when the sidecar recovers. Accounting remains independent.
    // Also simulate failing to write a report for an unchanged provider.
    for (action, expected) in [("DELETE", 7), ("INSERT", 9)] {
        *transport::FAKE.lock().unwrap() = Some(fake);
        let seed = preview(None, true)?;
        confirm(&seed)?;
        call("review_advance", advance(&seed))?;
        assert_eq!(preview(None, false)?["calls"], 0);
        let second_batch = call(
            "review_preview",
            json!({"seq":before["seq"],"query":{"filter":"all"},"profile":"cpu",
            "groups":[{"selected":members[..2],"mode":"send","refresh":true},{"selected":members[2..],"mode":"send","refresh":true}]}),
        )?;
        confirm(&second_batch)?;
        let sidecar = rusqlite::Connection::open(&db)?;
        sidecar.execute_batch(&format!(
            "CREATE TRIGGER block_change BEFORE {action} ON reports
            BEGIN SELECT RAISE(ABORT, 'simulated cache write error'); END;"
        ))?;
        if action == "DELETE" {
            *transport::FAKE.lock().unwrap() = Some(|n| {
                let mut r = fake(n);
                r.fingerprint = Some("changed".into());
                r
            });
        }
        let failed = call("review_advance", advance(&second_batch))?;
        sidecar.execute_batch("DROP TRIGGER block_change")?;
        drop(sidecar);
        assert_eq!(failed["used_calls"], expected);
        assert_eq!(failed["unknown_micro"], 0);
        assert_eq!(preview(None, false)?["calls"], 1, "old model cache reused");
        assert_eq!(failed["reserved_calls"], 0);
        assert!(failed["note"].as_str().unwrap().contains("缓存写入失败"));
        assert!(failed["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|job| job["result"].is_null()));
        assert_eq!(CALLS.load(Ordering::SeqCst), expected);
    }
    // Recovering or reverting the disposable database cannot promote a
    // previously unverified synthetics record into a paid approval.
    rusqlite::Connection::open(&db)?
        .execute("UPDATE pilots SET body=replace(body,'840','123')", [])?;
    assert_eq!(call("review_status", json!({}))?["can_send"], false);
    let data = std::fs::read(db)?;
    for marker in [
        "data:image/",
        "private-",
        "Bearer ",
        "prompt_tokens",
        "mock-only",
    ] {
        assert!(
            !data.windows(marker.len()).any(|s| s == marker.as_bytes()),
            "{marker}"
        );
    }
    Ok(())
}
