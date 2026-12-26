//! Native Immich transport. Only an exact, tested API contract can leave read-only mode.
use super::{field, value, vault, Progress, Registry};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{
    blocking::{
        multipart::{Form, Part as Field},
        Client, RequestBuilder,
    },
    header::{HeaderMap, HeaderValue},
};
use serde_json::{json, to_value, Value};
use std::{collections::HashSet, io::Read, time::Duration};
use tidy_catalog::{decisions::Revision, id, publish::*};

const REQUIRED: &[&str] = &[
    "user.read",
    "asset.read",
    "asset.upload",
    "partner.read",
    "album.read",
    "albumAsset.create",
    "sharedLink.read",
];
const CONTRACT: &str = "immich-4.0.0-openapi-66642ce25d2f-motion1";
// v4.0.0 alone was exercised on two independent databases and media volumes.
const VERIFIED_RESTORE: bool = true;

fn normalize(input: &str) -> Result<String> {
    ensure!(
        input.len() <= 1024
            && !input.chars().any(|c| c.is_whitespace() || c.is_control())
            && !input.contains(['@', '?', '#', '\\', '%']),
        "请选择完整的 HTTPS 基址，不含凭据或查询参数"
    );
    let url = url::Url::parse(input).context("无效的 Immich 地址")?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && !input.split('/').any(|s| matches!(s, "." | "..")),
        "仅支持 HTTPS 基址"
    );
    let mut base = url.as_str().trim_end_matches('/').to_owned();
    if !base.ends_with("/api") {
        base.push_str("/api")
    }
    ensure!(!base.contains('%'), "请核对 API 挂载路径");
    Ok(base)
}

fn required<'a>(v: &'a Value, k: &str) -> Reply<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Failure::Unsupported)
}
fn array(v: &Value) -> Reply<&Vec<Value>> {
    v.as_array().ok_or(Failure::Unsupported)
}
fn valid_id(key: &str) -> Reply<&str> {
    if key.len() == 36
        && key.bytes().enumerate().all(|(i, ch)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
    {
        Ok(key)
    } else {
        Err(Failure::Unsupported)
    }
}

fn parse_album(v: &Value, account: &str) -> Reply<Album> {
    let members = array(&v["albumUsers"])?;
    let mut owners = members.iter().filter(|u| u["role"] == "owner");
    let owner = owners
        .next()
        .and_then(|m| m["user"]["id"].as_str())
        .unwrap_or("");
    let private = members.len() == 1
        && owners.next().is_none()
        && owner == account
        && v["hasSharedLink"] == false
        && v["shared"] == false;
    Ok(Album {
        id: valid_id(required(v, "id")?)?.to_owned(),
        name: required(v, "albumName")?.to_owned(),
        owner_id: owner.to_owned(),
        private,
    })
}

// Missing capabilities can still be displayed as a read-only binding. A
// transient failure must reach the runner so it suspends instead of revoking.
fn optional_probe(reply: Reply<Value>) -> Reply<Value> {
    match reply {
        Err(Failure::Denied | Failure::Unsupported) => Ok(Value::Null),
        other => other,
    }
}

fn inspect_albums(
    rows: &Value,
    account: &str,
    target: Option<&str>,
    mut detail: impl FnMut(&str) -> Reply<Value>,
) -> Reply<Vec<Album>> {
    let mut albums = Vec::new();
    let mut seen = HashSet::new();
    for item in array(rows)? {
        let key = valid_id(required(item, "id")?)?;
        if !seen.insert(key.to_ascii_lowercase()) {
            return Err(Failure::Unsupported);
        }
        if target.is_some_and(|id| id != key) {
            continue;
        }
        let mut album = parse_album(item, account)?;
        if album.private {
            album.private = parse_album(&detail(key)?, account)? == album;
        }
        albums.push(album);
    }
    Ok(albums)
}

fn send(request: RequestBuilder) -> Reply<Value> {
    let response = request.send().map_err(|e| {
        if e.is_connect() {
            Failure::Unsent
        } else {
            Failure::Unknown
        }
    })?;
    match response.status().as_u16() {
        200..=299 => {}
        429 => {
            return Err(Failure::RetryAfter(
                response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(60)
                    .clamp(1, 86400),
            ))
        }
        408 => return Err(Failure::Unknown),
        400..=499 => return Err(Failure::Denied),
        _ => return Err(Failure::Unknown),
    }
    let mut body = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut body)
        .map_err(|_| Failure::Unknown)?;
    if body.len() > 16 * 1024 * 1024 {
        return Err(Failure::Unknown);
    }
    serde_json::from_slice(&body).map_err(|_| Failure::Unknown)
}

struct Immich {
    endpoint: Endpoint,
    http: Client,
    base: String,
    isolated: bool,
    writable: bool,
    account: String,
    // Only a frozen plan can narrow the probe. Binding lists every album.
    target_album: Option<String>,
}

impl Immich {
    fn new(endpoint: Endpoint, secret: &str) -> Result<Self> {
        ensure!(
            normalize(&endpoint.api_base)? == endpoint.api_base,
            "基址已变化，请重新绑定"
        );
        let mut header = HeaderValue::from_str(secret.trim())
            .map_err(|_| anyhow::anyhow!("无法识别 API Key"))?;
        ensure!(!secret.trim().is_empty(), "缺少 API Key");
        header.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", header);
        let http = Client::builder()
            .no_proxy()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|_| anyhow::anyhow!("无法建立 Immich 客户端"))?;
        Ok(Self {
            base: endpoint.api_base.clone(),
            endpoint,
            http,
            isolated: false,
            writable: false,
            account: String::new(),
            target_album: None,
        })
    }
    fn get(&self, route: &str) -> Reply<Value> {
        send(self.http.get(format!("{}{route}", self.base)))
    }
    fn members(&self, id: &str) -> Reply<(bool, Vec<String>)> {
        let rows = self.get(&format!("/albums?assetId={}", valid_id(id)?))?;
        let mut private = true;
        let mut ids = Vec::new();
        for row in array(&rows)? {
            let album = parse_album(row, &self.account)?;
            private &= album.private;
            ids.push(album.id);
        }
        let links = self.get("/shared-links")?;
        private &= links_private(&links, &self.account, id, &ids)?;
        Ok((private, ids))
    }
    fn require_contract(&self) -> Reply<()> {
        if !self.writable {
            return Err(Failure::Unsupported);
        }
        Ok(())
    }
}

fn links_private(links: &Value, account: &str, id: &str, ids: &[String]) -> Reply<bool> {
    let mut private = true;
    for link in array(links)? {
        if !valid_id(required(link, "userId")?)?.eq_ignore_ascii_case(account) {
            return Err(Failure::Unsupported);
        }
        match required(link, "type")? {
            "INDIVIDUAL" => {
                let members = array(&link["assets"])?;
                if members.is_empty() {
                    return Err(Failure::Unsupported);
                }
                for member in members {
                    if valid_id(required(member, "id")?)?.eq_ignore_ascii_case(id) {
                        private = false;
                    }
                }
            }
            "ALBUM" => {
                let linked = valid_id(required(&link["album"], "id")?)?;
                if ids.iter().any(|a| a.eq_ignore_ascii_case(linked)) {
                    private = false;
                }
            }
            _ => return Err(Failure::Unsupported),
        }
    }
    Ok(private)
}

// Immich 4 can automatically re-link an existing video during metadata
// extraction. A known camera ID must never be sent as the public pair ID.
fn supported_motion(kind: &Kind, parts: &[Part]) -> bool {
    let jpeg = |p: &Part| matches!(p.ext.as_str(), "jpg" | "jpeg");
    let sha = |s: &str, len| s.len() == len && s.bytes().all(|v| v.is_ascii_hexdigit());
    for p in parts {
        if p.bytes == 0 || !sha(&p.sha1, 40) || !sha(&p.sha256, 64) {
            return false;
        }
        match (
            &p.content_id,
            &p.publication_cid,
            &p.original_sha1,
            &p.published_sha256,
        ) {
            (None, None, None, None) => {}
            (Some(original), Some(public), Some(wire), Some(local))
                if valid_id(original).is_ok()
                    && valid_id(public).is_ok()
                    && !original.eq_ignore_ascii_case(public)
                    && sha(wire, 40)
                    && !wire.eq_ignore_ascii_case(&p.sha1)
                    && sha(local, 64)
                    && !local.eq_ignore_ascii_case(&p.sha256) => {}
            _ => return false,
        }
    }
    match (kind, parts) {
        (Kind::Embedded, [p]) => {
            p.role == "embedded"
                && jpeg(p)
                && p.content_id.is_none()
                && p.embedded_motion_sha1
                    .as_deref()
                    .is_some_and(|s| sha(s, 40))
                && p.embedded_motion_sha256
                    .as_deref()
                    .is_some_and(|s| sha(s, 64))
        }
        (Kind::Live | Kind::Huawei, [photo, video]) => {
            photo.role == "still"
                && video.role == "motion"
                && (jpeg(photo) || matches!(photo.ext.as_str(), "heic" | "heif"))
                && matches!(
                    (kind, video.ext.as_str()),
                    (Kind::Live, "mov") | (Kind::Huawei, "mp4")
                )
                && parts
                    .iter()
                    .all(|p| p.embedded_motion_sha1.is_none() && p.embedded_motion_sha256.is_none())
                && photo.file_id != video.file_id
                && match (&photo.content_id, &video.content_id) {
                    (Some(a), Some(b)) => {
                        a.eq_ignore_ascii_case(b) && photo.publication_cid == video.publication_cid
                    }
                    _ => true,
                }
        }
        _ => false,
    }
}

impl Transport for Immich {
    fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }
    fn probe(&mut self) -> Reply<Probe> {
        self.writable = false;
        let v = self.get("/server/version")?;
        let number = |field: &str| v[field].as_u64().ok_or(Failure::Unsupported);
        let version = format!(
            "{}.{}.{}",
            number("major")?,
            number("minor")?,
            number("patch")?
        );
        let me = self.get("/users/me")?;
        let account_id = valid_id(required(&me, "id")?)?.to_owned();
        self.account = account_id.clone();
        let api = optional_probe(self.get("/api-keys/me"))?;
        let permissions_ok = me["status"] == "active"
            && api["permissions"].as_array().is_some_and(|p| {
                REQUIRED.iter().all(|s| p.iter().any(|v| v == s))
                    && p.iter()
                        .all(|x| x.as_str().is_some_and(|s| REQUIRED.contains(&s)))
            });
        let history = optional_probe(self.get("/server/version-history"))?;
        let instance_id = match (
            history.as_array().filter(|x| !x.is_empty()),
            api["id"].as_str(),
        ) {
            (Some(rows), Some(key))
                if valid_id(key).is_ok()
                    && rows
                        .iter()
                        .all(|r| r["id"].as_str().is_some_and(|s| valid_id(s).is_ok())) =>
            {
                use sha2::{Digest, Sha256};
                let mut ids = rows
                    .iter()
                    .map(|r| r["id"].as_str().unwrap_or_default())
                    .collect::<Vec<_>>();
                ids.sort_unstable();
                hex::encode(Sha256::digest(
                    serde_json::to_vec(&(key, ids)).map_err(|_| Failure::Unsupported)?,
                ))
            }
            _ => String::new(),
        };
        let partners_clear = optional_probe(self.get("/partners?direction=shared-by"))?
            .as_array()
            .is_some_and(Vec::is_empty);
        let rows = self.get("/albums")?;
        let albums = inspect_albums(&rows, &account_id, self.target_album.as_deref(), |id| {
            self.get(&format!("/albums/{id}"))
        })?;
        let compatibility = if version == "4.0.0"
            && v.get("prerelease") == Some(&Value::Null)
            && v["featureLevel"] == 5
            && !instance_id.is_empty()
            && (self.isolated || VERIFIED_RESTORE)
        {
            Compatibility {
                contract: CONTRACT.into(),
                isolated: self.isolated,
                server_restore_verified: VERIFIED_RESTORE,
                supported: vec![
                    Kind::Photo,
                    Kind::Video,
                    Kind::Live,
                    Kind::Huawei,
                    Kind::Embedded,
                ],
            }
        } else {
            Compatibility::default()
        };
        self.writable = permissions_ok && partners_clear && !compatibility.supported.is_empty();
        Ok(Probe {
            version,
            account_id,
            instance_id,
            permissions_ok,
            partners_clear,
            albums,
            compatibility,
        })
    }
    fn dynamic_clear(&mut self, kind: &Kind, parts: &[Part]) -> Reply<bool> {
        self.require_contract()?;
        Ok(supported_motion(kind, parts))
    }
    fn check(&mut self, items: &[Check]) -> Reply<Vec<Checked>> {
        self.require_contract()?;
        let mut ids = HashSet::new();
        let assets: Vec<_> = items
            .iter()
            .filter(|c| ids.insert(&c.file_id))
            .map(|c| json!({"id":c.file_id,"checksum":c.sha1}))
            .collect();
        if assets.is_empty() {
            return Err(Failure::Denied);
        }
        let body = send(
            self.http
                .post(format!("{}/assets/bulk-upload-check", self.base))
                .json(&json!({"assets":assets})),
        )?;
        array(&body["results"])?
            .iter()
            .map(|v| {
                let result = match required(v, "action")? {
                    "accept"
                        if v.get("assetId").is_none()
                            && v.get("reason").is_none()
                            && v["isTrashed"] != true =>
                    {
                        Match::New
                    }
                    "reject" if v["reason"] == "duplicate" && v["isTrashed"] == false => {
                        Match::Existing(valid_id(required(v, "assetId")?)?.into())
                    }
                    "reject" if v["isTrashed"] == true => Match::Trashed,
                    _ => Match::Rejected,
                };
                Ok(Checked {
                    file_id: required(v, "id")?.into(),
                    result,
                })
            })
            .collect()
    }
    fn upload(&mut self, input: Upload<'_>) -> Reply<Uploaded> {
        self.require_contract()?;
        let part = input.part;
        let timestamp = chrono::DateTime::from_timestamp_millis(part.modified_ms)
            .ok_or(Failure::Unsupported)?
            .to_rfc3339();
        if !part.ext.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Failure::Unsupported);
        }
        let file = Field::reader_with_length(input.data, part.bytes)
            .file_name(format!("{}.{}", id(), part.ext))
            .mime_str("application/octet-stream")
            .map_err(|_| Failure::Unsupported)?;
        let mut form = Form::new()
            .text("fileCreatedAt", timestamp.clone())
            .text("fileModifiedAt", timestamp)
            .part("assetData", file);
        if let Some(video) = input.live_video_id {
            form = form.text("livePhotoVideoId", valid_id(video)?.to_owned());
        }
        let response = send(
            self.http
                .post(format!("{}/assets", self.base))
                .timeout(Duration::from_secs(1800))
                .multipart(form),
        )?;
        let created = match required(&response, "status")? {
            "created" => true,
            "duplicate" => false,
            _ => return Err(Failure::Unknown),
        };
        Ok(Uploaded {
            remote_id: valid_id(required(&response, "id")?)?.to_owned(),
            created,
        })
    }
    fn asset(&mut self, id: &str) -> Reply<RemoteAsset> {
        self.require_contract()?;
        let a = self.get(&format!("/assets/{}", valid_id(id)?))?;
        let (private, album_ids) = self.members(id)?;
        let bytes = STANDARD
            .decode(required(&a, "checksum")?)
            .map_err(|_| Failure::Unsupported)?;
        if bytes.len() != 20 {
            return Err(Failure::Unsupported);
        }
        let available = a["isOffline"] == false
            && a["isTrashed"] == false
            && a["isArchived"] == false
            && matches!(a["visibility"].as_str(), Some("timeline" | "hidden"));
        Ok(RemoteAsset {
            video: match required(&a, "type")? {
                "IMAGE" => false,
                "VIDEO" => true,
                _ => return Err(Failure::Unsupported),
            },
            remote_id: required(&a, "id")?.into(),
            owner_id: required(&a, "ownerId")?.into(),
            sha1: hex::encode(bytes),
            available,
            private,
            standalone: a["visibility"] == "timeline",
            metadata_complete: a["hasMetadata"] == true,
            live_video_id: match &a["livePhotoVideoId"] {
                Value::Null => None,
                Value::String(s) => Some(valid_id(s)?.into()),
                _ => return Err(Failure::Unsupported),
            },
            album_ids,
        })
    }
    fn add_to_album(&mut self, album_id: &str, remote_id: &str) -> Reply<()> {
        self.require_contract()?;
        let result = send(
            self.http
                .put(format!(
                    "{}/albums/{}/assets",
                    self.base,
                    valid_id(album_id)?
                ))
                .json(&json!({"ids":[valid_id(remote_id)?]})),
        )?;
        let rows = array(&result)?;
        if rows.len() == 1 && rows[0]["id"] == remote_id && rows[0]["success"] == true {
            Ok(())
        } else {
            Err(Failure::Unknown)
        }
    }
}

pub(super) fn handle(
    registry: &mut Registry,
    req: &Value,
    action: &str,
    pending: Option<Progress>,
) -> Result<Value> {
    registry.session(req)?;
    let session = registry.current.as_mut().context("会话已失效")?;
    let cat = &mut session.catalog;
    cat.check_roots()?;
    let op = || field(req, "operation_id");
    let plan = || field(req, "plan_id");
    let payload = match action {
        "publish_targets" => to_value(cat.publication_targets()?)?,
        "publish_bind" => {
            let api_base = normalize(field(req, "api_base")?)?;
            let revision = id();
            let destination_id = match req["destination_id"].as_str() {
                Some(d) => {
                    ensure!(
                        cat.publication_targets()?
                            .iter()
                            .any(|b| b.endpoint.destination_id == d),
                        "请重新选择已有目标"
                    );
                    d.to_owned()
                }
                None => id(),
            };
            let endpoint = Endpoint {
                destination_id,
                api_base: api_base.clone(),
                credential_rev: revision.clone(),
            };
            let login=vault::prompt("Immich · API Key",&format!("{api_base}\n用户名仅用于标记。在密码栏输入限定权限的 API Key，凭据保存在此电脑的 Windows 凭据管理器。"))?;
            let mut client = Immich::new(endpoint, &login.password)?;
            // No durable binding can point at credentials that failed to save.
            let mut pending = vault::Pending::new();
            pending.save("immich", cat.library_id(), &api_base, &revision, &login)?;
            let binding = cat.bind_publication(op()?, &mut client)?;
            pending.commit();
            to_value(binding)?
        }
        "publish_plan" => {
            let binding = field(req, "binding_rev")?;
            let album = field(req, "album_id")?;
            let selected = value::<Vec<Revision>>(req, "selected")?;
            let raw = req["raw"] == true;
            let preview = if raw {
                cat.plan_publish_raw(op()?, binding, album, &selected, 900)?
            } else {
                cat.plan_publish(op()?, binding, album, &selected, 900)?
            };
            to_value(preview)?
        }
        "publish_commit" => to_value(cat.commit_publish(op()?, plan()?, field(req, "digest")?)?)?,
        "publish_cancel" => {
            to_value(cat.cancel_publication(op()?, plan()?, req["item_id"].as_str())?)?
        }
        "publish_advance" => {
            let control = pending.context("未登记发布操作")?;
            let key = plan()?;
            let job = cat.publication(key)?;
            let endpoint = cat
                .publication_targets()?
                .into_iter()
                .find(|b| b.binding_rev == job.plan.binding_rev)
                .context("目标已失效")?
                .endpoint;
            let login = vault::load(
                "immich",
                cat.library_id(),
                &endpoint.api_base,
                &endpoint.credential_rev,
            )?;
            let mut client = Immich::new(endpoint, &login.password)?;
            client.target_album = Some(job.plan.album.id);
            to_value(
                cat.advance_publication_scoped(key, &mut client, || control.0.get().cloned())?,
            )?
        }
        "publications" => to_value(cat.publications()?)?,
        _ => bail!("未知发布请求"),
    };
    Ok(payload)
}

#[cfg(test)]
mod tests;
