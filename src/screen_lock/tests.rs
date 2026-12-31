use super::*;
use std::fs;

#[test]
fn first_use_is_disabled_without_creating_files() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("data");
    let (mut store, config) = Store::load(&dir).unwrap();
    assert!(!config.enabled && !config.paused && !config.requires_password());
    assert_eq!(config.hotkey, "Alt+L");
    assert!(!config.verify("").unwrap());
    store.save(&config).unwrap();
    assert!(!dir.exists());
}

#[test]
fn unlock_hint_tracks_password_mode_and_custom_shortcuts() {
    assert_eq!(unlock_hint("Ctrl+Alt+L", false), "按回车或 Ctrl+Alt+L 解锁");
    assert_eq!(unlock_hint("Ctrl+Alt+L", true), "输入密码后按回车解锁");
}

#[test]
fn legacy_password_settings_keep_their_verifier_across_display_edits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join(FILE);
    let legacy = serde_json::json!({
        "version": 1,
        "config": {
            "enabled": true, "paused": true, "hotkey": "Ctrl+Alt+L",
            "unlock": {"method": "password", "salt": vec![3u8; 16], "verifier": vec![7u8; 32]}
        }
    });
    let bytes = serde_json::to_vec(&legacy).unwrap();
    fs::write(&path, &bytes).unwrap();
    let (mut store, mut config) = Store::load(dir).unwrap();
    assert!(config.requires_password());
    assert_eq!(config.display.text, "");
    assert_eq!(config.display.style, TextStyle::Regular);
    assert_eq!(config.display.size, 16);
    assert_eq!(config.display.color, TextColor::White);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    config.display = Display {
        blackout: false,
        text: "稍后回来 ☕".into(),
        style: TextStyle::BoldItalic,
        size: 32,
        color: TextColor::Mint,
    };
    store.save(&config).unwrap();
    assert_eq!(fs::read(dir.join(BACKUP)).unwrap(), bytes);
    let (mut store, mut loaded) = Store::load(dir).unwrap();
    assert!(loaded == config);
    loaded.display = Display::default();
    store.save(&loaded).unwrap();
    let restored: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(restored, legacy);
}

#[test]
fn blackout_round_trip_preserves_existing_v1_text_and_unlock_preferences() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, mut config) = Store::load(dir).unwrap();
    config.enabled = true;
    config.hotkey = "Alt+K".into();
    config.display.text = "稍后回来".into();
    config.display.size = 50;
    store.save(&config).unwrap();
    let old = fs::read(dir.join(FILE)).unwrap();
    assert!(!String::from_utf8_lossy(&old).contains("blackout"));
    let (mut store, mut saved) = Store::load(dir).unwrap();
    assert!(!saved.display.blackout);
    saved.display.blackout = true;
    store.save(&saved).unwrap();
    let (mut store, mut loaded) = Store::load(dir).unwrap();
    assert!(loaded.display.blackout);
    loaded.display.blackout = false;
    assert!(loaded == config);
    store.save(&loaded).unwrap();
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), old);
}

#[test]
fn display_accepts_single_line_unicode_and_rejects_invalid_saves() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, mut config) = Store::load(dir).unwrap();
    config.display.text = "🔒".repeat(MAX_TEXT);
    for size in [MIN_SIZE, MAX_SIZE] {
        config.display.size = size;
        store.save(&config).unwrap();
        assert_eq!(Store::load(dir).unwrap().1.display, config.display);
    }
    let original = fs::read(dir.join(FILE)).unwrap();
    config.display.text.push('a');
    assert!(store.save(&config).is_err());
    for control in ["\r", "\n", "\0", "\t", "\u{85}", "\u{2028}", "\u{2029}"] {
        config.display.text = format!("前{control}后");
        assert!(store.save(&config).is_err());
    }
    config.display.text.clear();
    for size in [MIN_SIZE - 1, MAX_SIZE + 1] {
        config.display.size = size;
        assert!(store.save(&config).is_err());
    }
    assert_eq!(fs::read(dir.join(FILE)).unwrap(), original);
}

#[test]
fn display_flags_and_enum_names_round_trip() {
    for (style, bold, italic) in [
        (TextStyle::Regular, false, false),
        (TextStyle::Bold, true, false),
        (TextStyle::Italic, false, true),
        (TextStyle::BoldItalic, true, true),
    ] {
        assert_eq!(style.bold(), bold);
        assert_eq!(style.italic(), italic);
        for color in [
            TextColor::White,
            TextColor::Blue,
            TextColor::Mint,
            TextColor::Gold,
            TextColor::Pink,
        ] {
            let display = Display {
                style,
                color,
                ..Display::default()
            };
            let bytes = serde_json::to_vec(&display).unwrap();
            assert_eq!(serde_json::from_slice::<Display>(&bytes).unwrap(), display);
        }
    }
}

#[test]
fn only_accepts_input_the_curtain_can_type() {
    assert!(valid_password("0"));
    assert!(valid_password(&"aZ19".repeat(32)));
    for password in ["", "中文", " hello", "a+b", &"0".repeat(129)] {
        assert!(!valid_password(password));
    }
    for key in ["L", "Ctrl+F", "bad hotkey", "Alt+L\n"] {
        let config = Config {
            hotkey: key.to_owned(),
            ..Config::default()
        };
        assert!(config.validate().is_err());
    }
}

#[test]
fn v1_verifier_matches_pbkdf2_sha256() {
    // Synthetic reference calculated with .NET Rfc2898DeriveBytes.Pbkdf2.
    let salt = std::array::from_fn(|i| i as u8);
    let expected = [
        104, 152, 187, 206, 170, 114, 32, 195, 118, 172, 205, 97, 72, 142, 114, 174, 85, 98, 46,
        221, 177, 162, 192, 172, 113, 143, 82, 221, 40, 1, 174, 202,
    ];
    assert_eq!(*lock_password::derive("Test123", &salt).unwrap(), expected);
}

#[test]
fn password_round_trips_without_plaintext_and_invalid_edits_preserve_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, mut config) = Store::load(dir).unwrap();
    config.enabled = true;
    config.hotkey = "Ctrl+Alt+L".into();
    config.set_password(Some("Sample127")).unwrap();
    store.save(&config).unwrap();
    let bytes = fs::read_to_string(dir.join(FILE)).unwrap();
    assert!(!bytes.contains("Sample127"));
    let (mut store, mut loaded) = Store::load(dir).unwrap();
    assert!(config == loaded && loaded.requires_password());
    assert!(loaded.set_password(Some("")).is_err());
    assert!(loaded.verify("Sample127").unwrap());
    assert!(!loaded.verify("sample127").unwrap());
    loaded.set_password(Some("Sample127")).unwrap();
    assert!(config != loaded);
    loaded.set_password(None).unwrap();
    store.save(&loaded).unwrap();
    assert!(!Store::load(dir).unwrap().1.requires_password());
}

#[test]
fn rotation_and_concurrent_writes_preserve_previous_revisions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut store, mut config) = Store::load(dir).unwrap();
    let mut stale = store.clone();
    config.enabled = true;
    store.save(&config).unwrap();
    let original = fs::read(dir.join(FILE)).unwrap();
    assert_eq!(stale.save(&config), Err(CONFLICT));
    let mut stale = store.clone();
    config.paused = true;
    store.save(&config).unwrap();
    assert_eq!(stale.save(&config), Err(CONFLICT));
    assert_eq!(fs::read(dir.join(BACKUP)).unwrap(), original);
    assert!(Store::load(dir).unwrap().1 == config);
    fs::remove_file(dir.join(FILE)).unwrap();
    assert!(Store::load(dir).is_err());
    assert!(store.save(&config).is_err());
    assert_eq!(fs::read(dir.join(BACKUP)).unwrap(), original);
}

#[test]
fn malformed_or_incomplete_configuration_cannot_override_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (mut stale, mut config) = Store::load(dir).unwrap();
    config.enabled = true;
    let mut doc = serde_json::json!({"version": 1, "config": config});
    let mut cases = vec![vec![b'{'], vec![b' '; MAX_BYTES + 1]];
    doc["version"] = 2.into();
    cases.push(serde_json::to_vec(&doc).unwrap());
    doc["version"] = 1.into();
    for (field, value) in [
        ("blackout", serde_json::json!("yes")),
        ("text", serde_json::json!("前\n后")),
        ("size", serde_json::json!(73)),
        ("color", serde_json::json!("orange")),
        ("style", serde_json::json!("underline")),
        ("unknown", serde_json::json!(true)),
    ] {
        doc["config"]["display"] = serde_json::json!(Display::default());
        doc["config"]["display"][field] = value;
        cases.push(serde_json::to_vec(&doc).unwrap());
    }
    doc["config"].as_object_mut().unwrap().remove("display");
    doc["config"]["unlock"] = serde_json::json!({"method": "password", "salt":[1]});
    cases.push(serde_json::to_vec(&doc).unwrap());
    doc["config"]["unlock"] = serde_json::json!({"method":"shortcut", "verifier":[]});
    cases.push(serde_json::to_vec(&doc).unwrap());
    doc["config"].as_object_mut().unwrap().remove("unlock");
    cases.push(serde_json::to_vec(&doc).unwrap());
    for bytes in cases {
        fs::write(dir.join(FILE), &bytes).unwrap();
        assert!(Store::load(dir).is_err());
        assert!(stale.save(&config).is_err());
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), bytes);
    }
}
