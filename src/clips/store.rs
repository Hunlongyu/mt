//! One SQLite writer plus independent read-only search and backup connections.
//! The Rust database has its own identity and only upgrades its own v1 format on request.
use super::{Entry, Payload};
use crate::history::{Action, Filter};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use std::{path::Path, time::Duration};

mod backup;
mod vault;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use vault::Vault;
mod payload;
#[cfg(test)]
mod tests;

const APPLICATION_ID: i32 = 0x4D54_4342; // MTCB
const VERSION: i32 = 2;
const SCHEMA: &str = "
    CREATE TABLE vault(id INTEGER PRIMARY KEY CHECK(id=1), wrapped BLOB NOT NULL) STRICT;
    CREATE TABLE clips (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        digest BLOB NOT NULL UNIQUE,
        captured INTEGER NOT NULL,
        favorite INTEGER NOT NULL,
        pinned INTEGER NOT NULL,
        sensitive INTEGER NOT NULL,
        kind TEXT NOT NULL,
        width INTEGER,
        height INTEGER,
        summary BLOB NOT NULL
    ) STRICT;
    CREATE INDEX clips_protected ON clips(pinned DESC, captured DESC, id DESC)
        WHERE favorite OR pinned;
    CREATE INDEX clips_ordinary ON clips(captured DESC, id DESC)
        WHERE favorite=0 AND pinned=0;
    CREATE INDEX clips_recent ON clips(captured DESC, id DESC);
    CREATE TABLE bodies (
        id INTEGER PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
        thumbnail BLOB NOT NULL,
        text BLOB NOT NULL,
        paths BLOB NOT NULL,
        html BLOB NOT NULL,
        image BLOB NOT NULL
    ) STRICT;
    CREATE TABLE formats (
        id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
        slot INTEGER NOT NULL,
        name BLOB NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY(id, slot)
    ) STRICT, WITHOUT ROWID;";

pub struct Store {
    db: Connection,
    vault: Arc<Vault>,
    path: PathBuf,
    _lock: Option<fs::File>,
    cancel: Option<Arc<AtomicBool>>,
}

/// Carries no connection or lock across threads. The writer keeps the
/// profile lock until every reader has stopped.
#[derive(Clone)]
pub(super) struct ReadSource {
    path: PathBuf,
    vault: Arc<Vault>,
}

impl ReadSource {
    pub(super) fn open(&self, cancel: Arc<AtomicBool>) -> Result<Store, String> {
        let db = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        db.busy_timeout(Duration::from_millis(250))
            .map_err(db_error)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;",
        )
        .map_err(db_error)?;
        if backup::identity(&db)? != (APPLICATION_ID, VERSION) {
            return Err("剪贴板历史库已更改，请重启 MT".into());
        }
        Store::with_search(
            db,
            self.vault.clone(),
            self.path.clone(),
            None,
            Some(cancel),
        )
    }
}

#[derive(Default)]
struct Metadata {
    id: Option<usize>,
    captured: i64,
    favorite: bool,
    pinned: bool,
    thumbnail: Option<payload::Thumbnail>,
    pixels: Option<image::DynamicImage>,
}

pub struct Removed {
    meta: Metadata,
    payload: Payload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanupPlan {
    pub count: usize,
    writes: u64,
    data_version: i64,
}

fn data_version(db: &Connection) -> Result<i64, String> {
    db.pragma_query_value(None, "data_version", |r| r.get(0))
        .map_err(db_error)
}

fn db_error(error: rusqlite::Error) -> String {
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "剪贴板历史库正忙，请稍后重试",
        Some(ErrorCode::DiskFull) => "磁盘空间不足，无法保存剪贴板历史",
        Some(ErrorCode::ReadOnly | ErrorCode::CannotOpen) => "无法写入剪贴板历史库",
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
            "剪贴板历史库损坏，已保留原文件"
        }
        _ if matches!(error, rusqlite::Error::QueryReturnedNoRows) => "该记录已不存在",
        _ => "剪贴板历史库读写失败",
    }
    .into()
}

fn check_limit(limit: usize) -> Result<(), String> {
    (1..=100_000)
        .contains(&limit)
        .then_some(())
        .ok_or_else(|| "历史条数需在 1 到 100000 之间".into())
}

fn changed(count: usize) -> Result<(), String> {
    (count == 1)
        .then_some(())
        .ok_or_else(|| "该记录已不存在".into())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::connect(path, false)
    }

    pub fn protect_existing(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err("找不到剪贴板历史库".into());
        }
        Self::connect(path, true)
    }

    fn connect(path: &Path, upgrade: bool) -> Result<Self, String> {
        let memory = path == Path::new(":memory:");
        if !memory && let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|_| "无法创建剪贴板数据目录")?;
        }
        let lock = if memory {
            None
        } else {
            Some(backup::lock(path)?)
        };
        if !memory
            && (!path.try_exists().map_err(|_| "无法检查剪贴板历史库")?
                || path.metadata().map_err(|_| "无法检查剪贴板历史库")?.len() == 0)
        {
            let mut candidates = vec![
                backup::backup_path(path),
                backup::upgrade_path(path),
                backup::retention_path(path),
            ];
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut name = path.as_os_str().to_owned();
                name.push(suffix);
                candidates.push(name.into());
            }
            for candidate in candidates {
                if candidate
                    .try_exists()
                    .map_err(|_| "无法检查剪贴板附属文件")?
                {
                    return Err("主库缺失或为空，请检查原文件并从加密备份恢复".into());
                }
            }
        }
        let mut db = backup::connect(path, !upgrade)?;
        let vault = match backup::identity(&db)? {
            (0, 0) if !upgrade => {
                let occupied: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*')",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(db_error)?;
                if occupied {
                    return Err("历史库缺少版本标记，已保留原文件".into());
                }
                Self::initialize(&mut db)?
            }
            (APPLICATION_ID, 1) if !memory => {
                if !upgrade {
                    return Err("请退出 MT，运行 mt.exe --protect-clipboard 升级历史库".into());
                }
                backup::migrate(db, path)?;
                db = backup::connect(path, false)?;
                Self::unlock(&db)?
            }
            (APPLICATION_ID, VERSION) => Self::unlock(&db)?,
            _ => return Err("无法识别此剪贴板历史库或版本，已保留原文件".into()),
        };
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA secure_delete=ON; PRAGMA cache_size=-4096;",
        )
        .map_err(db_error)?;
        Self::with_search(db, Arc::new(vault), path.to_owned(), lock, None)
    }

    pub(super) fn reader(&self) -> ReadSource {
        ReadSource {
            path: self.path.clone(),
            vault: self.vault.clone(),
        }
    }

    fn with_search(
        db: Connection,
        vault: Arc<Vault>,
        path: PathBuf,
        lock: Option<fs::File>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Result<Self, String> {
        let search = vault.clone();
        let list_cancel = cancel.clone();
        use rusqlite::functions::FunctionFlags;
        db.create_scalar_function(
            "mt_contains",
            4,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY,
            move |context| {
                // Even a query returning no rows visits this function for
                // each candidate, so cancellation does not wait for a match.
                if cancel
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    return Err(rusqlite::Error::UserFunctionError("搜索已取消".into()));
                }
                let convert = |e| rusqlite::Error::UserFunctionError(Box::new(e));
                let digest = context.get_raw(0).as_blob().map_err(convert)?;
                let needle = context.get_raw(3).as_str().map_err(convert)?;
                for (i, field) in [(1, "text"), (2, "paths")] {
                    let data = search
                        .string(
                            digest,
                            field,
                            context.get_raw(i).as_blob().map_err(convert)?,
                        )
                        .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))?;
                    if data.to_lowercase().contains(needle) {
                        return Ok(true);
                    }
                }
                Ok(false)
            },
        )
        .map_err(db_error)?;
        Ok(Self {
            db,
            vault,
            path,
            _lock: lock,
            cancel: list_cancel,
        })
    }

    fn initialize(db: &mut Connection) -> Result<Vault, String> {
        let tx = db.transaction().map_err(db_error)?;
        tx.execute_batch(SCHEMA).map_err(db_error)?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)
            .map_err(db_error)?;
        tx.pragma_update(None, "user_version", VERSION)
            .map_err(db_error)?;
        let key = Vault::create(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(key)
    }

    fn unlock(db: &Connection) -> Result<Vault, String> {
        db.prepare("SELECT c.digest,c.captured,c.favorite,c.pinned,c.sensitive,c.kind,c.width,c.height,c.summary,
                    b.thumbnail,b.text,b.paths,b.html,b.image,f.name,f.data,f.slot
                    FROM clips c JOIN bodies b USING(id) LEFT JOIN formats f USING(id)")
            .map_err(|_|"历史库结构不完整，已保留原文件")?;
        Vault::open(db)
    }

    pub fn ordinary_count(&self) -> Result<usize, String> {
        self.db
            .query_row(
                "SELECT count(*) FROM clips WHERE favorite=0 AND pinned=0",
                [],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    #[cfg(test)]
    pub fn capture(
        &mut self,
        data: &Payload,
        captured_ms: i64,
        limit: usize,
    ) -> Result<usize, String> {
        self.capture_with_pixels(data, None, captured_ms, limit)
    }

    pub fn capture_with_pixels(
        &mut self,
        data: &Payload,
        pixels: Option<image::DynamicImage>,
        captured_ms: i64,
        limit: usize,
    ) -> Result<usize, String> {
        payload::validate(data)?;
        let tx = self.db.transaction().map_err(db_error)?;
        let meta = Metadata {
            captured: next_timestamp(&tx, captured_ms)?,
            pixels,
            ..Metadata::default()
        };
        let id = merge(&tx, &self.vault, data, meta)?;
        trim(&tx, limit)?;
        tx.commit().map_err(db_error)?;
        Ok(id)
    }

    fn summaries(&self, filter: Filter) -> Result<rusqlite::CachedStatement<'_>, String> {
        let predicate = match filter {
            Filter::All => "1",
            Filter::Text => "kind IN ('text', 'html', 'formats')",
            Filter::Image => "kind='image'",
            Filter::File => "kind='files'",
            Filter::Favorite => "favorite",
        };
        // Two disjoint partial indexes let a normal refresh stop at the
        // display limit without scanning the entire history or sorting blobs.
        // The unfiltered browse path never accesses the payload tables.
        let sql = format!(
            "WITH summaries AS NOT MATERIALIZED (
                SELECT id,captured,favorite,pinned,sensitive,kind,width,height,
                       digest, CASE WHEN ?2 AND sensitive THEN X'' ELSE summary END
                FROM clips
                WHERE {predicate}
                AND (?1='' OR ((NOT ?2 OR NOT sensitive) AND
                     (SELECT mt_contains(clips.digest,b.text,b.paths,?1) FROM bodies b WHERE b.id=clips.id)))
             )
             SELECT * FROM summaries WHERE favorite OR pinned
             UNION ALL
             SELECT * FROM (
                 SELECT * FROM summaries WHERE favorite=0 AND pinned=0
                 ORDER BY captured DESC,id DESC LIMIT ?3
             )"
        );
        self.db.prepare_cached(&sql).map_err(db_error)
    }

    /// Favorites and pins are outside the display limit. Probe their
    /// partial index without counting every row in an oversized collection.
    pub(super) fn many_protected(&self, budget: usize) -> Result<bool, String> {
        self.db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM clips WHERE favorite OR pinned LIMIT 1 OFFSET ?1)",
            )
            .map_err(db_error)?
            .query_row([budget], |row| row.get(0))
            .map_err(db_error)
    }

    pub fn list(
        &self,
        query: &str,
        filter: Filter,
        mask: bool,
        limit: usize,
    ) -> Result<Vec<Entry>, String> {
        check_limit(limit)?;
        let mut stmt = self.summaries(filter)?;
        let mut rows = stmt
            .query(params![query.trim().to_lowercase(), mask, limit])
            .map_err(db_error)?;
        let mut entries = Vec::new();
        let mut budget = 128 * 1024 * 1024_usize;
        while let Some(r) = rows.next().map_err(db_error)? {
            if self
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                return Err("列表读取已取消".into());
            }
            let overflow = "历史摘要过多，请减少显示条数或缩小搜索范围";
            budget = budget.checked_sub(size_of::<Entry>()).ok_or(overflow)?;
            let mut entry = Entry {
                id: r.get(0).map_err(db_error)?,
                captured_ms: r.get(1).map_err(db_error)?,
                favorite: r.get(2).map_err(db_error)?,
                pinned: r.get(3).map_err(db_error)?,
                sensitive: r.get(4).map_err(db_error)?,
                ..Entry::default()
            };
            if !mask || !entry.sensitive {
                let kind: String = r.get(5).map_err(db_error)?;
                entry.rich = kind == "html";
                entry.formats_only = kind == "formats";
                if kind == "image" {
                    entry.image_size =
                        Some((r.get(6).map_err(db_error)?, r.get(7).map_err(db_error)?));
                }
                let digest: Vec<u8> = r.get(8).map_err(db_error)?;
                let bytes: Vec<u8> = r.get(9).map_err(db_error)?;
                let summary = decode_summary(&self.vault, &digest, &bytes)?;
                entry.text = summary.text;
                entry.file_count = summary.count;
                if let Some(file) = summary.first {
                    entry.files.push(file);
                }
                budget = budget
                    .checked_sub(entry.text.len() + entry.files.first().map_or(0, String::len))
                    .ok_or(overflow)?;
            }
            entries.push(entry);
        }
        entries.sort_unstable_by_key(|e| std::cmp::Reverse((e.pinned, e.captured_ms, e.id)));
        Ok(entries)
    }

    pub fn load(&self, id: usize) -> Result<Payload, String> {
        read_payload(&self.db, &self.vault, id)
    }

    pub fn thumbnail(&self, id: usize, mask: bool) -> Result<Option<Vec<u8>>, String> {
        let item = self
            .db
            .query_row(
                "SELECT digest,thumbnail FROM clips JOIN bodies USING(id)
             WHERE id=? AND kind='image' AND (NOT ? OR NOT sensitive)",
                params![id, mask],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        item.map(|(digest, bytes)| self.vault.read(&digest, "thumbnail", &bytes))
            .transpose()
    }

    pub fn toggle(&mut self, id: usize, action: Action, limit: usize) -> Result<(), String> {
        let sql = match action {
            Action::Favorite => "UPDATE clips SET favorite=NOT favorite WHERE id=?",
            Action::Pin => "UPDATE clips SET pinned=NOT pinned WHERE id=?",
            Action::Remove => return Err("请使用删除操作".into()),
        };
        let tx = self.db.transaction().map_err(db_error)?;
        changed(tx.execute(sql, [id]).map_err(db_error)?)?;
        trim(&tx, limit)?;
        tx.commit().map_err(db_error)
    }

    pub fn remove(&mut self, id: usize) -> Result<Removed, String> {
        let tx = self.db.transaction().map_err(db_error)?;
        let payload = read_payload(&tx, &self.vault, id)?;
        let thumbnail = read_thumbnail(&tx, &self.vault, id)?;
        let meta = tx
            .query_row(
                "DELETE FROM clips WHERE id=? RETURNING captured,favorite,pinned",
                [id],
                |r| {
                    Ok(Metadata {
                        id: Some(id),
                        captured: r.get(0)?,
                        favorite: r.get(1)?,
                        pinned: r.get(2)?,
                        thumbnail,
                        pixels: None,
                    })
                },
            )
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(Removed { meta, payload })
    }

    pub fn restore(&mut self, removed: Removed, limit: usize) -> Result<(), String> {
        let tx = self.db.transaction().map_err(db_error)?;
        merge(&tx, &self.vault, &removed.payload, removed.meta)?;
        trim(&tx, limit)?;
        tx.commit().map_err(db_error)
    }

    pub fn touch(&mut self, id: usize, captured_ms: i64) -> Result<(), String> {
        let tx = self.db.transaction().map_err(db_error)?;
        let captured = next_timestamp(&tx, captured_ms)?;
        changed(
            tx.execute(
                "UPDATE clips SET captured=? WHERE id=?",
                params![captured, id],
            )
            .map_err(db_error)?,
        )?;
        tx.commit().map_err(db_error)
    }

    pub fn cleanup_plan(&self) -> Result<CleanupPlan, String> {
        Ok(CleanupPlan {
            data_version: data_version(&self.db)?,
            writes: self.db.total_changes(),
            count: self.ordinary_count()?,
        })
    }

    pub fn clear_ordinary(&mut self, plan: CleanupPlan) -> Result<(), String> {
        // Counts can stay equal after a recapture, a retention trim or a
        // change of markers. Check both this writer and other connections
        // under the write lock before acting on the user's confirmation.
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        if tx.total_changes() != plan.writes || data_version(&tx)? != plan.data_version {
            return Err("历史记录已变化，请重新确认清理范围".into());
        }
        let removed = tx
            .execute("DELETE FROM clips WHERE favorite=0 AND pinned=0", [])
            .map_err(db_error)?;
        if removed != plan.count {
            return Err("历史条数已变化，已取消清理".into());
        }
        tx.commit().map_err(db_error)
    }

    pub fn clear(&mut self) -> Result<(), String> {
        let tx = self.db.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM clips", []).map_err(db_error)?;
        if self.path != Path::new(":memory:") {
            backup::remove(&self.path)?;
        }
        tx.commit().map_err(db_error)?;
        // The delete has committed even if reclaiming unused space needs to wait.
        let _ = self
            .db
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }

    pub fn prune(&mut self, limit: usize) -> Result<(), String> {
        trim(&self.db, limit)
    }
}

fn next_timestamp(db: &Connection, now: i64) -> Result<i64, String> {
    let latest: Option<i64> = db
        .query_row("SELECT MAX(captured) FROM clips", [], |r| r.get(0))
        .map_err(db_error)?;
    Ok(latest.map_or(now, |t| now.max(t.saturating_add(1))))
}

fn trim(db: &Connection, limit: usize) -> Result<(), String> {
    check_limit(limit)?;
    db.execute(
        "DELETE FROM clips WHERE id IN (
            SELECT id FROM clips WHERE favorite=0 AND pinned=0
            ORDER BY captured DESC,id DESC LIMIT -1 OFFSET ?)",
        [limit],
    )
    .map_err(db_error)?;
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Summary {
    text: String,
    first: Option<String>,
    count: usize,
}
impl Summary {
    fn from_data(data: &Payload) -> Self {
        Self {
            text: data.text.chars().take(256).collect(),
            first: data.files.first().map(|p| p.chars().take(1024).collect()),
            count: data.files.len(),
        }
    }
}
fn decode_summary(vault: &Vault, digest: &[u8], bytes: &[u8]) -> Result<Summary, String> {
    serde_json::from_slice(&vault.read(digest, "summary", bytes)?)
        .map_err(|_| "历史摘要损坏".into())
}

fn read_thumbnail(
    db: &Connection,
    vault: &Vault,
    id: usize,
) -> Result<Option<payload::Thumbnail>, String> {
    let result=db.query_row("SELECT digest,width,height,thumbnail FROM clips JOIN bodies USING(id) WHERE id=? AND width IS NOT NULL",
        [id],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get(1)?,r.get(2)?,r.get::<_,Vec<u8>>(3)?))).optional().map_err(db_error)?;
    result
        .map(|(digest, width, height, data)| {
            Ok(payload::Thumbnail {
                width,
                height,
                png: vault.read(&digest, "thumbnail", &data)?,
            })
        })
        .transpose()
}

fn merge(db: &Connection, vault: &Vault, data: &Payload, meta: Metadata) -> Result<usize, String> {
    let digest = vault.digest(data);
    let existing = db
        .query_row(
            "UPDATE clips SET captured=MAX(captured,?1),favorite=MAX(favorite,?2),
            pinned=MAX(pinned,?3),sensitive=MAX(sensitive,?4) WHERE digest=?5 RETURNING id",
            params![
                meta.captured,
                meta.favorite,
                meta.pinned,
                data.sensitive,
                digest
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if let Some(id) = existing {
        return Ok(id);
    }

    // Kind controls presentation only. Browsers often copy an image with
    // an <img> fragment, while office selections also include real text.
    let (kind, width, height, thumbnail) = if !data.files.is_empty() {
        ("files", None, None, Vec::new())
    } else if !data.html.is_empty() && (!data.text.is_empty() || data.image.is_empty()) {
        ("html", None, None, Vec::new())
    } else if !data.image.is_empty() {
        let preview = match (meta.thumbnail, meta.pixels) {
            (Some(preview), _) => preview,
            (None, Some(image)) => payload::scale(image)?,
            (None, None) => payload::thumbnail(&data.image)?,
        };
        (
            "image",
            Some(preview.width),
            Some(preview.height),
            preview.png,
        )
    } else if data.text.is_empty() {
        ("formats", None, None, Vec::new())
    } else {
        ("text", None, None, Vec::new())
    };
    let summary = serde_json::to_vec(&Summary::from_data(data)).map_err(|_| "历史摘要编码失败")?;
    let seal = |name: &str, bytes: &[u8]| vault.seal(&digest, name, bytes);
    let id:usize=db.query_row(
        "INSERT INTO clips(id,digest,captured,favorite,pinned,sensitive,kind,width,height,summary)
         VALUES(?,?,?,?,?,?,?,?,?,?) RETURNING id",
        params![meta.id,digest,meta.captured,meta.favorite,meta.pinned,data.sensitive,kind,width,height,seal("summary",&summary)?],
        |r|r.get(0)).map_err(db_error)?;
    db.execute(
        "INSERT INTO bodies(id,thumbnail,text,paths,html,image) VALUES(?,?,?,?,?,?)",
        params![
            id,
            seal("thumbnail", &thumbnail)?,
            seal("text", data.text.as_bytes())?,
            seal("paths", data.files.join("\n").as_bytes())?,
            seal("html", &data.html)?,
            seal("image", &data.image)?
        ],
    )
    .map_err(db_error)?;
    for (slot, (name, bytes)) in data.formats.iter().enumerate() {
        db.execute(
            "INSERT INTO formats(id,slot,name,data) VALUES(?,?,?,?)",
            params![
                id,
                slot,
                seal(&format!("name{slot}"), name.as_bytes())?,
                seal(&format!("data{slot}"), bytes)?
            ],
        )
        .map_err(db_error)?;
    }
    Ok(id)
}

fn read_payload(db: &Connection, vault: &Vault, id: usize) -> Result<Payload, String> {
    let mut stmt=db.prepare_cached("SELECT text,paths,sensitive,html,image,digest FROM clips JOIN bodies USING(id) WHERE id=?").map_err(db_error)?;
    let mut rows = stmt.query([id]).map_err(db_error)?;
    let row = rows.next().map_err(db_error)?.ok_or("该记录已不存在")?;
    let blob = |i: usize| {
        row.get_ref(i)
            .map_err(db_error)?
            .as_blob()
            .map_err(|_| "历史记录内容损坏".to_string())
    };
    let digest = blob(5)?;
    let mut data = Payload {
        text: vault.string(digest, "text", blob(0)?)?,
        files: vault
            .string(digest, "paths", blob(1)?)?
            .lines()
            .map(str::to_owned)
            .collect(),
        sensitive: row.get(2).map_err(db_error)?,
        html: vault.read(digest, "html", blob(3)?)?,
        image: vault.read(digest, "image", blob(4)?)?,
        ..Default::default()
    };
    let mut extra = db
        .prepare_cached("SELECT slot,name,data FROM formats WHERE id=?")
        .map_err(db_error)?;
    let mut extras = extra.query([id]).map_err(db_error)?;
    while let Some(r) = extras.next().map_err(db_error)? {
        let slot: usize = r.get(0).map_err(db_error)?;
        let name = vault.string(
            digest,
            &format!("name{slot}"),
            &r.get::<_, Vec<u8>>(1).map_err(db_error)?,
        )?;
        let bytes = vault.read(
            digest,
            &format!("data{slot}"),
            &r.get::<_, Vec<u8>>(2).map_err(db_error)?,
        )?;
        data.formats.insert(name, bytes);
    }
    payload::validate(&data)?;
    if digest != vault.digest(&data) {
        return Err("剪贴板记录不完整，已取消读取".into());
    }
    Ok(data)
}
