use super::*;
use crate::{scanner, MediaAccess};
use std::fs;
use tempfile::tempdir;
impl Registry {
    fn call(&mut self, request: Value) -> Result<Value> {
        self.handle(&request, |_| {})
    }
}

#[test]
fn background_verification_blocks_session_close_until_receipt() -> Result<()> {
    let root = tempdir()?;
    let media = tempdir()?;
    let mut reg = Registry::default();
    let index = reg.grant(root.path())?;
    let originals = reg.grant(media.path())?;
    let opened = reg.call(
        json!({"action":"open","create":true,"root":index["token"],"media":originals["token"]}),
    )?;
    let close = json!({"action":"close","session":opened["session"]});
    reg.current
        .as_mut()
        .unwrap()
        .protecting
        .insert("scheduled".into());
    assert!(reg.call(close.clone()).is_err());
    reg.current.as_mut().unwrap().protecting.clear();
    reg.call(close)?;
    assert!(reg.current.is_none());
    Ok(())
}

#[test]
fn local_handoff_and_workspace_decisions_require_matching_grants() -> Result<()> {
    let index_root = tempdir()?;
    let media = tempdir()?;
    let source = tempdir()?;
    let export = tempdir()?;
    let mut r = Registry::default();
    let index = r.grant(index_root.path())?;
    let originals = r.grant(media.path())?;
    let mut open =
        json!({"action":"open","create":true,"root":index_root.path(),"media":originals["token"]});
    assert!(r.call(open.clone()).is_err());
    open["root"] = index["token"].clone();
    let session = r.call(open)?["session"].clone();
    assert!(r.call(json!({"action":"stats","session":"stale"})).is_err());

    portable::with_device_fixture(|path, ready| {
        let source = r.grant(path)?["token"].clone();
        let request = json!({"action":"inventory","source":source,"session":session,"operation_id":"device","include_hidden":false,"include_unknown":false});
        if !ready {
            assert!(r.call(request).is_err());
            return Ok(());
        }
        let batch = r.call(request)?["batch_id"].clone();
        let result=r.call(json!({"action":"import","operation_id":"copy","session":session,"source":source,"batch_id":batch}))?;
        assert_eq!(result["copied"], 1);
        assert_eq!(
            r.call(
                json!({"action":"items","batch_id":batch,"session":session,"offset":0,"limit":10})
            )?[0]["source_verify"],
            "device_unverified"
        );
        Ok(())
    })?;
    assert_eq!(
        r.call(json!({"action":"stats","session":session}))?["device_unverified"],
        1
    );
    let root = dunce::canonicalize(source.path())?;
    let file = root.join("test.jpg");
    image::RgbImage::new(8, 8).save(&file)?;
    let files = scanner::scan_with_warnings(&root, || false, |_| {})?.files;
    let access = MediaAccess::from_scan(root.clone(), &files);
    {
        let mut registry = MEDIA.write().unwrap();
        registry.pending = Some((77, access));
        registry.commit(77).map_err(anyhow::Error::msg)?;
    }
    let mut request = json!({"action":"inventory","session":session,"operation_id":"work","source":"workspace","generation":77,
        "include_hidden":false,"include_unknown":false,"edits":[]});
    assert!(r.call(request.clone()).is_err());
    request["edits"] = json!([{"path":file,"group":file,"revision":files[0].revision,"status":"marked","pending":false}]);
    let batch = r.call(request.clone())?["batch_id"].clone();
    assert_eq!(r.call(request.clone())?["batch_id"], batch);
    request["edits"][0]["status"] = json!("removed");
    assert!(r.call(request).is_err());
    let migration = json!({"action":"migration","batch_id":batch,"session":session});
    assert!(r.call(migration.clone()).is_err());
    r.call(json!({"action":"import","session":session,"generation":77,"operation_id":"accept","source":"workspace","batch_id":batch}))?;
    let proposals = r.call(migration.clone())?;
    assert_eq!(proposals[0]["action"], "select");
    let query = json!({"filter":"select","limit":12});
    let page = json!({"action":"page","session":session,"query":query});
    assert_eq!(r.call(page.clone())?["total"], 0);
    r.call(json!({"action":"migration","session":session,"operation_id":"apply","approved":proposals,"batch_id":batch}))?;
    let selected = r.call(page)?;
    assert_eq!(selected["total"], 1);
    let asset = &selected["items"][0];
    let preview =
        json!({"session":session,"asset_id":asset["asset_id"],"asset_rev":asset["asset_rev"]});
    let path = preview_path(&r, &preview)?;
    assert!(image::open(path).is_ok());
    let target = r.grant(export.path())?;
    let plan=r.call(json!({"action":"plan_export","operation_id":"freeze","session":session,"query":query,"scope":"selected","representation":"originals","target":target["token"]}))?;
    assert_eq!(plan["files"], 1);
    crate::cancel_scan(Some(true));
    assert!(r.call(migration).is_err());
    r.call(json!({"action":"close","session":session}))?;
    assert!(preview_path(&r, &preview).is_err());
    let index = r.grant(index_root.path())?;
    let originals = r.grant(media.path())?;
    let other = r.call(
        json!({"action":"open","create":false,"root":index["token"],"media":originals["token"]}),
    )?;
    assert_ne!(session, other["session"]);
    assert!(r.call(json!({"action":"commit_export","operation_id":"send","session":other["session"],"plan_id":plan["plan_id"],"digest":plan["digest"]})).is_err());
    assert_eq!(fs::read_dir(export.path())?.count(), 0);
    let progress = Progress::begin("a", "second")?;
    assert!(catalog_cancel("a".into(), "first".into(), None).is_err());
    assert!(progress.live());
    catalog_cancel("a".into(), "second".into(), Some("only".into())).map_err(anyhow::Error::msg)?;
    assert!(matches!(progress.0.get(),Some(Revocation::Item(id)) if id=="only"));
    assert!(!progress.live());
    Ok(())
}

#[test]
fn queued_publication_can_be_cancelled_without_displacing_other_work() -> Result<()> {
    let session = id();
    let running = Progress::begin(&session, "inventory")?;
    let request = json!({"action":"publish_advance","session":session,"operation_id":"publish"});
    let queued = Progress::pending_publish(&request)?.unwrap();
    assert!(Progress::pending_publish(&request).is_err());
    catalog_cancel(session.clone(), "publish".into(), None).map_err(anyhow::Error::msg)?;
    assert!(matches!(queued.0.get(), Some(Revocation::Plan)));
    assert!(running.live());
    drop(queued);
    assert!(catalog_cancel(session, "publish".into(), None).is_err());
    Ok(())
}

#[test]
fn stale_directory_tokens_require_a_new_picker_selection() -> Result<()> {
    let parent = tempdir()?;
    let dir = parent.path().join("source");
    fs::create_dir(&dir)?;
    let mut reg = Registry::default();
    let g = reg.grant(&dir)?;
    fs::rename(&dir, parent.path().join("original"))?;
    fs::create_dir(&dir)?;
    assert!(reg.dir(&g, "token").is_err());
    Ok(())
}

#[test]
fn offline_trial_requires_all_previews_and_freezes_a_real_cpu_report() -> Result<()> {
    let _serial = REGISTRY_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempdir()?;
    let media = tempdir()?;
    let source = tempdir()?;
    for i in 0..5u8 {
        let frame =
            image::RgbImage::from_fn(144, 96, |x, y| image::Rgb([x as u8, y as u8, i * 40]));
        frame.save(source.path().join(format!("still-{i}.jpg")))?;
    }
    let mut reg = Registry::default();
    let index = reg.grant(root.path())?;
    let originals = reg.grant(media.path())?;
    let src = reg.grant(source.path())?;
    let mut request = json!({"action":"open","create":true,"root":index["token"],"media":originals["token"],"upgrade_token":"expired"});
    assert!(reg.call(request.clone()).is_err());
    request.as_object_mut().unwrap().remove("upgrade_token");
    let session = reg.call(request)?["session"].clone();
    let batch = reg.call(
        json!({"action":"inventory","session":session,"operation_id":id(),
        "source":src["token"],"include_hidden":false,"include_unknown":false}),
    )?;
    reg.call(
        json!({"action":"import","session":session,"source":src["token"],
        "operation_id":id(),"batch_id":batch["batch_id"]}),
    )?;
    let page = json!({"action":"page","session":session,"query":{"filter":"all","limit":48}});
    let before = reg.call(page.clone())?;
    let members = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            json!({
                "asset_id":a["asset_id"],"asset_rev":a["asset_rev"],"decision_rev":a["decision_rev"]
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(members.len(), 5);
    *state()? = reg;
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Ok(mut registry) = state() {
                *registry = Registry::default();
            }
        }
    }
    let _cleanup = Cleanup;
    let run = |action: &str, mut req: Value| {
        req["action"] = json!(action);
        req["session"] = session.clone();
        req["operation_id"] = json!(id());
        if action.starts_with("preference_") {
            return local_vision::handle(&req, action, Progress::pending_publish(&req)?, |_| {});
        }
        analysis::handle(&req, action, |_| {})
    };
    let trial = run(
        "trial_open",
        json!({"plan":{"seq":before["seq"],"split":"dev","groups":[members]}}),
    )?;
    let group = &trial["groups"][0];
    let chosen = &members[1]["asset_id"];
    let choice = json!({"choice":{"trial_id":trial["trial_id"],"group_id":group["group_id"],
        "action":"choose","first":chosen,"acceptable":[],"required":[chosen],"seq":trial["seq"],"elapsed_ms":410}});
    let suggestions = json!({"query":page["query"],"profile":"cpu"});
    assert!(run("suggestions", suggestions.clone()).is_err());
    for member in &members {
        assert!(run("trial_choice", choice.clone()).is_err());
        let image = run(
            "analysis_crop",
            json!({"trial_id":trial["trial_id"], "group_id":group["group_id"],
            "x":0.5,"y":0.5,"zoom":1,"asset_id":member["asset_id"],"asset_rev":member["asset_rev"]}),
        )?;
        assert!(image
            .as_str()
            .is_some_and(|s| s.starts_with("data:image/jpeg")));
    }
    // Change bytes in place without changing the identity, length, or mtime.
    // Some removable volumes do not have a separate change timestamp.
    let crop = json!({"action":"analysis_crop","session":session,"trial_id":trial["trial_id"],
        "group_id":group["group_id"],"x":0.5,"y":0.5,"zoom":1,
        "asset_id":members[0]["asset_id"],"asset_rev":members[0]["asset_rev"]});
    let path = preview_path(&*state()?, &crop)?;
    let mtime = filetime::FileTime::from_last_modification_time(&fs::metadata(&path)?);
    let original = fs::read(&path)?;
    let mut altered = original.clone();
    let index = altered.len() - 12;
    altered[index] ^= 1;
    let overwrite = |bytes: &[u8]| -> Result<()> {
        fs::write(&path, bytes)?;
        filetime::set_file_mtime(&path, mtime)?;
        let meta = fs::metadata(&path)?;
        assert_eq!(meta.len(), original.len() as u64);
        assert_eq!(
            filetime::FileTime::from_last_modification_time(&meta),
            mtime
        );
        Ok(())
    };
    overwrite(&altered)?;
    assert!(run("analysis_crop", crop.clone())
        .unwrap_err()
        .to_string()
        .contains("摘要"));
    assert!(run("trial_choice", choice.clone())
        .unwrap_err()
        .to_string()
        .contains("摘要"));
    overwrite(&original)?;
    // Volumes with a separate change timestamp require another preview.
    run("analysis_crop", crop)?;
    let sealed = run("trial_choice", choice)?;
    assert_eq!(sealed["state"], "sealed");
    let req = json!({"trial_id":trial["trial_id"]});
    let report = run("trial_report", req.clone())?;
    assert_eq!(report["compressed_hit_at_four"]["total"], 1);
    assert_eq!(report["unscored"], 0);
    assert_eq!(report, run("trial_report", req)?);
    let result = run("suggestions", suggestions)?;
    assert_eq!(result["analyzed"], 5);
    assert!(!result["groups"][0]["snapshot_id"]
        .as_str()
        .unwrap()
        .is_empty());
    let after = state()?.call(page.clone())?;
    assert_eq!(before["items"], after["items"]);
    assert_eq!(after["seq"], result["seq"]);

    let status = run("preference_status", json!({}))?;
    assert_eq!(status["source"], "fixed");
    assert_eq!(status["dev_groups"], 1);
    assert_eq!(status["training"]["need_pairs"], 100);
    let fit = json!({"seq":status["seq"],"branch":"technical"});
    overwrite(&altered)?;
    assert!(run("preference_fit", fit.clone())
        .unwrap_err()
        .to_string()
        .contains("摘要"));
    overwrite(&original)?;
    assert!(run("preference_fit", fit.clone())
        .unwrap_err()
        .to_string()
        .contains("训练样本"));
    assert!(run(
        "preference_fit",
        json!({"seq":status["seq"],"branch":"semantic","revision":null})
    )
    .unwrap_err()
    .to_string()
    .contains("离线语义包"));
    assert!(run(
        "preference_test",
        json!({"seq":status["seq"],"real_events":false})
    )
    .unwrap_err()
    .to_string()
    .contains("确认"));
    let mut cancel = fit;
    let op = id();
    cancel["action"] = json!("preference_fit");
    cancel["operation_id"] = json!(op);
    cancel["session"] = session.clone();
    let progress = Progress::pending_publish(&cancel)?.context("未登记")?;
    catalog_cancel(session.as_str().unwrap().into(), op, None).map_err(anyhow::Error::msg)?;
    assert!(!progress.live());
    assert!(
        local_vision::handle(&cancel, "preference_fit", Some(progress), |_| panic!(
            "cancelled"
        ))
        .is_err()
    );
    assert_eq!(run("preference_status", json!({}))?, status);

    let mut change = members[0].clone();
    change["action"] = json!("select");
    let decision = state()?.call(
        json!({"action":"decide","session":session,"operation_id":id(),"changes":[change]}),
    )?;
    assert_eq!(decision["results"][0]["applied"], true);
    let chosen = state()?.call(page.clone())?;
    let forgotten = run("preference_forget", json!({"seq":chosen["seq"]}))?;
    assert_eq!(forgotten["dev_groups"], 0);
    assert_eq!(run("trial_list", json!({}))?[0]["state"], "withdrawn");
    assert_eq!(state()?.call(page)?["items"], chosen["items"]);
    assert_eq!(fs::read(path)?, original);
    Ok(())
}
