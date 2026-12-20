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
