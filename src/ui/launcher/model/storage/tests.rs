use super::super::Options;
use super::*;
use crate::launcher_layout::DEFAULT;
use serde_json::{Value, json};
use tempfile::tempdir;

#[test]
fn retired_glow_loads_and_imports_as_particles_without_changing_the_layout() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(FILE);
    let (_, mut expected) = Store::load(dir.path()).unwrap();
    expected.catalog.save(Some(10), "测试", "demo.exe").unwrap();
    let mut fixture: Value = serde_json::from_slice(&expected.encode().unwrap()).unwrap();
    fixture["state"]["hover"] = json!("glow");
    for version in [1, 2, VERSION] {
        fixture["version"] = json!(version);
        let bytes = serde_json::to_vec(&fixture).unwrap();
        fs::write(&path, &bytes).unwrap();
        let (_, loaded) = Store::load(dir.path()).unwrap();
        assert_eq!(loaded, expected);
        assert_eq!(State::import(&path).unwrap(), expected);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let encoded: Value = serde_json::from_slice(&loaded.encode().unwrap()).unwrap();
        assert_eq!(encoded["state"]["hover"], "particles");
    }
}

#[test]
fn tab_animation_and_speed_round_trip_and_omit_defaults_independently() {
    use TabAnimation::{Cover, Fade, Indicator, Push, SharedAxis};
    use TabSpeed::{Half, Normal, ThreeQuarters};

    let dir = tempdir().unwrap();
    let (mut store, mut state) = Store::load(dir.path()).unwrap();
    let path = dir.path().join("动画.json");
    assert_eq!((state.tab_animation, state.tab_speed), (Push, Half));
    for (animation, speed, effect_value, speed_value) in [
        (Push, ThreeQuarters, None, Some("three_quarters")),
        (SharedAxis, Normal, Some("shared_axis"), Some("normal")),
        (Cover, Half, Some("cover"), None),
        (Fade, Half, Some("fade"), None),
        (Indicator, Half, Some("indicator"), None),
        (TabAnimation::None, Normal, Some("none"), Some("normal")),
        (Push, Half, None, None),
    ] {
        let previous = state.clone();
        state.tab_animation = animation;
        state.tab_speed = speed;
        state.export(&path).unwrap();
        let document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            document["state"].get("tab_animation").cloned(),
            effect_value.map(Value::from)
        );
        assert_eq!(
            document["state"].get("tab_speed").cloned(),
            speed_value.map(Value::from)
        );
        store.save_import(&State::import(&path).unwrap()).unwrap();
        assert_eq!(
            State::import(&dir.path().join(IMPORT_BACKUP)).unwrap(),
            previous
        );
        assert_eq!(Store::load(dir.path()).unwrap().1, state);
    }
}

#[test]
fn legacy_animation_names_and_explicit_defaults_load_without_rewriting_the_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(FILE);
    let (_, mut expected) = Store::load(dir.path()).unwrap();
    let mut document: Value = serde_json::from_slice(&expected.encode().unwrap()).unwrap();
    for (name, animation) in [
        ("horizontal", TabAnimation::Push),
        ("vertical", TabAnimation::Push),
        ("zoom", TabAnimation::Indicator),
    ] {
        document["state"]["tab_animation"] = json!(name);
        let bytes = serde_json::to_vec(&document).unwrap();
        fs::write(&path, &bytes).unwrap();
        expected.tab_animation = animation;
        assert_eq!(Store::load(dir.path()).unwrap().1, expected);
        assert_eq!(State::import(&path).unwrap(), expected);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    document["state"]["tab_animation"] = json!("push");
    document["state"]["tab_speed"] = json!("half");
    expected.tab_animation = TabAnimation::Push;
    let bytes = serde_json::to_vec(&document).unwrap();
    assert_eq!(State::decode(&bytes).unwrap().0, expected);
}

#[test]
fn first_run_creates_four_empty_groups_and_round_trips_edits() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("未创建的目录");
    let (mut store, mut state) = Store::load(&root).unwrap();
    assert_eq!(state.catalog, Catalog::empty());
    assert_eq!(state.catalog.active().name, "常用");
    assert_eq!(state.opacity, 95);
    assert_eq!(state.theme, Theme::System);
    assert_eq!(state.hover, HoverEffect::Particles);
    let groups = &state.catalog.groups;
    assert_eq!(
        groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["常用", "办公", "开发", "收藏"]
    );
    assert!(
        groups
            .iter()
            .all(|g| g.slots.len() == 24 && g.slots.iter().all(Option::is_none))
    );
    assert_eq!(Store::load(&root).unwrap().1, state);
    assert!(!root.join(BACKUP).exists());

    state.catalog.save_group(None, "项目").unwrap();
    state
        .catalog
        .save(Some(23), "未挂载目录", r"Z:\离线\目录")
        .unwrap();
    state
        .catalog
        .save(Some(2), "网址", "https://example.invalid/")
        .unwrap();
    state.hover = HoverEffect::Fill;
    state.theme = Theme::Dark;
    state.opacity = 30;
    store.save(&state).unwrap();
    let (_, restored) = Store::load(&root).unwrap();
    assert_eq!(restored, state);
    assert_eq!(restored.catalog.active().name, "项目");
}

#[test]
fn reordered_categories_and_cross_category_edits_survive_restarts() {
    let dir = tempdir().unwrap();
    let (mut store, mut state) = Store::load(dir.path()).unwrap();
    let catalog = &mut state.catalog;
    let from = catalog.save(Some(7), "文件", r"C:\old.txt").unwrap();
    let office = catalog.neighbor(1);
    catalog.transfer(from, office, Some(14)).unwrap();
    catalog.current = office;
    catalog.reorder(office, from.group);
    catalog.save_group(Some(office), "工作").unwrap();
    catalog.save(Some(14), "已修改", r"C:\new.txt").unwrap();
    catalog.save(Some(4), "临时", r"C:\temp").unwrap();
    catalog.remove(4);
    store.save(&state).unwrap();

    let (mut store, mut restored) = Store::load(dir.path()).unwrap();
    let catalog = &mut restored.catalog;
    assert_eq!(catalog.groups[0].id, office);
    assert_eq!(catalog.active().name, "工作");
    assert_eq!(catalog.item(from), None);
    assert!(catalog.active().slots[4].is_none());
    let item = catalog.active().slots[14].clone().unwrap();
    assert_eq!(item.title, "已修改");
    assert_eq!(item.path, r"C:\new.txt");
    assert_eq!(catalog.remove_group(office), Some(0));
    store.save(&restored).unwrap();

    let (_, last) = Store::load(dir.path()).unwrap();
    assert!(last.catalog.group(office).is_none());
    assert_eq!(last.catalog.current, from.group);
    assert_eq!(last.catalog.active().slots[0], Some(item));
}

#[test]
fn version_one_without_theme_follows_system_until_explicitly_changed() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join(FILE);
    Store::load(root).unwrap();
    let mut document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["version"] = json!(1);
    document["state"].as_object_mut().unwrap().remove("theme");
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    let (mut store, mut state) = Store::load(root).unwrap();
    assert_eq!(state.theme, Theme::System);
    state.theme = Theme::Light;
    store.save(&state).unwrap();
    let json: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(json["state"]["theme"], "light");
    assert_eq!(Store::load(root).unwrap().1, state);
}

#[test]
fn legacy_entries_gain_options_and_statistics_without_losing_the_v1_backup() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join(FILE);
    let (_, mut initial) = Store::load(root).unwrap();
    let destination = initial
        .catalog
        .save(Some(23), "程序", r"C:\工具.exe")
        .unwrap();
    let mut fixture: Value = serde_json::from_slice(&initial.encode().unwrap()).unwrap();
    fixture["version"] = json!(1);
    let entry = fixture["state"]["catalog"]["groups"][0]["slots"][23]
        .as_object_mut()
        .unwrap();
    for key in ["options", "launches", "last_used"] {
        entry.remove(key);
    }
    let legacy = serde_json::to_vec(&fixture).unwrap();
    fs::write(&path, &legacy).unwrap();
    let (mut store, mut state) = Store::load(root).unwrap();
    assert_eq!(state, initial);
    assert_eq!(fs::read(&path).unwrap(), legacy);
    assert!(!root.join(LEGACY_BACKUP).exists());

    let options = Options {
        args: r#"--profile "测试 1""#.into(),
        work_dir: r"D:\资料".into(),
        icon: r"D:\图标.ico".into(),
        admin: true,
    };
    state
        .catalog
        .save_with(Some(23), "程序", r"C:\工具.exe", options.clone())
        .unwrap();
    let version = state.catalog.item(destination).unwrap().version;
    state.catalog.fit(DEFAULT, (3, 6));
    state.catalog.record_launch(version, 123);
    store.save(&state).unwrap();
    let upgraded = fs::read(&path).unwrap();
    let document: Value = serde_json::from_slice(&upgraded).unwrap();
    assert_eq!(document["version"], VERSION);
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), legacy);
    assert_eq!(fs::read(root.join(LEGACY_BACKUP)).unwrap(), legacy);
    let (mut store, mut restored) = Store::load(root).unwrap();
    assert_eq!(restored, state);
    restored.catalog.fit(DEFAULT, DEFAULT);
    assert!(restored.catalog.item(destination).is_none());
    let entry = restored.catalog.item(restored.catalog.slot(22)).unwrap();
    assert_eq!(entry.version, version);
    assert_eq!(entry.options, options);
    assert_eq!((entry.launches, entry.last_used), (1, 123));
    store.save(&restored).unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), upgraded);
    assert_eq!(fs::read(root.join(LEGACY_BACKUP)).unwrap(), legacy);
}

#[test]
fn legacy_upgrade_never_overwrites_an_unrelated_backup() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join(FILE);
    Store::load(root).unwrap();
    let mut document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document["version"] = json!(1);
    let legacy = serde_json::to_vec(&document).unwrap();
    fs::write(&path, &legacy).unwrap();
    let backup = root.join(LEGACY_BACKUP);
    fs::write(&backup, b"other").unwrap();
    let (mut store, mut state) = Store::load(root).unwrap();
    state.opacity = 72;
    assert!(store.save(&state).is_err());
    assert_eq!(fs::read(&path).unwrap(), legacy);
    assert_eq!(fs::read(&backup).unwrap(), b"other");
    // An interruption after writing the exact backup is safe to retry.
    fs::write(&backup, &legacy).unwrap();
    store.save(&state).unwrap();
    assert_eq!(Store::load(root).unwrap().1, state);
    fs::remove_file(path).unwrap();
    fs::remove_file(root.join(BACKUP)).unwrap();
    assert!(Store::load(root).is_err());
    assert_eq!(fs::read(backup).unwrap(), legacy);
}

fn assert_appended_columns(compact: &Catalog, wide: &Catalog) {
    let (cols, rows) = compact.shape();
    let (new_cols, new_rows) = wide.shape();
    assert_eq!(rows, new_rows);
    assert!(new_cols > cols);
    assert_eq!(compact.current, wide.current);
    assert_eq!(compact.groups.len(), wide.groups.len());
    for (old, new) in compact.groups.iter().zip(&wide.groups) {
        assert_eq!(old.id, new.id);
        for (a, b) in old
            .slots
            .chunks_exact(cols.into())
            .zip(new.slots.chunks_exact(new_cols.into()))
        {
            assert_eq!(a, &b[..usize::from(cols)]);
            assert!(b[usize::from(cols)..].iter().all(Option::is_none));
        }
    }
}

#[test]
fn narrow_layout_stays_compact_when_widened_after_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let (mut store, mut state) = Store::load(root).unwrap();
    let configured = (5, 6);
    state.catalog.fit(configured, configured);
    for group in 0..4 {
        state.catalog.current = state.catalog.groups[group].id;
        for index in 9..30 {
            state
                .catalog
                .save(
                    Some(index),
                    &format!("应用 {group}-{index}"),
                    &format!("demo-{group}-{index}.exe"),
                )
                .unwrap();
        }
    }
    let original = state.catalog.clone();
    state.catalog.fit(configured, (3, 6));
    assert!(state.catalog.groups.len() > original.groups.len());
    state.catalog.current = state.catalog.groups.last().unwrap().id;
    store.save(&state).unwrap();
    let (mut store, mut restored) = Store::load(root).unwrap();
    assert_eq!(restored, state);
    assert_eq!(restored.catalog.configured(), configured);
    assert_eq!(restored.catalog.shape(), (3, 6));
    restored.catalog.fit(configured, configured);
    assert_appended_columns(&state.catalog, &restored.catalog);
    assert_eq!(restored.catalog.items().count(), original.items().count());
    restored.catalog.fit(configured, (6, 8));
    restored
        .catalog
        .save(Some(47), "新位置", "item.exe")
        .unwrap();
    restored.catalog.fit(configured, (3, 8));
    store.save(&restored).unwrap();
    let (_, mut reopened) = Store::load(root).unwrap();
    reopened.catalog.fit(configured, (6, 8));
    assert_appended_columns(&restored.catalog, &reopened.catalog);
    assert!(
        reopened
            .catalog
            .items()
            .any(|entry| entry.title == "新位置")
    );
}

#[test]
fn collapsed_rows_stay_collapsed_after_restart_and_width_changes() {
    let dir = tempdir().unwrap();
    let (mut store, mut state) = Store::load(dir.path()).unwrap();
    for i in [0, 10, 15, 16, 23] {
        state
            .catalog
            .save(Some(i), &i.to_string(), &format!("{i}.exe"))
            .unwrap();
    }
    state.catalog.fit(DEFAULT, (4, 5));
    let compact = state.catalog.active().slots.clone();
    assert_eq!(compact[19].as_ref().unwrap().title, "23");
    state.catalog.fit(DEFAULT, (3, 5));
    store.save(&state).unwrap();
    let (_, mut restored) = Store::load(dir.path()).unwrap();
    restored.catalog.fit(DEFAULT, (4, 5));
    restored.catalog.fit(DEFAULT, DEFAULT);
    let slots = &restored.catalog.active().slots;
    for (i, name) in [(0, "0"), (5, "10"), (10, "15"), (12, "16"), (18, "23")] {
        assert_eq!(slots[i].as_ref().unwrap().title, name);
    }
    assert!(slots.iter().skip(3).step_by(4).all(Option::is_none));
    assert!(slots[20..].iter().all(Option::is_none));
}

#[test]
fn old_height_snapshot_validates_but_cannot_restore_a_removed_row() {
    let dir = tempdir().unwrap();
    let (mut store, mut state) = Store::load(dir.path()).unwrap();
    state.catalog.save(Some(23), "旧项目", "old.exe").unwrap();
    // Older versions put the overflowing last item in the first free cell.
    let catalog = &mut state.catalog;
    catalog.before_fit = Some(Box::new(catalog.clone()));
    catalog.shape = (4, 5);
    catalog.groups[0].slots.swap(0, 23);
    for group in &mut catalog.groups {
        group.slots.truncate(20);
    }
    store.save(&state).unwrap();
    let (_, mut loaded) = Store::load(dir.path()).unwrap();
    loaded.catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(
        loaded.catalog.active().slots[0].as_ref().unwrap().title,
        "旧项目"
    );
    assert!(
        loaded.catalog.active().slots[20..]
            .iter()
            .all(Option::is_none)
    );
    assert!(loaded.catalog.before_fit.is_none());
    state.catalog.groups[0].slots.swap(0, 1);
    assert!(state.encode().is_err());
}

#[test]
fn legacy_width_snapshot_cannot_restore_a_removed_column() {
    let dir = tempdir().unwrap();
    let (mut store, mut state) = Store::load(dir.path()).unwrap();
    state.catalog.save(Some(23), "旧项目", "old.exe").unwrap();
    let original = state.catalog.clone();
    state.catalog.remap_slots((3, 6), false);
    state.catalog.before_fit = Some(Box::new(original));
    store.save(&state).unwrap();
    let (_, mut loaded) = Store::load(dir.path()).unwrap();
    assert!(loaded.catalog.before_fit.is_none());
    loaded.catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(
        loaded.catalog.active().slots[0].as_ref().unwrap().title,
        "旧项目"
    );
    assert_appended_columns(&state.catalog, &loaded.catalog);
}

#[test]
fn corrupt_unsupported_or_inconsistent_files_are_never_replaced() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let (mut store, mut state) = Store::load(root).unwrap();
    state.tab_animation = TabAnimation::Indicator;
    state.tab_speed = TabSpeed::Normal;
    state.catalog.save(Some(0), "项目", "demo.exe").unwrap();
    let original = state.catalog.clone();
    state.catalog.remap_slots((3, 6), false);
    state.catalog.before_fit = Some(Box::new(original));
    store.save(&state).unwrap();
    let path = root.join(FILE);
    let backup = fs::read(root.join(BACKUP)).unwrap();
    let template: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let check = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        assert!(Store::load(root).is_err());
        assert!(State::import(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(root.join(BACKUP)).unwrap(), backup);
    };
    check(b"{");
    for (key, bad_value) in [
        ("/version", json!(4)),
        ("/state/opacity", json!(29)),
        ("/state/hover", json!("unknown")),
        ("/state/tab_animation", json!("unknown")),
        ("/state/tab_speed", json!("unknown")),
        ("/state/tab_speed", json!(0.75)),
        ("/state/theme", json!("unknown")),
        ("/state/catalog/shape/0", json!(0)),
        ("/state/catalog/configured/1", json!(21)),
        ("/state/catalog/next_id", json!(2)),
        ("/state/catalog/current", json!(99)),
        ("/state/catalog/groups/1/id", json!(1)),
        ("/state/catalog/groups/1/name", json!("常用")),
        ("/state/catalog/groups/1/slots", json!([])),
        ("/state/catalog/groups/0/slots/0/version", json!(1)),
        ("/state/catalog/groups/0/slots/0/path", json!("a\0b")),
        (
            "/state/catalog/groups/0/slots/0/options/args",
            json!("a\0b"),
        ),
        (
            "/state/catalog/groups/0/slots/0/options/icon",
            json!("a\0b"),
        ),
        (
            "/state/catalog/groups/0/slots/0/options/work_dir",
            json!("a\0b"),
        ),
        (
            "/state/catalog/before_fit/groups/0/slots/0/title",
            json!("不同"),
        ),
        (
            "/state/catalog/before_fit/before_fit",
            template["state"]["catalog"].clone(),
        ),
    ] {
        let mut changed = template.clone();
        *changed.pointer_mut(key).unwrap() = bad_value;
        check(&serde_json::to_vec(&changed).unwrap());
    }
    fs::remove_file(&path).unwrap();
    assert!(Store::load(root).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), backup);
}

#[test]
fn save_keeps_one_previous_revision_and_refuses_external_changes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join(FILE);
    let (mut store, mut state) = Store::load(root).unwrap();
    let original = fs::read(&path).unwrap();
    state.opacity = 70;
    store.save(&state).unwrap();
    let edited = fs::read(&path).unwrap();
    store.save(&state).unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), original);
    state.opacity = 80;
    store.save(&state).unwrap();
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), edited);
    fs::write(&path, b"external edit").unwrap();
    assert!(store.save(&state).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external edit");
    assert_eq!(fs::read(root.join(BACKUP)).unwrap(), edited);
}

#[test]
fn concurrent_writers_cannot_both_commit_the_same_revision() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let (a, first) = Store::load(root).unwrap();
    let (b, second) = Store::load(root).unwrap();
    let ready = std::sync::Barrier::new(2);
    let write = |mut store: Store, mut state: State, opacity| {
        state.opacity = opacity;
        ready.wait();
        store.save(&state).ok().map(|_| state)
    };
    let (a, b) = std::thread::scope(|scope| {
        let t = scope.spawn(|| write(a, first, 61));
        let b = write(b, second, 79);
        (t.join().unwrap(), b)
    });
    assert_ne!(a.is_some(), b.is_some());
    assert_eq!(Store::load(root).unwrap().1, a.or(b).unwrap());
}

#[test]
fn omitted_logos_and_invalid_edits_cannot_replace_a_good_file() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let (mut store, mut state) = Store::load(root).unwrap();
    state.catalog = Catalog::sample();
    store.save(&state).unwrap();
    let raw = fs::read_to_string(root.join(FILE)).unwrap();
    assert!(!raw.contains("\"logo\""));
    assert!(!raw.contains("<svg"));
    let (_, mut plain) = Store::load(root).unwrap();
    assert!(
        plain
            .catalog
            .active()
            .slots
            .iter()
            .flatten()
            .all(|item| item.logo.is_none())
    );
    let title = "🔎".repeat(256);
    let path = "x".repeat(32767);
    plain.catalog.save(Some(0), &title, &path).unwrap();
    store.save(&plain).unwrap();
    let saved = plain.clone();
    plain.catalog.save(Some(0), &title, &(path + "x")).unwrap();
    assert!(store.save(&plain).is_err());
    plain
        .catalog
        .save(Some(0), &(title + "x"), "ok.exe")
        .unwrap();
    assert!(store.save(&plain).is_err());
    assert_eq!(Store::load(root).unwrap().1, saved);
}

#[test]
fn v2_defaults_and_transfer_preserve_previous_files() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = Store::load(dir.path()).unwrap();
    drop(store);
    let mut v2 = serde_json::from_slice::<serde_json::Value>(&state.encode().unwrap()).unwrap();
    v2["version"] = json!(2);
    for k in ["activation", "favicons"] {
        v2["state"].as_object_mut().unwrap().remove(k);
    }
    let bytes = serde_json::to_vec(&v2).unwrap();
    fs::write(dir.path().join(FILE), &bytes).unwrap();
    let (mut store, mut upgraded) = Store::load(dir.path()).unwrap();
    assert_eq!(state, upgraded);
    upgraded.activation.edge_enabled = true;
    upgraded.favicons = true;
    upgraded.catalog.save(Some(4), "测试", r"C:\a.exe").unwrap();
    store.save(&upgraded).unwrap();
    assert_eq!(fs::read(dir.path().join(V2_BACKUP)).unwrap(), bytes);
    let path = dir.path().join("导出.json");
    upgraded.export(&path).unwrap();
    assert_eq!(State::import(&path).unwrap(), upgraded);
    assert!(state.export(&dir.path().join(FILE)).is_err());
    assert!(state.export(&dir.path().join("SETTINGS.JSON")).is_err());
    fs::write(&path, b"broken").unwrap();
    assert!(State::import(&path).is_err());
    assert_eq!(Store::load(dir.path()).unwrap().1, upgraded);
}

#[test]
fn export_keeps_existing_working_files_intact_regardless_of_case() {
    let dir = tempfile::tempdir().unwrap();
    let (_, state) = Store::load(dir.path()).unwrap();
    for file in [
        "Updates.JSON",
        "Launcher.JSON",
        "launcher-settings-rollback.json",
        "launcher-rust.JSON",
        "settings.json",
        "clipboard-rust.json",
        "gestures-rust.json",
        "screen-lock-rust.json",
    ] {
        let path = dir.path().join(file);
        let original = br#"{"version":1,"auto_check":false}"#;
        fs::write(&path, original).unwrap();
        assert!(state.export(&path).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn legacy_startup_switch_is_ignored_and_not_exported() {
    let dir = tempfile::tempdir().unwrap();
    let (_, state) = Store::load(dir.path()).unwrap();
    let mut doc: Value = serde_json::from_slice(&state.encode().unwrap()).unwrap();
    for legacy in [false, true] {
        doc["state"]["activation"]["start_hidden"] = json!(legacy);
        let (loaded, _) = State::decode(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(loaded, state);
        let saved: Value = serde_json::from_slice(&loaded.encode().unwrap()).unwrap();
        assert!(saved["state"]["activation"].get("start_hidden").is_none());
    }
}
