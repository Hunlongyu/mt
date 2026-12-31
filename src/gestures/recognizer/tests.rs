use super::*;

const BINDINGS: [&str; 15] = [
    "1", "2", "3", "4", "6", "7", "8", "9", "26", "39", "86", "28", "29", "62", "626",
];

fn point(x: f64, y: f64) -> Point {
    Point {
        x: x.round() as i32,
        y: y.round() as i32,
    }
}

fn stroke<const N: usize>(pairs: [(i32, i32); N]) -> [Point; N] {
    pairs.map(|(x, y)| Point { x, y })
}

fn sampled_v(degrees: f64, height: f64, noise: f64) -> Vec<Point> {
    let width = height / degrees.to_radians().tan();
    (0..=90)
        .map(|i| {
            let t = i as f64 / 45.0;
            point(
                width * t + noise * ((i % 45) as f64 * 2.3).sin(),
                height * (1.0 - (1.0 - t).abs()),
            )
        })
        .collect()
}

#[test]
fn historical_refresh_regression() {
    // Physical samples retained in the older MT regression suite.
    let path = stroke([
        (2546, 357),
        (2551, 375),
        (2562, 399),
        (2569, 419),
        (2575, 430),
        (2579, 442),
        (2585, 453),
        (2593, 472),
        (2607, 498),
        (2617, 514),
        (2623, 525),
        (2629, 536),
        (2637, 551),
        (2645, 562),
        (2654, 574),
        (2667, 591),
        (2676, 601),
        (2684, 612),
        (2692, 621),
        (2694, 605),
        (2697, 590),
        (2703, 558),
        (2709, 529),
        (2712, 517),
        (2717, 495),
        (2721, 479),
        (2727, 460),
        (2734, 436),
        (2738, 422),
        (2743, 404),
        (2745, 392),
        (2750, 372),
        (2754, 360),
        (2758, 345),
        (2762, 329),
        (2765, 317),
    ]);
    for scale in [0.7, 1.0, 1.5, 3.0] {
        let translated = path.map(|p| {
            point(
                f64::from(p.x) * scale - 10_000.0,
                f64::from(p.y) * scale + 7000.0,
            )
        });
        assert_eq!(recognize(&translated, 20, BINDINGS), Some("39"));
    }
    assert_eq!(recognize(&path, 20, BINDINGS), Some("39"));
    assert_eq!(record_path(&path, 20).as_deref(), Some("39"));
    let result = analyze(&path, 20, BINDINGS.into_iter());
    assert_eq!(result.path.as_deref(), Some("39"));
    assert!((82..=100).contains(&result.score));
}

#[test]
fn refresh_accepts_steep_noisy_arms_and_rounded_bottoms() {
    for angle in (30..=80).step_by(5) {
        for noise in [0.0, 2.0] {
            for height in [160.0, 200.0] {
                let path = sampled_v(angle as f64, height, noise);
                assert_eq!(record_path(&path, 20).as_deref(), Some("39"));
                assert_eq!(
                    recognize(&path, 20, BINDINGS),
                    Some("39"),
                    "{angle}° {noise} {height}"
                );
            }
        }
    }
    let rounded = stroke([
        (0, 0),
        (35, 55),
        (70, 110),
        (100, 150),
        (111, 159),
        (120, 162),
        (130, 160),
        (140, 152),
        (165, 100),
        (195, 30),
        (210, -10),
    ]);
    assert_eq!(recognize(&rounded, 20, BINDINGS), Some("39"));
    assert_eq!(record_path(&rounded, 20).as_deref(), Some("39"));
    let flat = stroke([(0, 0), (80, 140), (180, 140), (260, 0)]);
    assert_eq!(recognize(&flat, 20, BINDINGS), None);
    assert_eq!(recognize(&flat, 20, ["39", "369"]), Some("369"));
    assert_eq!(record_path(&flat, 20).as_deref(), Some("369"));
}

#[test]
fn mirrored_rotated_and_retraced_paths_do_not_refresh() {
    let keys = [
        "39", "17", "93", "71", "31", "97", "13", "79", "28", "82", "46", "64",
    ];
    for (orientation, &key) in keys[..8].iter().enumerate() {
        for angle in (30..=80).step_by(5) {
            let mut path = sampled_v(angle as f64, 200.0, 2.0);
            for Point { x, y } in &mut path {
                if orientation & 1 != 0 {
                    *x = -*x;
                }
                if orientation & 2 != 0 {
                    *y = -*y;
                }
                if orientation & 4 != 0 {
                    std::mem::swap(x, y);
                }
            }
            assert_eq!(
                recognize(&path, 20, keys),
                Some(key),
                "{orientation} {angle}°"
            );
        }
    }
    for (turn, end, key) in [
        ((10, 100), (20, 0), "28"),
        ((0, 200), (140, 60), "29"),
        ((10, 200), (150, 60), "29"),
        ((0, 120), (160, 113), "26"),
        ((0, 50), (60, 50), "26"),
    ] {
        assert_eq!(
            recognize(&stroke([(0, 0), turn, end]), 20, BINDINGS),
            Some(key)
        );
    }
}

#[test]
fn narrowing_a_v_loses_confidence_gradually() {
    let mut previous = None;
    for width in 24..=56 {
        let x = width as f64 / 2.0;
        let value = score(&[Vector(x, 100.0), Vector(x, -100.0)], b"39", 20.0);
        if let Some(last) = previous {
            assert!(f64::abs(value - last) <= 3.0, "width {width}");
        }
        previous = Some(value);
    }
}

#[test]
fn unfinished_refresh_does_not_execute_delete() {
    let path = sampled_v(45.0, 160.0, 0.0);
    assert_eq!(recognize(&path[..46], 20, BINDINGS), Some("3"));
    assert_eq!(recognize(&path[..51], 20, BINDINGS), None);
    let partial = stroke([(0, 0), (140, 140), (158, 122)]);
    assert_eq!(recognize(&partial, 20, BINDINGS), None);
    assert_eq!(recognize(&partial, 20, ["3"]), Some("3"));
    for distance in [140, 1000] {
        let short = stroke([(0, 0), (distance, distance), (distance + 9, distance - 9)]);
        assert_eq!(recognize(&short, 20, ["3", "39"]), None);
        assert_eq!(recognize(&short, 20, ["3"]), Some("3"));
        assert_eq!(record_path(&short, 20), None);
        assert!(!precise_match(&short, 20, "3", 100));
        let result = analyze(&short, 20, ["3", "39"].into_iter());
        assert!(result.path.is_none());
        assert!(result.reason.contains("回折"));
        let jitter = stroke([(0, 0), (distance, distance), (distance + 2, distance - 2)]);
        assert_eq!(recognize(&jitter, 20, ["3", "39"]), Some("3"));
        assert!(precise_match(&jitter, 20, "3", 100));
    }
    let shallow = stroke([(0, 0), (0, 1000), (15, 1015)]);
    assert_eq!(recognize(&shallow, 20, ["2", "23"]), None);
}

#[test]
fn recording_accepts_new_paths_and_rejects_incomplete_or_oversized_input() {
    let path = stroke([(20, 90), (120, 90), (120, 0), (270, 0), (270, 140)]);
    let key = record_path(&path, 20).unwrap();
    assert_eq!(key, "6862");
    assert_eq!(recognize(&path, 20, [&*key]), Some("6862"));
    assert_eq!(
        record_path(&stroke([(0, 0), (0, 200), (25, 200)]), 20),
        None
    );
    assert_eq!(record_path(&[], 20), None);
    assert_eq!(record_path(&stroke([(7, 7), (7, 7)]), 20), None);
    let long: Vec<_> = (0..=16)
        .map(|i| Point {
            x: i * 80,
            y: (i % 2) * 80,
        })
        .collect();
    assert!(record_path(&long, 20).is_none());
    let line = stroke([(0, 0), (300, 0)]);
    assert_eq!(recognize(&line, 400, BINDINGS), None);
    assert_eq!(record_path(&line, 400), None);
    assert!(!precise_match(&line, 400, "6", 100));
    assert_eq!(record_path(&line, 300).as_deref(), Some("6"));
}

#[test]
fn analysis_distinguishes_unconfigured_short_ambiguous_and_unfinished_strokes() {
    let inspect = |path: &[Point]| analyze(path, 20, BINDINGS.into_iter());
    let short = inspect(&stroke([(0, 0), (5, 0)]));
    assert!(short.path.is_none() && short.reason.contains("太短"));
    let ambiguous = inspect(&stroke([(0, 0), (185, 77)]));
    assert!(ambiguous.path.is_none() && ambiguous.reason.contains("接近"));
    assert!((82..=100).contains(&ambiguous.score));
    let unfinished = inspect(&stroke([(0, 0), (0, 200), (30, 200)]));
    assert!(unfinished.path.is_none() && unfinished.reason.contains("转折"));
    let line = stroke([(0, 0), (110, 0)]);
    let empty = analyze(&line, 20, std::iter::empty());
    assert!(empty.path.is_none() && empty.reason.contains("没有适用"));
    let weak = analyze(&line, 20, ["4"].into_iter());
    assert!(weak.path.is_none() && weak.reason.contains("不足"));
    let matched = analyze(&line, 20, ["6", "6", "3"].into_iter());
    assert_eq!(matched.path.as_deref(), Some("6"));
    assert_eq!(matched.score, 100);
}

#[test]
fn similar_paths_warn_on_prefixes_and_adjacent_sectors() {
    for (a, b) in [
        ("3", "39"),
        ("26", "26"),
        ("26", "29"),
        ("6", "9"),
        ("39", "28"),
    ] {
        assert!(similar_paths(a, b) && similar_paths(b, a));
    }
    for (a, b) in [
        ("", "6"),
        ("5", "6"),
        ("6", "4"),
        ("26", "86"),
        ("39", "17"),
        ("26", "39"),
    ] {
        assert!(!similar_paths(a, b) && !similar_paths(b, a));
    }
}

#[test]
fn destructive_actions_require_deliberate_straight_legs_and_no_extra_hook() {
    let diagonal = stroke([(0, 0), (44, 45), (92, 93), (131, 130)]);
    assert!(precise_match(&diagonal, 20, "3", 99));
    assert!(!precise_match(&diagonal, 20, "3", 90));
    assert!(!precise_match(&diagonal, 20, "6", 100));
    assert!(!precise_match(&stroke([(0, 0), (15, 15)]), 20, "3", 100));
    assert!(!precise_match(
        &stroke([(0, 0), (100, 100), (118, 82)]),
        20,
        "3",
        100
    ));
    let corner = stroke([(0, 0), (1, 95), (110, 98)]);
    assert!(precise_match(&corner, 20, "26", 98));
    assert!(!precise_match(
        &stroke([(0, 0), (0, 200), (30, 200)]),
        20,
        "26",
        100
    ));
    assert!(!precise_match(
        &stroke([(0, 0), (0, 100), (100, 100), (100, 115)]),
        20,
        "26",
        99
    ));
    assert!(!precise_match(
        &stroke([(0, 0), (0, 100), (100, 132)]),
        20,
        "26",
        96
    ));
    assert!(!precise_match(&sampled_v(45.0, 160.0, 0.0), 20, "3", 100));
}

#[test]
fn wait_only_for_a_plausible_continuation() {
    for (height, tail, expected) in [
        (200, 0, Some("2")),
        (200, 19, Some("2")),
        (200, 20, None),
        (200, 39, None),
        (200, 40, Some("26")),
        (1000, 60, None),
        (1000, 120, Some("26")),
        (1000, -60, Some("2")),
    ] {
        let path = stroke([(0, 0), (0, height), (tail, height)]);
        assert_eq!(
            recognize(&path, 20, ["2", "26"]),
            expected,
            "{height} {tail}"
        );
    }
    let path = stroke([(0, 0), (0, 1000), (60, 1000)]);
    assert_eq!(recognize(&path, 20, ["2"]), Some("2"));
}

#[test]
fn ambiguous_wrong_and_short_strokes_are_rejected() {
    let keys = ["6", "3"];
    assert_eq!(recognize(&stroke([(0, 0), (185, 77)]), 20, keys), None);
    assert_eq!(recognize(&stroke([(0, 0), (193, 52)]), 20, keys), Some("6"));
    assert_eq!(recognize(&stroke([(0, 0), (-100, 0)]), 20, keys), None);
    assert_eq!(recognize(&stroke([(0, 0), (9, 0)]), 20, keys), None);
    assert_eq!(recognize(&stroke([(0, 0), (9, 0)]), 5, keys), Some("6"));
    assert_eq!(
        recognize(
            &stroke([(0, 0), (100, 0)]),
            20,
            ["6", "6", "66", "5", "", "hello", "↗"]
        ),
        Some("6")
    );
}

#[test]
fn varied_directions_distances_and_sampling_rates() {
    for key in BINDINGS.into_iter().take(11).chain(["626"]) {
        for variant in 0..24 {
            let mut points = vec![point(0.0, 0.0)];
            let (mut x, mut y) = (0.0, 0.0);
            for (arm, digit) in key.bytes().enumerate() {
                let sector = DIRECTIONS.iter().position(|&d| d == digit).unwrap();
                let angle = (45.0 * sector as f64 + ((variant * 7 + arm * 11) % 25) as f64 - 12.0)
                    .to_radians();
                let length = 120.0 + ((variant * 13 + arm * 47) % 125) as f64;
                let count = 13 + (variant * 3 + arm * 5) % 27;
                for i in 1..=count {
                    let t = (i as f64 / count as f64).powf(0.7 + (variant % 4) as f64 * 0.4);
                    let jitter = if i == count {
                        0.0
                    } else {
                        3.0 * (i as f64 * 3.7 + variant as f64).sin()
                    };
                    points.push(point(
                        x + length * t * angle.cos() - jitter * angle.sin(),
                        y + length * t * angle.sin() + jitter * angle.cos(),
                    ));
                }
                x += length * angle.cos();
                y += length * angle.sin();
            }
            assert_eq!(
                recognize(&points, 20, BINDINGS),
                Some(key),
                "{key} {variant}"
            );
        }
    }
}

#[test]
fn signed_screen_coordinates_and_bounded_complexity() {
    let extreme = stroke([(i32::MIN, i32::MIN), (0, 0), (i32::MAX, i32::MAX)]);
    assert_eq!(recognize(&extreme, 20, BINDINGS), Some("3"));
    let long: Vec<_> = (0..4097).map(|x| Point { x: x * 2, y: x % 3 }).collect();
    assert_eq!(recognize(&long[..4096], 20, BINDINGS), Some("6"));
    assert_eq!(recognize(&long, 20, BINDINGS), None);
    let complex: Vec<_> = (0..100)
        .map(|x| Point {
            x: x * 50,
            y: (x % 2) * 100,
        })
        .collect();
    assert_eq!(recognize(&complex, 20, BINDINGS), None);
    assert_eq!(recognize(&long[..4096], 20, ["6"; 257]), None);
}
