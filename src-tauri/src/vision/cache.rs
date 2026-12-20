//! User-local, disposable FP32 descriptors. The catalog is authoritative:
//! a vector staged here is usable only when its exact key and payload digest
//! have also been accepted in the current catalog generation.
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const WIDTH: usize = 384;
const RETRY_AFTER: i64 = 300;
const FOLDER: &str = "vision-v1";
const FILE: &str = "features.sqlite";
// Shared budget for every library, including restored epochs. Start evicting
// before the SQLite limit so an interrupted batch can be retried.
const LIMIT: i64 = 2 * 1024 * 1024 * 1024;
const HIGH_WATER: i64 = LIMIT * 9 / 10;
const BATCH: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key(String);

impl Key {
    /// preprocessing covers the decoder, orientation, colour transform and tensor revision.
    pub(crate) fn new(
        sha256: &str,
        role: &str,
        frame_ms: Option<u64>,
        preprocessing: &str,
        model_sha: &str,
        runtime_sha: &str,
        backend: &str,
    ) -> Result<Self> {
        ensure!(
            [sha256, model_sha, runtime_sha]
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|x| x.is_ascii_hexdigit())),
            "特征摘要格式无效"
        );
        ensure!(
            !role.is_empty() && !preprocessing.is_empty() && matches!(backend, "cpu" | "cuda"),
            "特征配置无效"
        );
        let descriptor = serde_json::to_vec(&(
            "vision-v1",
            sha256,
            role,
            frame_ms,
            preprocessing,
            model_sha,
            runtime_sha,
            "fp32",
            backend,
        ))?;
        Ok(Self(hex::encode(Sha256::digest(descriptor))))
    }
    pub(crate) fn digest(&self) -> &str {
        &self.0
    }
    pub(crate) fn payload_digest(&self, vector: Option<&[f32]>) -> String {
        self.checksum(&encode(vector))
    }
    fn checksum(&self, bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(self.0.as_bytes());
        h.update(bytes);
        hex::encode(h.finalize())
    }
}

fn encode(vector: Option<&[f32]>) -> Vec<u8> {
    vector
        .unwrap_or_default()
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}
fn valid(v: &[f32]) -> bool {
    v.len() == WIDTH && (v.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() - 1.0).abs() <= 1e-4
}

#[derive(Debug, PartialEq)]
pub(crate) enum Hit {
    Missing,
    Failed,
    Vector(Vec<f32>),
}

pub(crate) struct Cache {
    conn: Connection,
    scope: String,
    generation: i64,
}

#[cfg(windows)]
fn protect(dir: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::{
            Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL},
            Security::{
                Authorization::{
                    SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, SET_ACCESS,
                    SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
                },
                GetTokenInformation, TokenUser, DACL_SECURITY_INFORMATION,
                PROTECTED_DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                TOKEN_QUERY, TOKEN_USER,
            },
            Storage::FileSystem::FILE_ALL_ACCESS,
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    let path = dir
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: token_info is aligned for TOKEN_USER and remains alive while
    // building the ACL. The ACL is released after the synchronous setter.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut token_info = [0usize; 128];
        let mut len = 0;
        let result = GetTokenInformation(
            token,
            TokenUser,
            Some(token_info.as_mut_ptr().cast()),
            std::mem::size_of_val(&token_info) as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        result?;
        let user = &*token_info.as_ptr().cast::<TOKEN_USER>();
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_ALL_ACCESS.0,
            grfAccessMode: SET_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(user.User.Sid.0.cast()),
                ..Default::default()
            },
        };
        let mut acl = null_mut();
        SetEntriesInAclW(Some(&[entry]), None, &mut acl).ok()?;
        let status = SetNamedSecurityInfoW(
            PCWSTR(path.as_ptr()),
            SE_FILE_OBJECT,
            PROTECTED_DACL_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl),
            None,
        );
        LocalFree(Some(HLOCAL(acl.cast())));
        status.ok()?;
    }
    Ok(())
}
#[cfg(unix)]
fn protect(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?)
}

fn database_path(root: &Path) -> Result<PathBuf> {
    scoped_path(root, FOLDER)
}
pub(crate) fn review_path(root: &Path) -> Result<PathBuf> {
    scoped_path(root, "review-v1")
}
fn scoped_path(root: &Path, folder: &str) -> Result<PathBuf> {
    fs::create_dir_all(root)?;
    let dir = dunce::canonicalize(root)?.join(folder);
    match fs::create_dir(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        r => r?,
    }
    ensure!(
        fs::symlink_metadata(&dir)?.is_dir() && dunce::canonicalize(&dir)? == dir,
        "缓存目录已变化"
    );
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        ensure!(
            matches!(
                entry.file_name().to_str(),
                Some(
                    FILE | "features.sqlite-shm"
                        | "features.sqlite-wal"
                        | "features.sqlite-journal"
                )
            ),
            "缓存目录含其他文件"
        );
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            r => r?,
        };
        ensure!(meta.is_file(), "缓存路径不是常规文件");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(meta.nlink() == 1, "缓存文件存在硬链接");
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{
                Foundation::HANDLE,
                Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
            };
            let f = match fs::File::open(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                r => r?,
            };
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed handle and output are alive throughout the call.
            unsafe {
                GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info)?;
            }
            ensure!(info.nNumberOfLinks == 1, "缓存文件存在硬链接");
        }
    }
    protect(&dir).context("不能将缓存权限限定为当前用户")?;
    Ok(dir.join(FILE))
}

fn now() -> Result<i64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64)
}

impl Cache {
    pub(crate) fn open(root: &Path, library: &str, epoch: &str, generation: i64) -> Result<Self> {
        ensure!(
            !library.is_empty() && !epoch.is_empty() && generation >= 0,
            "未知的图库缓存分区"
        );
        let scope = hex::encode(Sha256::digest(serde_json::to_vec(&(library, epoch))?));
        let mut conn = Connection::open_with_flags(
            database_path(root)?,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_millis(200))?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA temp_store=MEMORY;",
        )?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let app: i64 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
        ensure!(
            matches!((version, app), (0, 0) | (1, 0x4D544659)),
            "缓存版本不兼容"
        );
        if version == 0 {
            ensure!(
                !conn
                    .prepare("SELECT 1 FROM sqlite_schema LIMIT 1")?
                    .exists([])?,
                "未知缓存文件"
            );
            conn.execute_batch(
                "PRAGMA page_size=4096; PRAGMA auto_vacuum=INCREMENTAL;
                BEGIN IMMEDIATE;
                CREATE TABLE partitions(scope TEXT PRIMARY KEY,generation INTEGER NOT NULL) STRICT;
                CREATE TABLE features(
                  scope TEXT NOT NULL,generation INTEGER NOT NULL,key TEXT NOT NULL,
                  value BLOB NOT NULL CHECK(length(value) IN (0,1536)),digest TEXT NOT NULL,
                  updated INTEGER NOT NULL,touched INTEGER NOT NULL,
                  UNIQUE(scope,generation,key)
                ) STRICT;
                CREATE INDEX recent ON features(touched);
                PRAGMA application_id=0x4D544659;
                PRAGMA user_version=1; COMMIT;",
            )?;
        }
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
            PRAGMA wal_autocheckpoint=256; PRAGMA journal_size_limit=2097152;",
        )?;
        let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
        ensure!(page_size == 4096, "未知缓存页大小");
        conn.pragma_update(None, "max_page_count", LIMIT / page_size)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO partitions VALUES(?,?) ON CONFLICT(scope) DO UPDATE
            SET generation=excluded.generation WHERE generation<excluded.generation",
            params![&scope, generation],
        )?;
        let current: i64 = tx.query_row(
            "SELECT generation FROM partitions WHERE scope=?",
            [&scope],
            |r| r.get(0),
        )?;
        ensure!(current == generation, "缓存已清除");
        tx.commit()?;
        Ok(Self {
            conn,
            scope,
            generation,
        })
    }

    /// The catalog must already have committed the new generation. Advance
    /// the fence *before* attempting physical deletion, even on a full disk.
    pub(crate) fn clear(root: &Path, library: &str, epoch: &str, generation: i64) -> Result<()> {
        let cache = Self::open(root, library, epoch, generation)?;
        while cache.conn.execute(
            "DELETE FROM features WHERE rowid IN
            (SELECT rowid FROM features WHERE scope=? AND generation<? LIMIT 1024)",
            params![cache.scope, generation],
        )? > 0
        {}
        cache
            .conn
            .execute_batch("PRAGMA incremental_vacuum; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    fn check(conn: &Connection, scope: &str, generation: i64) -> Result<()> {
        ensure!(
            conn.prepare_cached("SELECT 1 FROM partitions WHERE scope=? AND generation=?")?
                .exists(params![scope, generation])?,
            "缓存代次已变化"
        );
        Ok(())
    }

    /// Validate all rows before staging them atomically. The caller checks
    /// pause/session/fence before the commit and publishes receipts separately.
    pub(crate) fn write(
        &mut self,
        rows: &[(Key, Option<Vec<f32>>)],
        live: impl Fn() -> bool,
    ) -> Result<()> {
        ensure!(
            rows.len() <= BATCH && rows.iter().all(|(_, v)| v.as_deref().is_none_or(valid)),
            "模型输出不合格"
        );
        ensure!(live(), "分析已停止");
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, &self.scope, self.generation)?;
        let at = now()?;
        Self::evict(&tx, HIGH_WATER)?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT OR REPLACE INTO features
                (scope,generation,key,value,digest,updated,touched) VALUES(?,?,?,?,?,?,?)",
            )?;
            for (key, vector) in rows {
                let bytes = encode(vector.as_deref());
                let digest = key.checksum(&bytes);
                insert.execute(params![
                    self.scope,
                    self.generation,
                    key.digest(),
                    bytes,
                    digest,
                    at,
                    at
                ])?;
            }
        }
        ensure!(live(), "分析已停止");
        tx.commit()?;
        Ok(())
    }

    fn evict(conn: &Connection, high_water: i64) -> Result<()> {
        let pages: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let free: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
        if (pages - free) * 4096 >= high_water {
            conn.execute(
                "DELETE FROM features WHERE rowid IN
              (SELECT rowid FROM features ORDER BY touched,rowid LIMIT 4096)",
                [],
            )?;
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, keys: &[Key], retry: bool) -> Result<Vec<Hit>> {
        ensure!(keys.len() <= BATCH, "读取特征超出单批上限");
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::check(&tx, &self.scope, self.generation)?;
        let at = now()?;
        let mut hits = Vec::with_capacity(keys.len());
        {
            let mut lookup=tx.prepare_cached("SELECT value,digest,updated,touched FROM features
                WHERE scope=? AND generation=? AND key=? AND length(value) IN (0,1536) AND length(digest)=64")?;
            let mut touch = tx.prepare_cached(
                "UPDATE features SET touched=?4 WHERE scope=?1 AND generation=?2 AND key=?3",
            )?;
            for key in keys {
                let found = lookup
                    .query_row(params![self.scope, self.generation, key.digest()], |r| {
                        Ok((
                            r.get::<_, Vec<u8>>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })
                    .optional()?;
                let Some((bytes, digest, updated, touched)) = found else {
                    hits.push(Hit::Missing);
                    continue;
                };
                let hit = if key.checksum(&bytes) != digest {
                    Hit::Missing
                } else if bytes.is_empty() {
                    if !retry && (0..RETRY_AFTER).contains(&at.saturating_sub(updated)) {
                        Hit::Failed
                    } else {
                        Hit::Missing
                    }
                } else {
                    let values = bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|v| f32::from_le_bytes(*v))
                        .collect::<Vec<_>>();
                    if valid(&values) {
                        Hit::Vector(values)
                    } else {
                        Hit::Missing
                    }
                };
                if matches!(hit, Hit::Vector(_)) && at.saturating_sub(touched) >= 60 {
                    touch.execute(params![self.scope, self.generation, key.digest(), at])?;
                }
                hits.push(hit);
            }
        }
        tx.commit()?;
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;

    fn key(n: u64) -> Key {
        Key::new(
            &format!("{n:064x}"),
            "still",
            None,
            "oriented-rgb-cubic-v1",
            &"a".repeat(64),
            &"b".repeat(64),
            "cpu",
        )
        .unwrap()
    }
    fn vector(index: usize) -> Vec<f32> {
        let mut v = vec![0.; WIDTH];
        v[index] = 1.;
        v
    }

    #[test]
    fn incremental_cache_checks_backend_scope_checksums_and_retries() -> Result<()> {
        let dir = tempdir()?;
        let keys = [key(1), key(2), key(3)];
        let rows = [(keys[0].clone(), Some(vector(1))), (keys[1].clone(), None)];
        {
            let mut cache = Cache::open(dir.path(), "lib", "epoch", 0)?;
            cache.write(&rows, || true)?;
        }
        let mut reopened = Cache::open(dir.path(), "lib", "epoch", 0)?;
        assert_eq!(
            reopened.read(&keys, false)?,
            vec![Hit::Vector(vector(1)), Hit::Failed, Hit::Missing]
        );
        assert_eq!(reopened.read(&keys, true)?[1], Hit::Missing);
        for (lib, epoch) in [("lib", "new epoch"), ("different library", "epoch")] {
            let mut other = Cache::open(dir.path(), lib, epoch, 0)?;
            assert!(other.read(&keys, false)?.iter().all(|v| *v == Hit::Missing));
        }
        let mut variants = vec![];
        for (role, ms, preprocess, model, runtime, backend) in [
            ("still", None, "oriented-rgb-cubic-v1", "a", "b", "cuda"),
            ("still", None, "oriented-rgb-cubic-v1", "a", "c", "cpu"),
            ("still", None, "oriented-rgb-cubic-v1", "c", "b", "cpu"),
            ("still", None, "updated-v2", "a", "b", "cpu"),
            (
                "motion",
                Some(100),
                "oriented-rgb-cubic-v1",
                "a",
                "b",
                "cpu",
            ),
        ] {
            variants.push(Key::new(
                &format!("{:064x}", 1),
                role,
                ms,
                preprocess,
                &model.repeat(64),
                &runtime.repeat(64),
                backend,
            )?);
        }
        assert!(reopened
            .read(&variants, false)?
            .iter()
            .all(|v| *v == Hit::Missing));
        reopened.conn.execute("UPDATE features SET updated=0", [])?;
        assert_eq!(reopened.read(&keys, false)?[1], Hit::Missing);
        let stored: String = reopened.conn.query_row(
            "SELECT digest FROM features WHERE key=?",
            [keys[0].digest()],
            |r| r.get(0),
        )?;
        assert_eq!(stored, keys[0].payload_digest(Some(&vector(1))));
        reopened.conn.execute(
            "UPDATE features SET value=? WHERE key=?",
            params![encode(Some(&vector(2))), keys[0].digest()],
        )?;
        assert_eq!(reopened.read(&keys, false)?[0], Hit::Missing);
        let nan = vec![f32::NAN; WIDTH];
        reopened.conn.execute(
            "UPDATE features SET value=?,digest=? WHERE key=?",
            params![
                encode(Some(&nan)),
                keys[0].payload_digest(Some(&nan)),
                keys[0].digest()
            ],
        )?;
        assert_eq!(reopened.read(&keys, false)?[0], Hit::Missing);
        Ok(())
    }

    #[test]
    fn foreign_schema_is_not_migrated_or_used() -> Result<()> {
        let dir = tempdir()?;
        let path = database_path(dir.path())?;
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA user_version=1; CREATE TABLE unrelated(x TEXT); INSERT INTO unrelated VALUES('keep');")?;
        assert!(Cache::open(dir.path(), "a", "b", 0).is_err());
        assert_eq!(
            db.query_row("SELECT x FROM unrelated", [], |row| row.get::<_, String>(0))?,
            "keep"
        );
        Ok(())
    }

    #[test]
    fn invalid_or_cancelled_batch_cannot_publish_partial_rows() -> Result<()> {
        let dir = tempdir()?;
        let mut cache = Cache::open(dir.path(), "a", "b", 0)?;
        for bad in [
            vec![],
            vec![0.; WIDTH],
            vec![1.; WIDTH],
            vec![f32::INFINITY; WIDTH],
            vec![f32::NAN; WIDTH],
            vec![1.],
        ] {
            assert!(cache
                .write(&[(key(1), Some(vector(0))), (key(2), Some(bad))], || true)
                .is_err());
        }
        let polls = AtomicUsize::new(0);
        assert!(cache
            .write(&[(key(1), Some(vector(0)))], || polls
                .fetch_add(1, Ordering::Relaxed)
                == 0)
            .is_err());
        assert_eq!(polls.load(Ordering::Relaxed), 2);
        assert_eq!(
            cache.read(&[key(1), key(2)], false)?,
            [Hit::Missing, Hit::Missing]
        );
        Ok(())
    }

    #[test]
    fn committed_clear_rejects_late_writes_without_erasing_other_epochs() -> Result<()> {
        let dir = tempdir()?;
        let mut cache = Cache::open(dir.path(), "a", "b", 0)?;
        let mut other = Cache::open(dir.path(), "a", "new", 0)?;
        let rows = [(key(0), Some(vector(0)))];
        cache.write(&rows, || true)?;
        other.write(&rows, || true)?;
        Cache::clear(dir.path(), "a", "b", 1)?;
        assert!(Cache::open(dir.path(), "a", "b", 0).is_err());
        assert!(cache.write(&rows, || true).is_err());
        assert!(cache.read(&[key(0)], false).is_err());
        let mut fresh = Cache::open(dir.path(), "a", "b", 1)?;
        assert_eq!(fresh.read(&[key(0)], false)?, [Hit::Missing]);
        assert_eq!(other.read(&[key(0)], false)?, [Hit::Vector(vector(0))]);
        Ok(())
    }

    #[test]
    fn eviction_prefers_cold_entries_and_aliases_are_refused() -> Result<()> {
        let dir = tempdir()?;
        let mut cache = Cache::open(dir.path(), "a", "b", 0)?;
        for i in 0..=4 {
            let rows = (i * 1024..i * 1024 + 1024)
                .map(|n| (key(n), None))
                .collect::<Vec<_>>();
            cache.write(&rows, || true)?;
        }
        cache.conn.execute("UPDATE features SET touched=0", [])?;
        cache.conn.execute(
            "UPDATE features SET touched=42 WHERE key=?",
            [key(0).digest()],
        )?;
        Cache::evict(&cache.conn, 1)?;
        assert_eq!(
            cache.read(&[key(0), key(1), key(5119)], false)?,
            [Hit::Failed, Hit::Missing, Hit::Failed]
        );
        drop(cache);
        fs::hard_link(dir.path().join(FOLDER).join(FILE), dir.path().join("alias"))?;
        assert!(Cache::open(dir.path(), "a", "b", 0).is_err());
        Ok(())
    }
}
