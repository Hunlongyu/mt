use super::*;

#[test]
fn custom_values_are_checked_before_saving_or_dispatching() {
    assert!(Rule::new("26", Action::Open, "").is_err());
    assert!(Rule::new("26", Action::Shortcut, "").is_err());
    let r = Rule::with_value("842", Action::Shortcut, "Code.exe", "ctrl+shift+t").unwrap();
    assert_eq!(r.label(), "Ctrl+Shift+T");
    assert_eq!(r.process, "code.exe");
    let mut c = Config::default();
    c.rules.push(r);
    assert!(c.validate().is_ok());
    c.rules.last_mut().unwrap().value = "Ctrl+".into();
    assert!(c.validate().is_err());
    #[cfg(windows)]
    {
        for valid in [
            r"C:\My Files\a.txt",
            r"C:\tools",
            r"C:\浏览器\app.exe",
            "https://example.org/a?q=1",
        ] {
            assert!(
                Rule::with_value("48", Action::Open, "", valid).is_ok(),
                "{valid}"
            );
        }
        for invalid in [
            "relative.txt",
            "javascript:alert(1)",
            "file:///tmp",
            "https://",
            "C:\\dir\0file",
        ] {
            assert!(
                Rule::with_value("48", Action::Open, "", invalid).is_err(),
                "{invalid}"
            );
        }
    }
}

#[test]
fn strict_actions_and_dpi_do_not_change_legacy_refresh() {
    let mut config = Config::default();
    assert_eq!(config.effective_threshold(1.5), 30);
    config.dpi_aware = false;
    assert_eq!(config.effective_threshold(2.), 20);
    let short = [Point { x: 0, y: 0 }, Point { x: 18, y: 18 }];
    assert_eq!(config.analyze(&short, "").path, None);
    config.strict = false;
    assert_eq!(config.identify(&short, "").unwrap().action, Action::Delete);
    config.strict = true;
    let points = [
        Point { x: 0, y: 0 },
        Point { x: 100, y: 145 },
        Point { x: 190, y: 40 },
    ];
    assert_eq!(
        config.identify_at(&points, "", 40).unwrap().action,
        Action::Refresh
    );
    assert!(config.analyze(&points, "").score >= 82);
}

#[test]
fn refreshing_and_deleting_are_distinct_in_the_shipped_rules() {
    let config = Config::default();
    assert!(!config.enabled);
    assert_eq!(config.rules.len(), 13);
    assert!(config.validate().is_ok());
    let identify = |xy: &[(i32, i32)]| {
        let points: Vec<_> = xy.iter().map(|&(x, y)| Point { x, y }).collect();
        config.identify(&points, "msedge.exe").map(|r| r.action)
    };
    assert_eq!(identify(&[(0, 0), (140, 140)]), Some(Action::Delete));
    assert_eq!(identify(&[(0, 0), (140, 140), (158, 122)]), None);
    assert_eq!(
        identify(&[(0, 0), (140, 140), (270, 0)]),
        Some(Action::Refresh)
    );
    assert_eq!(
        identify(&[(0, 0), (35, 200), (70, 0)]),
        Some(Action::Refresh)
    );
    assert_ne!(identify(&[(0, 0), (0, 190), (4, 0)]), Some(Action::Refresh));
    assert_eq!(arrows("39"), "↘↗");
}

#[test]
fn incomplete_refresh_never_sends_delete_even_without_refresh_or_strict_mode() {
    let start = Point { x: 0, y: 0 };
    let tip = Point { x: 140, y: 140 };
    let jitter = Point { x: 142, y: 138 };
    let reversal = Point { x: 149, y: 131 };
    for strict in [false, true] {
        for refresh in [false, true] {
            for delete in [
                Rule::new("3", Action::Delete, "").unwrap(),
                Rule::with_value("3", Action::Shortcut, "", "Shift+Delete").unwrap(),
            ] {
                let mut config = Config {
                    strict,
                    rules: vec![delete],
                    ..Config::default()
                };
                if refresh {
                    config
                        .rules
                        .push(Rule::new("39", Action::Refresh, "").unwrap());
                }
                let matcher = Matcher::new(config.clone());
                let partial = [start, tip, reversal];
                let (analysis, action) = config.analyze_at(&partial, "test.exe", 20);
                assert!(action.is_none() && analysis.path.is_none());
                assert_eq!(analysis.reason, "右上回折未完成");
                assert!(matcher.identify_at(&partial, "test.exe", 20).is_none());
                for path in [&[start, tip][..], &[start, tip, jitter]] {
                    assert_eq!(config.identify(path, "test.exe"), config.rules.first());
                    assert_eq!(
                        matcher.identify_at(path, "test.exe", 20),
                        config.rules.first()
                    );
                }
            }
        }
    }
}

#[test]
fn live_index_keeps_program_overrides_and_does_not_share_other_program_rules() {
    let mut config = Config::default();
    let path = [Point { x: 1, y: 1 }, Point { x: 120, y: 120 }];
    for i in 0..62 {
        config.rules.insert(
            0,
            Rule::new("3", Action::NoOp, &format!("app{i}.exe")).unwrap(),
        );
    }
    config.validate().unwrap();
    let matcher = Matcher::new(config.clone());
    for name in ["app0.exe", "app61.exe", "other.exe", "chrome.exe"] {
        assert_eq!(matcher.permits(name, false), config.permits(name, false));
        assert_eq!(
            matcher.identify_at(&path, name, 20),
            config.identify(&path, name)
        );
    }
    assert_eq!(
        matcher.identify_at(&path, "app61.exe", 20).unwrap().action,
        Action::NoOp
    );
    assert_eq!(
        matcher.identify_at(&path, "other.exe", 20).unwrap().action,
        Action::Delete
    );
    config.rules.retain(|r| !r.process.is_empty());
    let matcher = Matcher::new(config);
    assert!(!matcher.permits("other.exe", false));
    assert!(matcher.permits("app0.exe", false));
}

#[test]
fn per_program_overrides_shadow_the_same_global_direction() {
    let mut config = Config::default();
    let path = [
        Point { x: 0, y: 0 },
        Point { x: 0, y: 100 },
        Point { x: 110, y: 100 },
    ];
    assert_eq!(
        config.identify(&path, "Chrome.EXE").unwrap().action,
        Action::CloseTab
    );
    assert_eq!(
        config.identify(&path, "other.exe").unwrap().action,
        Action::CloseWindow
    );
    config
        .rules
        .insert(0, Rule::new("226", Action::NoOp, " Test.exe ").unwrap());
    assert!(config.validate().is_ok());
    assert_eq!(
        config.identify(&path, "test.exe").unwrap().action,
        Action::NoOp
    );
    config
        .rules
        .push(Rule::new("26", Action::Refresh, "TEST.EXE").unwrap());
    assert!(config.validate().is_err());
    assert!(Rule::new("35", Action::Refresh, "").is_err());
    assert!(Rule::new("3", Action::Refresh, r"C:\test.exe").is_err());
}

#[test]
fn exclusion_and_fullscreen_take_precedence() {
    let mut config = Config::default();
    assert!(!config.permits("app.exe", true));
    config.allowed = process_list("App.exe，b.exe; B.EXE").unwrap();
    config.excluded = process_list("B.exe").unwrap();
    assert_eq!(config.allowed.len(), 2);
    assert!(config.permits("App.exe", false));
    assert!(!config.permits("b.exe", false));
    assert!(!config.permits("other.exe", false));
    config.timeout_ms = 1;
    assert!(config.validate().is_err());
    config.timeout_ms = 0;
    assert!(config.validate().is_ok());
}

#[test]
fn tap_timeout_drag_and_overflow_preserve_release_semantics() {
    let start = Instant::now();
    let mut tap = Stroke::begin(Point { x: 0, y: 0 }, start);
    tap.sample(Point { x: 2, y: 2 }, start, 1000);
    tap.expire(start + Duration::from_secs(1), 1000);
    assert_eq!(tap.outcome(), Outcome::Click);
    tap.cancel();
    assert_eq!(tap.outcome(), Outcome::Cancelled);
    let mut drag = Stroke::begin(Point { x: 0, y: 0 }, start);
    drag.sample(Point { x: 5, y: 0 }, start, 1000);
    assert_eq!(drag.outcome(), Outcome::Stroke);
    drag.sample(Point { x: 90, y: 0 }, start + Duration::from_secs(1), 1000);
    assert_eq!(drag.outcome(), Outcome::Cancelled);
    let mut overflow = Stroke::begin(Point { x: 0, y: 0 }, start);
    for i in 1..=MAX_SAMPLES {
        overflow.sample(
            Point {
                x: (i * 2) as i32,
                y: 0,
            },
            start,
            0,
        );
    }
    assert_eq!(overflow.points.len(), MAX_SAMPLES);
    assert_eq!(overflow.outcome(), Outcome::Cancelled);
}
