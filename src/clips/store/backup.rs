//! Backups always contain protected records. Upgrade via a separate encrypted
//! database, and install it only after an independently reopened backup verifies.
use super::*;
use std::{
    fs::{File, OpenOptions},
    time::SystemTime,
};
use tempfile::{NamedTempFile, TempPath};

pub(super) fn backup_path(path: &Path) -> PathBuf {
    path.with_added_extension("bak")
}

pub(super) fn upgrade_path(path: &Path) -> PathBuf {
    path.with_added_extension("pre-upgrade.bak")
}

pub(super) fn retention_path(path: &Path) -> PathBuf {
    path.with_added_extension("before-retention.bak")
}

fn latest(path: &Path) -> Result<PathBuf, String> {
    for file in [backup_path(path), upgrade_path(path)] {
        if file.try_exists().map_err(|_| "无法检查本机备份")? {
            return Ok(file);
        }
    }
    Ok(retention_path(path))
}

pub(super) fn lock(path: &Path) -> Result<File, String> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_added_extension("lock"))
        .map_err(|_| "无法打开剪贴板历史锁")?;
    lock.try_lock()
        .map_err(|_| "此剪贴板历史正在使用，请退出其他 MT 实例")?;
    Ok(lock)
}

pub(super) fn connect(path: &Path, create: bool) -> Result<Connection, String> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let db = Connection::open_with_flags(path, flags).map_err(db_error)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(db_error)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY;",
    )
    .map_err(db_error)?;
    Ok(db)
}

pub(super) fn identity(db: &Connection) -> Result<(i32, i32), String> {
    Ok((
        db.pragma_query_value(None, "application_id", |r| r.get(0))
            .map_err(db_error)?,
        db.pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?,
    ))
}
fn check(db: &Connection) -> Result<(), String> {
    let status: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(db_error)?;
    let bad: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check) OR
        EXISTS(SELECT 1 FROM clips LEFT JOIN bodies USING(id) WHERE bodies.id IS NULL)",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if status != "ok" || bad {
        return Err("历史库完整性检查失败，已保留原文件".into());
    }
    Ok(())
}

fn temporary(path: &Path) -> Result<TempPath, String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    NamedTempFile::new_in(parent)
        .map(|file| file.into_temp_path())
        .map_err(|_| "无法创建加密临时库".into())
}
fn publish(file: TempPath, path: &Path, overwrite: bool) -> Result<(), String> {
    OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.sync_all())
        .map_err(|_| "历史文件同步失败")?;
    let result = if overwrite {
        file.persist(path)
    } else {
        file.persist_noclobber(path)
    };
    result.map_err(|_| "无法安装已验证的历史库，请检查占用和写入权限".into())
}

fn open_backup(path: &Path) -> Result<(Connection, Vault), String> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "没有可读取的加密备份")?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;")
        .map_err(db_error)?;
    if identity(&db)? != (APPLICATION_ID, VERSION) {
        return Err("加密备份格式不兼容".into());
    }
    let vault = Store::unlock(&db)?;
    check(&db)?;
    Ok((db, vault))
}

pub(super) fn remove(path: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    for file in [backup_path(path), upgrade_path(path), retention_path(path)] {
        if file.try_exists().map_err(|_| "无法检查本机备份")? {
            drop(open_backup(&file)?);
            files.push(file);
        }
    }
    for file in files {
        fs::remove_file(file).map_err(|_| "无法移除本机备份，已取消清空")?;
    }
    Ok(())
}

fn records(
    db: &Connection,
    mut f: impl FnMut(usize, Metadata) -> Result<(), String>,
) -> Result<usize, String> {
    let mut stmt = db
        .prepare("SELECT id,captured,favorite,pinned FROM clips ORDER BY id")
        .map_err(db_error)?;
    let mut rows = stmt.query([]).map_err(db_error)?;
    let mut count = 0;
    while let Some(row) = rows.next().map_err(db_error)? {
        let id = row.get(0).map_err(db_error)?;
        f(
            id,
            Metadata {
                id: Some(id),
                captured: row.get(1).map_err(db_error)?,
                favorite: row.get(2).map_err(db_error)?,
                pinned: row.get(3).map_err(db_error)?,
                thumbnail: None,
                pixels: None,
            },
        )?;
        count += 1;
    }
    Ok(count)
}

// open_backup already checked the structure and foreign keys. Keep the
// per-record check separate to avoid scanning every snapshot twice.
fn verify(db: &Connection, vault: &Vault, cancel: &AtomicBool) -> Result<usize, String> {
    records(db, |id, _| {
        running(cancel)?;
        let payload = read_payload(db, vault, id)?;
        let (digest, summary, thumb): (Vec<u8>, Vec<u8>, Vec<u8>) = db
            .query_row(
                "SELECT digest,summary,thumbnail FROM clips JOIN bodies USING(id) WHERE id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(db_error)?;
        vault.read(&digest, "thumbnail", &thumb)?;
        if decode_summary(vault, &digest, &summary)? != Summary::from_data(&payload) {
            return Err("历史摘要校验失败".into());
        }
        Ok(())
    })
}

fn running(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("备份已取消".into());
    }
    Ok(())
}

fn snapshot(db: &Connection, path: &Path, cancel: &AtomicBool) -> Result<TempPath, String> {
    use rusqlite::backup::{Backup, StepResult};
    let temp = temporary(path)?;
    {
        let mut copy = connect(&temp, true)?;
        let backup = Backup::new(db, &mut copy).map_err(db_error)?;
        loop {
            running(cancel)?;
            match backup.step(256).map_err(db_error)? {
                StepResult::Done => break,
                StepResult::More => std::thread::sleep(Duration::from_millis(1)),
                _ => return Err("历史库正忙，请稍后重试备份".into()),
            }
        }
        drop(backup);
        copy.execute_batch("PRAGMA journal_mode=DELETE;")
            .map_err(db_error)?;
    }
    Ok(temp)
}

pub(super) fn migrate(mut source: Connection, path: &Path) -> Result<(), String> {
    check(&source)?;
    // Consolidate a possible WAL before replacement. Another client holding the
    // old connection prevents this mode change and cancels the upgrade.
    let mode: String = source
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .map_err(db_error)?;
    if mode != "delete" {
        return Err("历史库正在使用，无法升级".into());
    }
    let tx = source
        .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
        .map_err(db_error)?;
    let stage = temporary(path)?;
    let count = {
        let mut protected = connect(&stage, true)?;
        let vault = Store::initialize(&mut protected)?;
        let dest = protected.transaction().map_err(db_error)?;
        let count = records(&tx, |id, meta| {
            let data = read_legacy(&tx, id)?;
            let stored = merge(&dest, &vault, &data, meta)?;
            if stored != id {
                return Err("升级后的历史记录标识异常".into());
            }
            Ok(())
        })?;
        dest.commit().map_err(db_error)?;
        count
    };
    let (safe, vault) = open_backup(&stage)?;
    let cancel = AtomicBool::new(false);
    if verify(&safe, &vault, &cancel)? != count {
        return Err("升级后记录数量不符".into());
    }
    records(&tx, |id, meta| {
        let original = read_legacy(&tx, id)?;
        let same:bool=safe.query_row("SELECT captured=? AND favorite=? AND pinned=? AND sensitive=? FROM clips WHERE id=?",
            params![meta.captured,meta.favorite,meta.pinned,original.sensitive,id],|r|r.get(0)).map_err(db_error)?;
        if !same || read_payload(&safe, &vault, id)? != original {
            return Err("升级前后内容不一致".into());
        }
        Ok(())
    })?;
    let backup = upgrade_path(path);
    let copy = snapshot(&safe, &backup, &cancel)?;
    {
        let (db, key) = open_backup(&copy)?;
        if verify(&db, &key, &cancel)? != count {
            return Err("加密备份记录数量不符".into());
        }
    }
    publish(copy, &backup, false)?;
    drop(safe);
    tx.commit().map_err(db_error)?;
    drop(source);
    publish(stage, path, true)
}

pub struct Restored {
    pub added: usize,
    pub matched: usize,
    pub discarded: usize,
}

impl Store {
    pub fn verify(&self) -> Result<usize, String> {
        check(&self.db)?;
        verify(&self.db, &self.vault, &AtomicBool::new(false))
    }
    pub fn backup(&self) -> Result<(), String> {
        self.backup_until(&AtomicBool::new(false))
    }
    pub fn backup_until(&self, cancel: &AtomicBool) -> Result<(), String> {
        self.backup_at(backup_path(&self.path), true, cancel)
    }
    pub fn protect_retention(&self) -> Result<(), String> {
        self.backup_at(retention_path(&self.path), false, &AtomicBool::new(false))
    }

    fn backup_at(&self, path: PathBuf, replace: bool, cancel: &AtomicBool) -> Result<(), String> {
        running(cancel)?;
        if path.try_exists().map_err(|_| "无法检查本机备份")? {
            if !replace {
                return Err("请先另存已有的 before-retention.bak，已保留历史库并停止记录".into());
            }
            drop(open_backup(&path)?);
        }
        // A stable WAL read transaction prevents a stream of captures
        // restarting the SQLite backup on every page batch.
        let tx = self.db.unchecked_transaction().map_err(db_error)?;
        tx.query_row("SELECT 1 FROM vault WHERE id=1", [], |_| Ok(()))
            .map_err(db_error)?;
        let stage = snapshot(&tx, &path, cancel)?;
        tx.commit().map_err(db_error)?;
        running(cancel)?;
        {
            let (db, key) = open_backup(&stage)?;
            verify(&db, &key, cancel)?;
        }
        running(cancel)?;
        publish(stage, &path, replace)
    }

    pub fn backup_due(&self) -> Result<(), String> {
        if self.needs_backup()? {
            self.backup()?;
        }
        Ok(())
    }

    pub fn needs_backup(&self) -> Result<bool, String> {
        if self.path == Path::new(":memory:") {
            return Ok(false);
        }
        let path = backup_path(&self.path);
        if let Ok(modified) = fs::metadata(path).and_then(|m| m.modified())
            && SystemTime::now()
                .duration_since(modified)
                .unwrap_or_default()
                < Duration::from_secs(86400)
        {
            return Ok(false);
        }
        let any: bool = self
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM clips)", [], |r| r.get(0))
            .map_err(db_error)?;
        Ok(any)
    }

    pub fn storage_status(&self) -> String {
        let mut wal = self.path.as_os_str().to_owned();
        wal.push("-wal");
        let size = |path: &Path| fs::metadata(path).map_or(0, |m| m.len());
        let bytes = size(&self.path).saturating_add(size(Path::new(&wal)));
        let backup = [
            backup_path(&self.path),
            upgrade_path(&self.path),
            retention_path(&self.path),
        ]
        .iter()
        .filter_map(|file| fs::metadata(file).ok()?.modified().ok())
        .max()
        .map(|when| {
            chrono::DateTime::<chrono::Local>::from(when)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "暂无可用时间".to_owned());
        format!(
            "历史库 {:.1} MiB  ·  最近备份 {backup}",
            bytes as f64 / 1048576.0
        )
    }

    pub fn restore_backup(&mut self, limit: usize) -> Result<Restored, String> {
        let (db, key) = open_backup(&latest(&self.path)?)?;
        verify(&db, &key, &AtomicBool::new(false))?;
        let tx = self.db.transaction().map_err(db_error)?;
        let total = || {
            tx.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get::<_, usize>(0))
                .map_err(db_error)
        };
        let before = total()?;
        let count = records(&db, |id, mut meta| {
            let data = read_payload(&db, &key, id)?;
            meta.thumbnail = read_thumbnail(&db, &key, id)?;
            meta.id = None;
            merge(&tx, &self.vault, &data, meta)?;
            Ok(())
        })?;
        let merged = total()?;
        let added = merged - before;
        trim(&tx, limit)?;
        let discarded = merged - total()?;
        tx.commit().map_err(db_error)?;
        Ok(Restored {
            added,
            matched: count - added,
            discarded,
        })
    }

    /// For a missing or damaged main database, the user first moves the
    /// original and its SQLite sidecars aside. Never overwrite an existing one.
    pub fn recover_missing(path: &Path) -> Result<(), String> {
        let _guard = lock(path)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            if Path::new(&name).try_exists().map_err(|_| "无法检查原库")? {
                return Err("请先移走原库及附属文件".into());
            }
        }
        let (db, key) = open_backup(&latest(path)?)?;
        let cancel = AtomicBool::new(false);
        verify(&db, &key, &cancel)?;
        let stage = snapshot(&db, path, &cancel)?;
        publish(stage, path, false)
    }
}

fn read_legacy(db: &Connection, id: usize) -> Result<Payload, String> {
    let (mut data, expected): (Payload, Vec<u8>) = db.query_row(
        "SELECT text,paths,sensitive,html,image,digest FROM clips JOIN bodies USING(id) WHERE id=?",
        [id], |r| Ok((Payload {
            text: r.get(0)?,
            files: r.get::<_, String>(1)?.lines().map(str::to_owned).collect(),
            sensitive: r.get(2)?,
            html: r.get(3)?,
            image: r.get(4)?,
            ..Payload::default()
        }, r.get(5)?)),
    ).map_err(db_error)?;
    let mut stmt = db
        .prepare_cached("SELECT name,data FROM formats WHERE id=?")
        .map_err(db_error)?;
    let extras = stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(db_error)?;
    for extra in extras {
        let (name, bytes) = extra.map_err(db_error)?;
        data.formats.insert(name, bytes);
    }
    payload::validate(&data)?;
    if expected.as_slice() != payload::digest(&data) {
        return Err("剪贴板记录不完整，已取消读取".into());
    }
    Ok(data)
}
