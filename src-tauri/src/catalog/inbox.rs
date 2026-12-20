//! A session-bound native directory grant. No directory is watched, retained
//! across sessions, or scanned until the user explicitly asks to read it.
use super::*;

pub(super) fn handle(
    registry: &mut Registry,
    req: &Value,
    action: &str,
    emit: impl Fn(u64),
) -> Result<Value> {
    registry.session(req)?;
    let source = registry.dir(req, "source")?;
    ensure!(
        !device_source(&source)?,
        "请选择独立的本地收件箱，不能使用设备临时目录"
    );
    let session = registry.current.as_mut().context("图库未打开")?;
    let cat = &mut session.catalog;
    match action {
        "inbox_list" => Ok(to_value(cat.inbox(&source)?)?),
        "receive_batch" => {
            let op = field(req, "operation_id")?;
            let key = value(req, "submission")?;
            let control = Progress::begin(&session.token, op)?;
            let mut last = None::<Instant>;
            let receipt = cat.receive_inbox_with(op, &source, &key, |n| {
                if last.is_none_or(|t| t.elapsed() >= Duration::from_millis(120)) {
                    last = Some(Instant::now());
                    emit(n);
                }
                control.live()
            })?;
            Ok(to_value(receipt)?)
        }
        _ => bail!("未知收件箱操作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn inbox_requests_require_the_current_session_grant_and_manifest() -> Result<()> {
        let (index, media, inbox) = (tempdir()?, tempdir()?, tempdir()?);
        let batch = inbox.path().join("camera/photo01");
        fs::create_dir_all(batch.join("files"))?;
        fs::write(batch.join("files/a.jpg"), b"sample")?;
        let manifest = json!({
            "schema_version":1, "device_id":"camera", "batch_id":"photo01",
            "files":[{"path":"a.jpg", "bytes":6, "sha256":hex::encode(Sha256::digest(b"sample"))}]
        });
        fs::write(batch.join("complete.json"), serde_json::to_vec(&manifest)?)?;
        let mut registry = Registry::default();
        let root = registry.grant(index.path())?;
        let originals = registry.grant(media.path())?;
        let session = registry.handle(
            &json!({"action":"open","create":true,
            "root":root["token"], "media":originals["token"]}),
            |_| {},
        )?["session"]
            .clone();
        let folder = registry.grant(inbox.path())?;
        let mut list = json!({"action":"inbox_list", "session":"stale", "source":folder["token"]});
        assert!(registry.handle(&list, |_| {}).is_err());
        list["session"] = session.clone();
        list["source"] = json!(inbox.path());
        assert!(registry.handle(&list, |_| {}).is_err());
        list["source"] = folder["token"].clone();
        let listing = registry.handle(&list, |_| {})?;
        let mut req = json!({"action":"receive_batch","operation_id":"inbox",
            "source":folder["token"], "session":session, "submission":listing["rows"][0]["submission"]});
        let original = req.clone();
        req["submission"]["manifest_digest"] = json!("wrong");
        assert!(registry.handle(&req, |_| {}).is_err());
        let receipt = registry.handle(&original, |_| {})?;
        assert_eq!(receipt["files"], 1);
        assert_eq!(registry.handle(&original, |_| {})?, receipt);
        assert_eq!(fs::read(batch.join("files/a.jpg"))?, b"sample");
        Ok(())
    }
}
