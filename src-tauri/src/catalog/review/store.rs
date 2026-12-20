//! User-only sidecar. Cloud verdicts are inert unless the catalogue accepts
//! the exact payload, binding lifetime, request and set. Never store pixels.
use super::*;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
const DB_ID: i64 = 0x4d545256;
const WEEK: i64 = 7 * 86400;

#[derive(serde::Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub set: String,
    pub request: String,
    pub mapping: Vec<usize>,
    pub masks: Vec<u8>,
    pub verdict: Verdict,
    pub received: i64,
    pub model: String,
    pub fingerprint: Option<String>,
}
impl Record {
    pub fn receipt(&self) -> Result<String> {
        digest(self)
    }
    pub fn valid(&self, cat: &Catalog, at: i64) -> Result<bool> {
        if self.received > at
            || self.received <= at - WEEK
            || self.masks.len() != self.mapping.len()
            || self.verdict.validate_views(&self.masks).is_err()
            || self
                .mapping
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .ne(0..self.mapping.len())
        {
            return Ok(false);
        }
        cat.review_cache_accepted(&self.set, &self.request, &self.receipt()?, at)
    }
}
pub(super) struct Store {
    db: Connection,
    scope: String,
    account: String,
}
impl Store {
    pub fn open(c: &Catalog) -> Result<Self> {
        let path = crate::vision::cache::review_path(&local_vision::cache_root(c)?)?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_millis(200))?;
        let app: i64 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if app == 0 {
            let empty: bool =
                db.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                    r.get(0)
                })?;
            ensure!(empty, "复评缓存目录内存在未知数据");
            db.execute_batch("BEGIN IMMEDIATE;
              CREATE TABLE reports(scope TEXT,k TEXT,expires INTEGER,body TEXT,PRIMARY KEY(scope,k));
              CREATE TABLE versions(account TEXT PRIMARY KEY,model TEXT,mark TEXT);
              CREATE TABLE pilots(account TEXT PRIMARY KEY,body TEXT);
              CREATE TABLE cooldown(scope TEXT PRIMARY KEY,until_ts INTEGER);
              PRAGMA application_id=0x4d545256;PRAGMA user_version=1;COMMIT;")?;
        }
        ensure!(
            db.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))? == DB_ID
                && db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 1,
            "复评缓存版本不适用"
        );
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA max_page_count=16384; PRAGMA temp_store=MEMORY;")?;

        let scope = digest(&(c.library_id(), c.epoch()))?;
        let account = digest(&(
            &scope,
            c.review_binding()?,
            deepseek::CONTRACT,
            derivative::POLICY,
        ))?;
        Ok(Self { db, scope, account })
    }
    pub fn record(&self, c: &Catalog, key: &str, at: i64) -> Result<Option<Record>> {
        let body:Option<String>=self.db.query_row("SELECT body FROM reports WHERE scope=? AND k=? AND expires>? AND length(body)<16384",
            params![self.scope,key,at],|r|r.get(0)).optional()?;
        let Some(row) = body.and_then(|s| serde_json::from_str::<Record>(&s).ok()) else {
            return Ok(None);
        };
        Ok((row.set == key && row.valid(c, at)? && self.current(&row)?).then_some(row))
    }
    fn version(&self) -> Result<Option<(String, Option<String>)>> {
        Ok(self
            .db
            .query_row(
                "SELECT model,mark FROM versions WHERE account=?",
                [&self.account],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub fn current(&self, row: &Record) -> Result<bool> {
        Ok(self
            .version()?
            .is_some_and(|(name, mark)| row.model == name && row.fingerprint == mark))
    }
    // Invalidate all previous permutations as soon as provider metadata
    // changes. An invalid ranking can still reveal a new model version.
    pub fn observe(&self, model: &str, mark: Option<&str>) -> Result<()> {
        if let Some((name, previous)) = self.version()? {
            if model == name && previous.as_deref() == mark {
                return Ok(());
            }
            self.clear()?;
        }
        self.db.execute(
            "INSERT OR REPLACE INTO versions VALUES(?,?,?)",
            params![self.account, model, mark],
        )?;
        Ok(())
    }
    pub fn stage(&self, row: &Record) -> Result<()> {
        ensure!(self.current(row)?, "模型版本有变化");
        self.db
            .execute("DELETE FROM reports WHERE expires<=?", [row.received])?;
        self.db.execute("DELETE FROM reports WHERE rowid IN(SELECT rowid FROM reports ORDER BY expires DESC LIMIT -1 OFFSET 9999)",[])?;
        self.db.execute(
            "INSERT OR REPLACE INTO reports VALUES(?,?,?,?)",
            params![
                self.scope,
                row.set,
                row.received + WEEK,
                serde_json::to_string(row)?
            ],
        )?;
        Ok(())
    }
    pub fn clear(&self) -> Result<()> {
        self.db
            .execute("DELETE FROM reports WHERE scope=?", [&self.scope])?;
        Ok(())
    }
    pub fn pilot(&self, c: &Catalog) -> Result<Trial> {
        let data: Option<String> = self
            .db
            .query_row(
                "SELECT body FROM pilots WHERE account=? AND length(body)<8192",
                [&self.account],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(data) = data {
            if c.review_pilot_receipt(&self.account)?.as_ref() == Some(&digest(&data)?) {
                return Ok(serde_json::from_str(&data)?);
            }
        }
        Ok(Trial::default())
    }
    pub fn save_pilot(&self, c: &mut Catalog, trial: &Trial) -> Result<()> {
        let data = serde_json::to_string(trial)?;
        self.db.execute(
            "INSERT OR REPLACE INTO pilots VALUES(?,?)",
            params![self.account, data],
        )?;
        c.review_accept_pilot(&self.account, &digest(&data)?)?;
        Ok(())
    }
    pub fn cooldown(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row(
                "SELECT until_ts FROM cooldown WHERE scope=?",
                [&self.scope],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }
    pub fn pause_until(&self, until: i64) -> Result<()> {
        self.db.execute("INSERT INTO cooldown VALUES(?,?) ON CONFLICT(scope) DO UPDATE SET until_ts=max(until_ts,excluded.until_ts)",params![self.scope,until])?;
        Ok(())
    }
}

#[derive(Default, Clone, serde::Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Trial {
    pub pair: bool,
    pub four: bool,
    pub reverse: bool,
    pub valid: u32,
    pub flips: u32,
    pub requests: u32,
    pub images: u32,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_micro: i64,
    pub unknown: u32,
    pub billed_micro: Option<i64>,
    pub order: Vec<usize>,
    pub winner: Option<usize>,
    pub compared: bool,
    pub verified: bool,
    pub verification: Option<(String, i64)>,
}
impl Trial {
    pub fn ready(&self) -> bool {
        self.pair
            && self.four
            && self.reverse
            && self.valid == 3
            && self.verified
            && self.billed_micro.is_some()
    }
    pub fn view(&self) -> Value {
        json!({"pair":self.pair,"four":self.four,"reverse":self.reverse,"valid":self.valid,"flips":self.flips,
       "requests":self.requests,"images":self.images,"input_tokens":self.input_tokens,"output_tokens":self.output_tokens,
       "estimated_micro":self.estimated_micro,"unknown":self.unknown,"billed_micro":self.billed_micro,"verified":self.ready(),"compared":self.compared})
    }
    pub fn record(
        &mut self,
        kind: &str,
        mapping: &[usize],
        usage: Option<&Usage>,
        valid: Option<&Verdict>,
    ) {
        self.requests = self.requests.saturating_add(1);
        self.images = self.images.saturating_add(mapping.len() as u32);
        let Some(u) = usage.filter(|u| u.validate().is_ok()) else {
            self.unknown = self.unknown.saturating_add(1);
            return;
        };
        self.input_tokens = self.input_tokens.saturating_add(u.prompt_tokens);
        self.output_tokens = self.output_tokens.saturating_add(u.completion_tokens);
        self.estimated_micro = self
            .estimated_micro
            .saturating_add(u.prompt_tokens * 2 + u.completion_tokens * 8);
        let Some(result) = valid else { return };
        let winner = match result {
            Verdict::Rank { order, .. } => LABELS
                .iter()
                .position(|l| *l == order[0])
                .and_then(|i| mapping.get(i))
                .copied(),
            _ => None,
        };
        match kind {
            "pair" if !self.pair => self.pair = true,
            "four" if !self.four && self.pair => {
                self.four = true;
                self.order = mapping.to_vec();
                self.winner = winner;
            }
            "reverse" if !self.reverse && self.four && self.order.iter().rev().eq(mapping) => {
                self.reverse = true;
                self.compared = self.winner.is_some() && winner.is_some();
                self.flips = u32::from(self.compared && self.winner != winner);
            }
            _ => return,
        }
        self.valid += 1;
    }
}
