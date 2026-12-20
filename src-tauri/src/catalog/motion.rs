//! Playback capabilities are scoped to a single open catalog and asset revision.
//! A URI contains only a random token, never a path or a media identifier.
use super::*;
use crate::{scanner, stream};
use std::{
    fs::File,
    io::{Read, Seek},
    ops::Range,
};
use tauri::http::{Method, Request, Response};
use tidy_core::{motion::embedded_video, quicktime::valid_movie_in, staging::hash_reader};

const CAPACITY: usize = 8;

#[derive(PartialEq)]
struct Source {
    asset_id: String,
    asset_rev: i64,
    file_id: String,
    path: PathBuf,
    revision: String,
    digest: String,
    embedded: bool,
}

pub(super) struct Playback {
    pub(super) token: String,
    source: Source,
    file: Mutex<File>,
    bytes: Range<u64>,
    mime: &'static str,
}

fn resolve(cat: &Catalog, asset_id: &str, asset_rev: i64) -> Result<Source> {
    let asset = cat.asset(asset_id)?;
    ensure!(
        asset.asset_rev == asset_rev && asset.state == "complete",
        "资产版本已变化或尚未核对"
    );
    let members: Vec<_> = asset
        .members
        .iter()
        .filter(|m| !matches!(m.role.as_str(), "sidecar" | "raw"))
        .collect();
    let raws = asset.members.iter().filter(|m| m.role == "raw").count();
    ensure!(raws <= 1, "RAW 成员有歧义");
    let part = match members.as_slice() {
        [v] if v.role == "embedded" || (v.role == "video" && raws == 0) => v,
        [a, b] if a.role == "still" && b.role == "motion" => b,
        [a, b] if b.role == "still" && a.role == "motion" => a,
        _ => bail!("此资产没有可播放的视频"),
    };
    let path = cat.file_path(&part.file_id)?;
    Ok(Source {
        asset_id: asset.asset_id,
        asset_rev,
        file_id: part.file_id.clone(),
        revision: scanner::revision(&path, None)?,
        path,
        digest: cat.file_digest(&part.file_id)?,
        embedded: part.role == "embedded",
    })
}

/// Resolve through the playback member rules, never through a playback
/// token. Consumers retain the exact verified handle throughout extraction.
pub(super) fn review_file(cat: &Catalog, asset_id: &str, rev: i64) -> Result<(String, bool)> {
    let source = resolve(cat, asset_id, rev)?;
    let ext = source
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        source.embedded || matches!(ext.as_str(), "mov" | "mp4"),
        "不支持该实况视频格式"
    );
    Ok((source.file_id, source.embedded))
}
pub(super) fn review_bytes(
    file: &mut File,
    embedded: bool,
    live: &impl Fn() -> bool,
) -> Result<Vec<u8>> {
    const MAX: u64 = 128 * 1024 * 1024;
    file.rewind()?;
    let size = file.metadata()?.len();
    let range = if embedded {
        embedded_video(file)?.context("内嵌视频区间无法核验")?
    } else {
        ensure!(
            size <= MAX && valid_movie_in(file, true),
            "配对视频超限或结构异常"
        );
        0..size
    };
    ensure!(
        range.start < range.end && range.end <= size && range.end - range.start <= MAX,
        "视频区间无效或超限"
    );
    file.seek(std::io::SeekFrom::Start(range.start))?;
    let mut bytes = vec![0; (range.end - range.start) as usize];
    for chunk in bytes.chunks_mut(256 * 1024) {
        ensure!(live(), "预演已停止");
        file.read_exact(chunk)?;
    }
    Ok(bytes)
}

fn is_video(file: &mut File, path: &Path) -> Result<bool> {
    file.rewind()?;
    let mut header = [0; 16];
    file.read_exact(&mut header)?;
    Ok(
        match path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "mp4" | "m4v" | "mov" | "3gp" | "3g2" => valid_movie_in(file, true),
            "webm" | "mkv" => header.starts_with(b"\x1a\x45\xdf\xa3"),
            "avi" => header.starts_with(b"RIFF") && &header[8..12] == b"AVI ",
            "wmv" => header == *b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c",
            "flv" => header.starts_with(b"FLV\x01"),
            "mpeg" | "mpg" | "mpe" => {
                header.starts_with(b"\0\0\x01\xba") || header.starts_with(b"\0\0\x01\xb3")
            }
            "mts" | "m2ts" => {
                file.rewind()?;
                let mut packets = [0; 389];
                file.read_exact(&mut packets)?;
                [0, 188, 376].iter().all(|&n| packets[n] == 0x47)
                    || [4, 196, 388].iter().all(|&n| packets[n] == 0x47)
            }
            _ => false,
        },
    )
}

impl Playback {
    fn open(source: Source) -> Result<Self> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ only, until this grant expires.
        }
        let mut file = options.open(&source.path)?;
        let meta = file.metadata()?;
        ensure!(meta.is_file() && meta.len() > 0, "原件不可用");
        ensure!(
            hex::encode(hash_reader(&mut file)?) == source.digest,
            "原件摘要已变化"
        );
        let (bytes, mime) = if source.embedded {
            (
                embedded_video(&mut file)?.context("未找到内嵌动态视频")?,
                "video/mp4",
            )
        } else {
            ensure!(is_video(&mut file, &source.path)?, "视频格式无法确认");
            (0..meta.len(), stream::mime(&source.path))
        };
        Ok(Self {
            token: id(),
            source,
            file: Mutex::new(file),
            bytes,
            mime,
        })
    }

    fn current(&self, session: &Session) -> bool {
        resolve(
            &session.catalog,
            &self.source.asset_id,
            self.source.asset_rev,
        )
        .is_ok_and(|now| now == self.source)
    }
}

fn lock(registry: &Mutex<Registry>) -> Result<std::sync::MutexGuard<'_, Registry>> {
    registry
        .lock()
        .map_err(|_| anyhow::anyhow!("图库会话异常，请重新启动"))
}

pub(super) fn authorize(registry: &Mutex<Registry>, req: &Value) -> Result<String> {
    let _permit = ImagePermit::acquire();
    let source = {
        let state = lock(registry)?;
        let session = state.session(req)?;
        resolve(
            &session.catalog,
            field(req, "asset_id")?,
            value(req, "asset_rev")?,
        )?
    };
    // Never hold the session lock during hashing or container parsing.
    let playback = Arc::new(Playback::open(source)?);
    let mut state = lock(registry)?;
    ensure!(playback.current(state.session(req)?), "资产版本已变化");
    let grants = &mut state.current.as_mut().context("图库会话已结束")?.playback;
    if grants.len() == CAPACITY {
        grants.pop_front();
    }
    let token = playback.token.clone();
    grants.push_back(playback);
    Ok(token)
}

fn grant(registry: &Mutex<Registry>, token: &str) -> Option<Arc<Playback>> {
    let state = registry.lock().ok()?;
    let session = state.current.as_ref()?;
    let playback = session.playback.iter().find(|p| p.token == token)?;
    playback.current(session).then(|| Arc::clone(playback))
}

fn handle(registry: &Mutex<Registry>, req: &Request<Vec<u8>>) -> Result<Response<Vec<u8>>, u16> {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return Err(405);
    }
    let token = req.uri().path().strip_prefix('/').ok_or(400u16)?;
    let video = grant(registry, token).ok_or(403u16)?;
    let response = {
        let mut file = video.file.lock().map_err(|_| 500u16)?;
        let bytes = &video.bytes;
        stream::read_slice(
            req,
            &mut file,
            bytes.start,
            bytes.end - bytes.start,
            video.mime,
        )
        .map_err(|_| 500u16)?
    };
    if !grant(registry, token).is_some_and(|now| Arc::ptr_eq(&now, &video)) {
        return Err(403);
    }
    Ok(response)
}

pub(crate) fn serve(req: Request<Vec<u8>>, responder: tauri::UriSchemeResponder) {
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(handle(&STATE, &req).unwrap_or_else(stream::empty));
    });
}

#[cfg(all(test, windows))]
pub(super) fn check_test_range(registry: &Mutex<Registry>, req: &Value) -> Result<()> {
    let key = authorize(registry, req)?;
    let http = Request::builder()
        .uri(format!("mtidy-catalog://localhost/{key}"))
        .header("Range", "bytes=0-15")
        .body(vec![])?;
    let part =
        handle(registry, &http).map_err(|_| anyhow::anyhow!("video playback unavailable"))?;
    assert_eq!(part.status(), 206);
    assert_eq!(&part.body()[4..8], b"ftyp");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;
    use tidy_catalog::decisions::Query;

    fn request(token: &str, range: &str) -> Request<Vec<u8>> {
        Request::builder()
            .uri(format!("mtidy-catalog://localhost/{token}"))
            .header("Range", range)
            .body(vec![])
            .unwrap()
    }

    #[test]
    fn catalog_motion_is_bounded_versioned_and_revocable() -> Result<()> {
        let (index, originals, src) = (tempdir()?, tempdir()?, tempdir()?);
        tidy_fixtures::populate("G01", src.path());
        let mut clip = fs::read(src.path().join("clip.mp4"))?;
        clip[8..12].copy_from_slice(b"mp42");
        let xml = format!("http://ns.adobe.com/xap/1.0/\0<x GCamera:MicroVideo='1' GCamera:MicroVideoOffset='{}'/>", clip.len());
        let mut photo = b"\xff\xd8\xff\xe1".to_vec();
        photo.extend_from_slice(&((xml.len() + 2) as u16).to_be_bytes());
        photo.extend_from_slice(xml.as_bytes());
        photo.extend_from_slice(b"\xff\xda\0\x02abc\xff\xd9");
        photo.extend_from_slice(&clip);
        fs::write(src.path().join("motion.jpg"), &photo)?;
        fs::write(src.path().join("motion.dng"), b"II*\0embedded RAW")?;
        fs::write(src.path().join("live.dng"), b"II*\0paired RAW")?;
        fs::write(src.path().join("live.xmp"), b"<x/>")?;

        let mut state = Registry::default();
        let root = state.grant(index.path())?;
        let media = state.grant(originals.path())?;
        let session = state.start(
            "open",
            &json!({"create":true, "root":root["token"],"media":media["token"]}),
        )?["session"]
            .clone();
        let cat = &mut state.current.as_mut().unwrap().catalog;
        // The Windows runner can expose TEMP through an 8.3 alias. Match the
        // native folder grant by passing a canonical root to both intake steps.
        let source = dunce::canonicalize(src.path())?;
        let batch = cat
            .inventory_source("scan", &source, &Default::default())?
            .batch_id;
        cat.start_import("copy", &batch, &source)?;
        cat.assemble(&batch)?;
        let mut requests = HashMap::new();
        let mut path = None;
        for mut asset in cat.matching(&Query::default())? {
            if asset.state != "complete" {
                let rev = Revision {
                    asset_id: asset.asset_id,
                    asset_rev: asset.asset_rev,
                    decision_rev: asset.decision_rev,
                };
                asset = cat.revise_assets(&id(), &[rev])?;
            }
            if asset
                .members
                .iter()
                .any(|m| matches!(m.role.as_str(), "motion" | "embedded"))
            {
                assert!(asset.members.iter().any(|m| m.role == "raw"));
            }
            for member in asset.members {
                if member.role == "embedded" {
                    path = Some(cat.file_path(&member.file_id)?);
                }
                requests.insert(member.role, json!({"action":"motion","session":session,"asset_id":asset.asset_id,"asset_rev":asset.asset_rev}));
            }
        }

        let registry = Mutex::new(state);
        assert!(authorize(&registry, &requests["photo"]).is_err());
        let req = &requests["embedded"];
        let mut stale = req.clone();
        stale["asset_rev"] = json!(0);
        assert!(authorize(&registry, &stale).is_err());
        let token = authorize(&registry, req)?;
        assert_eq!(token.len(), 36);
        let res = handle(&registry, &request(&token, "bytes=0-15")).unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(res.body(), &clip[..16]);
        assert_eq!(res.headers()["Content-Type"], "video/mp4");
        assert_eq!(
            res.headers()["Content-Range"],
            format!("bytes 0-15/{}", clip.len())
        );
        assert_eq!(
            handle(&registry, &request(&token, "bytes=-7"))
                .unwrap()
                .body(),
            &clip[clip.len() - 7..]
        );
        let bad = request(&token, &format!("bytes={}-", clip.len()));
        assert_eq!(handle(&registry, &bad).unwrap().status(), 416);
        assert_eq!(
            handle(&registry, &request("wrong", "bytes=0-")).unwrap_err(),
            403
        );

        let release = json!({"action":"motion_release","session":session,"token":token});
        lock(&registry)?.handle(&release, |_| {})?;
        assert_eq!(
            handle(&registry, &request(&token, "bytes=0-")).unwrap_err(),
            403
        );
        let path = path.unwrap();
        *photo.last_mut().unwrap() ^= 1;
        fs::write(path, &photo)?;
        assert!(authorize(&registry, req)
            .unwrap_err()
            .to_string()
            .contains("摘要"));

        let live = authorize(&registry, &requests["motion"])?;
        let original = fs::read(src.path().join("live.mov"))?;
        assert_eq!(
            handle(&registry, &request(&live, "bytes=0-"))
                .unwrap()
                .body(),
            &original
        );
        let mut recent = String::new();
        for _ in 0..CAPACITY {
            recent = authorize(&registry, &requests["video"])?;
        }
        assert_eq!(
            handle(&registry, &request(&live, "bytes=0-")).unwrap_err(),
            403
        );
        assert!(handle(&registry, &request(&recent, "bytes=0-")).is_ok());
        lock(&registry)?.handle(&json!({"action":"close","session":session}), |_| {})?;
        assert_eq!(
            handle(&registry, &request(&recent, "bytes=0-")).unwrap_err(),
            403
        );
        assert!(authorize(&registry, req).is_err());
        Ok(())
    }
}
