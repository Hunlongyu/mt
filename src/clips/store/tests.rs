use super::*;
use std::{fs, io::Cursor};

fn memory() -> Store {
    Store::open(Path::new(":memory:")).unwrap()
}

fn text(value: &str) -> Payload {
    Payload {
        text: value.into(),
        ..Payload::default()
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(w, h)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn list(store: &Store) -> Vec<Entry> {
    store.list("", Filter::All, false, 100).unwrap()
}

impl Store {
    pub(in crate::clips) fn seed_text(&mut self, count: i64) {
        // One transaction avoids timing fsync or pruning the fixture per row.
        let tx = self.db.transaction().unwrap();
        let body = "abc中".repeat(64);
        for captured in 1..=count {
            merge(
                &tx,
                &self.vault,
                &text(&format!("{captured:08} {body}")),
                Metadata {
                    captured,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
}

#[test]
fn active_read_only_search_stops_at_the_next_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = Store::open(&dir.path().join("history.db")).unwrap();
    writer.seed_text(5);
    let cancelled = Arc::new(AtomicBool::new(false));
    let reader = writer.reader().open(cancelled.clone()).unwrap();
    assert!(reader.db.execute("DELETE FROM clips", []).is_err());
    let mut stmt = reader.summaries(Filter::All).unwrap();
    let mut rows = stmt.query(params!["abc", true, 5]).unwrap();
    assert!(rows.next().unwrap().is_some());
    writer.capture(&text("changed"), 10, 6).unwrap();
    cancelled.store(true, Ordering::Release);
    assert!(rows.next().is_err());
    assert_eq!(writer.ordinary_count().unwrap(), 6);
}

#[test]
fn cancellation_keeps_the_last_published_backup() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = Store::open(&dir.path().join("history.db")).unwrap();
    writer.seed_text(3);
    writer.backup().unwrap();
    let path = backup::backup_path(&writer.path);
    let before = fs::read(&path).unwrap();
    writer.capture(&text("new"), 10, 10).unwrap();
    assert!(writer.backup_until(&AtomicBool::new(true)).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn reopening_preserves_payload_and_recapture_keeps_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mt/clipboard-rust.sqlite3");
    let mut store = Store::open(&path).unwrap();
    let mut data = text("示例");
    data.html = b"<b>sample</b>".to_vec();
    data.formats
        .insert("Rich Text Format".into(), vec![10, 0, 255]);
    let id = store.capture(&data, 100, 10).unwrap();
    store.toggle(id, Action::Favorite, 10).unwrap();
    let plain = store.capture(&text("示例"), 100, 10).unwrap();
    assert_ne!(plain, id);
    assert_eq!(store.capture(&data, 99, 10).unwrap(), id);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.load(id).unwrap(), data);
    let rows = list(&store);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].favorite && rows[0].rich);
    assert!(rows[0].captured_ms > rows[1].captured_ms);
    store.touch(plain, 101).unwrap();
    assert_eq!(list(&store)[0].id, plain);
    store.clear().unwrap();
    assert!(list(&store).is_empty());
    for table in ["bodies", "formats"] {
        let count: usize = store
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    assert!(store.capture(&data, 200, 10).unwrap() > plain);
}

#[test]
fn ordinary_limit_protects_pins_and_favorites_and_applies_after_search() {
    let mut store = memory();
    let pin = store.capture(&text("置顶"), 1, 3).unwrap();
    store.toggle(pin, Action::Pin, 3).unwrap();
    let favorite = store.capture(&text("收藏"), 2, 3).unwrap();
    store.toggle(favorite, Action::Favorite, 3).unwrap();
    let long = text(&format!("{}尾部%_abc", "文".repeat(5000)));
    let oldest = store.capture(&long, 3, 3).unwrap();
    let latest = store.capture(&text("新记录"), 4, 3).unwrap();
    let ids: Vec<_> = store
        .list("", Filter::All, false, 1)
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(ids, [pin, latest, favorite]);
    let selected = store.list(" %_ABC ", Filter::Text, true, 1).unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, oldest);
    assert_eq!(selected[0].text.chars().count(), 256);
    assert_eq!(store.load(oldest).unwrap(), long);
    assert_eq!(
        store.list("", Filter::Favorite, true, 1).unwrap()[0].id,
        favorite
    );
    store.prune(1).unwrap();
    assert!(store.load(oldest).is_err());
    assert_eq!(list(&store).len(), 3);
    store.toggle(favorite, Action::Favorite, 1).unwrap();
    assert!(store.load(favorite).is_err());
    assert!(store.prune(0).is_err());
    assert_eq!(list(&store).len(), 2);
}

#[test]
fn ordinary_cleanup_keeps_protected_rows_and_existing_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let mut store = Store::open(&path).unwrap();
    let pin = store.capture(&text("置顶"), 1, 10).unwrap();
    store.toggle(pin, Action::Pin, 10).unwrap();
    let fav = store.capture(&text("收藏"), 2, 10).unwrap();
    store.toggle(fav, Action::Favorite, 10).unwrap();
    let mut ordinary = text("普通");
    ordinary.sensitive = true;
    ordinary.formats.insert("Rich Text Format".into(), vec![1]);
    let removed = store.capture(&ordinary, 3, 10).unwrap();
    store.backup().unwrap();
    store.protect_retention().unwrap();
    fs::copy(backup::backup_path(&path), backup::upgrade_path(&path)).unwrap();
    let snapshots = || {
        [
            backup::backup_path(&path),
            backup::upgrade_path(&path),
            backup::retention_path(&path),
        ]
        .map(|file| fs::read(file).unwrap())
    };
    let before = snapshots();
    let plan = store.cleanup_plan().unwrap();
    assert_eq!(plan.count, 1);
    store.clear_ordinary(plan).unwrap();
    assert_eq!(store.cleanup_plan().unwrap().count, 0);
    assert_eq!(store.load(pin).unwrap(), text("置顶"));
    assert_eq!(store.load(fav).unwrap(), text("收藏"));
    assert!(store.load(removed).is_err());
    store.verify().unwrap();
    assert_eq!(snapshots(), before);
    assert_eq!(store.restore_backup(10).unwrap().added, 1);
}

#[test]
fn ordinary_cleanup_rejects_same_count_after_recapture_marker_swap_or_external_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let mut store = Store::open(&path).unwrap();
    let a = store.capture(&text("甲"), 1, 2).unwrap();
    let b = store.capture(&text("乙"), 2, 2).unwrap();
    store.toggle(b, Action::Pin, 2).unwrap();
    let plan = store.cleanup_plan().unwrap();
    store.capture(&text("甲"), 3, 2).unwrap();
    assert!(store.clear_ordinary(plan).is_err());
    let plan = store.cleanup_plan().unwrap();
    store.toggle(a, Action::Favorite, 2).unwrap();
    store.toggle(b, Action::Pin, 2).unwrap();
    assert!(store.clear_ordinary(plan).is_err());
    let plan = store.cleanup_plan().unwrap();
    let other = Connection::open(&path).unwrap();
    other
        .execute("UPDATE clips SET captured=4 WHERE id=?", [b])
        .unwrap();
    assert!(store.clear_ordinary(plan).is_err());
    assert_eq!(list(&store).len(), 2);
    assert_eq!(store.ordinary_count().unwrap(), 1);
}

#[test]
fn delete_undo_merges_with_an_intervening_copy_without_stale_ids() {
    let mut store = memory();
    let data = text("恢复");
    let id = store.capture(&data, 10, 2).unwrap();
    store.toggle(id, Action::Pin, 2).unwrap();
    let before = list(&store);
    let deleted = store.remove(id).unwrap();
    assert!(store.load(id).is_err());
    assert!(store.touch(id, 20).is_err());
    store.restore(deleted, 2).unwrap();
    assert_eq!(list(&store), before);
    let deleted = store.remove(id).unwrap();
    let fresh = store.capture(&data, 30, 2).unwrap();
    store.restore(deleted, 2).unwrap();
    assert_ne!(fresh, id);
    let rows = list(&store);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, fresh);
    assert!(rows[0].pinned);
    assert_eq!(rows[0].captured_ms, 30);
}

#[test]
fn masked_sensitive_rows_expose_neither_previews_nor_search_matches() {
    let mut store = memory();
    let mut data = text("受保护");
    data.files.push(r"C:\样本\100%_TEST.txt".into());
    let id = store.capture(&data, 1, 10).unwrap();
    data.sensitive = true;
    assert_eq!(store.capture(&data, 2, 10).unwrap(), id);
    data.sensitive = false;
    assert_eq!(store.capture(&data, 3, 10).unwrap(), id);
    let rows = store.list("", Filter::File, true, 10).unwrap();
    assert!(rows[0].sensitive && rows[0].files.is_empty() && rows[0].text.is_empty());
    assert!(
        store
            .list("受保护", Filter::All, true, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list("test", Filter::File, true, 10)
            .unwrap()
            .is_empty()
    );
    let rows = store.list(r"\100%_test", Filter::File, false, 10).unwrap();
    assert_eq!(rows[0].files, data.files);
    assert!(store.load(id).unwrap().sensitive);
}

#[test]
fn parallel_office_formats_prefer_text_but_browser_image_html_keeps_the_bitmap() {
    let mut store = memory();
    let mut data = Payload {
        image: png(20, 30),
        html: b"<table><tr><td>A</td></tr></table>".to_vec(),
        ..text("A")
    };
    let office = store.capture(&data, 1, 10).unwrap();
    assert_eq!(store.load(office).unwrap(), data);
    data.text.clear();
    data.html = b"<img>".to_vec();
    let browser = store.capture(&data, 2, 10).unwrap();
    assert_eq!(store.load(browser).unwrap(), data);
    let text_rows = store.list("", Filter::Text, false, 10).unwrap();
    assert_eq!(text_rows.len(), 1);
    assert_eq!(text_rows[0].id, office);
    assert!(text_rows[0].rich);
    let images = store.list("", Filter::Image, false, 10).unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].id, browser);
    assert_eq!(images[0].image_size, Some((20, 30)));
}

#[test]
fn card_thumbnail_matches_cover_position_for_tall_and_wide_transparent_images() {
    for (w, h, x0, y0) in [(444, 1600, 0, 641), (1600, 206, 578, 0)] {
        let source = image::RgbaImage::from_fn(w, h, |x, y| {
            if (x0..x0 + 444).contains(&x) && (y0..y0 + 206).contains(&y) {
                image::Rgba([255, 0, 0, 128])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let mut bytes = Cursor::new(Vec::new());
        source
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let preview = payload::thumbnail(bytes.get_ref()).unwrap();
        let decoded = image::load_from_memory(&preview.png).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (333, 155));
        assert!(
            decoded
                .pixels()
                .all(|p| p[0] > 250 && p[2] == 0 && p[3] == 128)
        );
    }
}

#[test]
fn image_summary_preserves_original_dimensions_and_full_data_is_loaded_on_demand() {
    let mut store = memory();
    let data = Payload {
        image: png(480, 1280),
        ..Payload::default()
    };
    let id = store.capture(&data, 1, 10).unwrap();
    assert!(store.list("", Filter::Text, false, 10).unwrap().is_empty());
    let rows = store.list("", Filter::Image, false, 10).unwrap();
    assert_eq!(rows[0].image_size, Some((480, 1280)));
    let png = store.thumbnail(id, false).unwrap().unwrap();
    let thumb = image::load_from_memory(&png).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (333, 155));
    assert_eq!(store.load(id).unwrap(), data);
    let removed = store.remove(id).unwrap();
    assert_eq!(removed.meta.thumbnail.as_ref().unwrap().png, png);
    store.restore(removed, 10).unwrap();
    assert_eq!(list(&store), rows);
    store
        .db
        .execute("UPDATE bodies SET image=X'00'", [])
        .unwrap();
    assert!(store.load(id).is_err());
    assert_eq!(list(&store), rows);
}

#[test]
fn small_refresh_does_not_scan_or_sort_the_entire_history() {
    use rusqlite::StatementStatus;
    let store = memory();
    store
        .db
        .execute_batch(
            "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
         INSERT INTO clips(digest,captured,favorite,pinned,sensitive,kind,summary)
         SELECT CAST(i AS BLOB),i,i=2,i=1,0,'text',X'' FROM n",
        )
        .unwrap();
    let mut stmt = store.summaries(Filter::All).unwrap();
    {
        let mut rows = stmt.query(params!["", false, 3]).unwrap();
        while rows.next().unwrap().is_some() {}
    }
    assert!(stmt.get_status(StatementStatus::FullscanStep) < 100);
    assert_eq!(stmt.get_status(StatementStatus::Sort), 0);
    let mut ids = stmt
        .query_map(params!["", false, 3], |r| r.get::<_, usize>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 9998, 9999, 10000]);
}

#[test]
fn invalid_data_and_invalid_limits_do_not_leave_partial_rows() {
    let mut store = memory();
    assert!(store.capture(&text("bad limit"), 1, 0).is_err());
    for data in [
        Payload::default(),
        Payload {
            image: vec![1, 2],
            ..Payload::default()
        },
        Payload {
            image: png(16385, 1),
            ..Payload::default()
        },
        Payload {
            files: vec!["a".into(); 1001],
            ..Payload::default()
        },
        text(&"🙂".repeat(500_001)),
    ] {
        assert!(store.capture(&data, 1, 10).is_err());
    }
    assert!(list(&store).is_empty());
    let mut extra = Payload::default();
    extra.formats.insert("example".into(), vec![0, 1]);
    let id = store.capture(&extra, 1, 10).unwrap();
    assert!(list(&store)[0].formats_only);
    assert_eq!(store.load(id).unwrap(), extra);
}

#[test]
fn foreign_and_newer_schemas_are_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unknown.sqlite");
    for sql in [
        "CREATE TABLE history (value TEXT)",
        "PRAGMA user_version=2",
        "PRAGMA application_id=55; PRAGMA user_version=1",
    ] {
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(Store::open(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

const V1_SCHEMA: &str = "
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
        thumbnail BLOB NOT NULL,
        text TEXT NOT NULL,
        paths TEXT NOT NULL
    ) STRICT;
    CREATE INDEX clips_protected ON clips(pinned DESC, captured DESC, id DESC)
        WHERE favorite OR pinned;
    CREATE INDEX clips_ordinary ON clips(captured DESC, id DESC)
        WHERE favorite=0 AND pinned=0;
    CREATE INDEX clips_recent ON clips(captured DESC, id DESC);
    CREATE TABLE bodies (
        id INTEGER PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
        html BLOB NOT NULL,
        image BLOB NOT NULL
    ) STRICT;
    CREATE TABLE formats (
        id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        data BLOB NOT NULL,
        PRIMARY KEY(id, name)
    ) STRICT, WITHOUT ROWID;";

fn seed_legacy(path: &Path) -> Payload {
    let db = Connection::open(path).unwrap();
    db.execute_batch(V1_SCHEMA).unwrap();
    db.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    db.pragma_update(None, "user_version", 1).unwrap();
    let mut p = text("private-clipboard-example");
    p.sensitive = true;
    p.files = vec![r"C:\users\private-file-example.txt".into(), "其他".into()];
    p.html = b"<b>private-html-example</b>".to_vec();
    p.formats.insert(
        "private-format-example".into(),
        b"private-rtf-example".to_vec(),
    );
    db.execute(
        "INSERT INTO clips VALUES(42,?,121,1,1,1,'files',NULL,NULL,X'',?,?)",
        params![payload::digest(&p), p.text, p.files.join("\n")],
    )
    .unwrap();
    db.execute("INSERT INTO bodies VALUES(42,?,X'')", [&p.html])
        .unwrap();
    for (key, value) in &p.formats {
        db.execute("INSERT INTO formats VALUES(42,?,?)", params![key, value])
            .unwrap();
    }
    p
}

#[test]
fn migration_preserves_payload_and_flags_and_protects_both_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let p = seed_legacy(&path);
    assert!(Store::open(&path).is_err());
    let mut store = Store::protect_existing(&path).unwrap();
    assert!(Store::open(&path).is_err());
    assert_eq!(store.verify().unwrap(), 1);
    let row = &list(&store)[0];
    assert_eq!((row.id, row.captured_ms), (42, 121));
    assert!(row.pinned && row.favorite && row.sensitive);
    assert_eq!(store.load(42).unwrap(), p);
    assert!(
        store
            .list("private", Filter::All, true, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list("PRIVATE-FILE", Filter::File, false, 10)
            .unwrap()
            .len(),
        1
    );
    store
        .capture(&text("private-after-upgrade"), 1024, 20)
        .unwrap();
    for file in fs::read_dir(dir.path()).unwrap() {
        let file = file.unwrap().path();
        // Windows exclusively locks the application lock and SQLite's shared
        // memory index. Only the main, WAL and snapshot hold record bytes.
        if file == path.with_added_extension("lock") || file.ends_with("history.db-shm") {
            continue;
        }
        let bytes = fs::read(file).unwrap();
        assert!(!bytes.windows(b"private-".len()).any(|x| x == b"private-"));
    }
    assert!(Store::recover_missing(&path).is_err());
    drop(store);
    fs::remove_file(&path).unwrap();
    assert!(Store::open(&path).is_err());
    Store::recover_missing(&path).unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.verify().unwrap(), 1);
    assert_eq!(store.load(42).unwrap(), p);
}

#[test]
fn prior_snapshot_is_never_overwritten_during_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    seed_legacy(&path);
    let before = fs::read(&path).unwrap();
    let archive = backup::upgrade_path(&path);
    fs::write(&archive, b"existing").unwrap();
    assert!(Store::protect_existing(&path).is_err());
    assert_eq!(fs::read(archive).unwrap(), b"existing");
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn corrupt_v1_aborts_upgrade_and_leaves_source_and_backup_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    seed_legacy(&path);
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE clips SET text='changed'", [])
        .unwrap();
    let original = fs::read(&path).unwrap();
    assert!(Store::protect_existing(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!backup::upgrade_path(&path).exists());
}

#[test]
fn invalid_keys_and_swapped_ciphertexts_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let mut store = Store::open(&path).unwrap();
    store.capture(&text("abc"), 100, 10).unwrap();
    store.capture(&text("def"), 200, 10).unwrap();
    store.backup().unwrap();
    let original = fs::read(backup::backup_path(&path)).unwrap();
    store
        .db
        .execute(
            "UPDATE bodies SET text=(SELECT text FROM bodies WHERE id=2) WHERE id=1",
            [],
        )
        .unwrap();
    assert!(store.load(1).is_err());
    assert!(store.backup().is_err());
    assert_eq!(fs::read(backup::backup_path(&path)).unwrap(), original);
    store
        .db
        .execute("UPDATE vault SET wrapped=X'CC'", [])
        .unwrap();
    drop(store);
    assert!(Store::open(&path).is_err());
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM clips", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        2
    );
}

#[test]
fn encrypted_backup_merges_without_id_collisions_and_clear_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let mut store = Store::open(&path).unwrap();
    let data = Payload {
        image: png(8, 30),
        sensitive: true,
        ..Payload::default()
    };
    let id = store.capture(&data, 10, 10).unwrap();
    assert!(store.thumbnail(id, true).unwrap().is_none());
    store.toggle(id, Action::Pin, 10).unwrap();
    store.backup_due().unwrap();
    let backup = backup::backup_path(&path);
    assert!(
        !fs::read(&backup)
            .unwrap()
            .windows(8)
            .any(|x| x == b"\x89PNG\r\n\x1a\n")
    );
    store.remove(id).unwrap();
    store.capture(&text("new"), 20, 10).unwrap();
    let report = store.restore_backup(10).unwrap();
    assert_eq!((report.added, report.matched, report.discarded), (1, 0, 0));
    let report = store.restore_backup(10).unwrap();
    assert_eq!((report.added, report.matched, report.discarded), (0, 1, 0));
    let rows = list(&store);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].pinned && rows[0].sensitive);
    assert_eq!(store.load(rows[0].id).unwrap(), data);
    assert_eq!(store.load(rows[1].id).unwrap(), text("new"));
    store.clear().unwrap();
    assert!(!backup.exists());
    assert_eq!(store.verify().unwrap(), 0);
}

#[test]
fn protected_entries_do_not_bypass_the_reader_budget() {
    let mut store = memory();
    store.seed_text(502);
    assert!(!store.many_protected(500).unwrap());
    store
        .db
        .execute("UPDATE clips SET favorite=1 WHERE id <= 500", [])
        .unwrap();
    assert!(!store.many_protected(500).unwrap());
    store
        .db
        .execute("UPDATE clips SET pinned=1 WHERE id=501", [])
        .unwrap();
    assert!(store.many_protected(500).unwrap());
    assert_eq!(store.list("", Filter::All, true, 1).unwrap().len(), 502);
}
