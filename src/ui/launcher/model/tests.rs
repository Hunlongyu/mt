use super::*;
use std::path::PathBuf;

mod benchmarks;

fn inventory(catalog: &Catalog) -> Vec<Item> {
    let mut items: Vec<_> = catalog
        .groups
        .iter()
        .flat_map(|group| group.slots.iter().flatten().cloned())
        .collect();
    items.sort_unstable_by_key(|item| item.version);
    items
}

fn title(group: &Group, index: usize) -> &str {
    &group.slots[index].as_ref().unwrap().title
}

#[test]
fn blank_shifts_only_through_the_next_gap_and_preserves_overflow() {
    let mut catalog = Catalog::sample();
    let all = inventory(&catalog);
    let last = title(catalog.active(), 23).to_owned();
    assert!(catalog.insert_blank(2));
    assert_eq!(catalog.active().free(), Some(2));
    assert!(!catalog.insert_blank(2));
    assert_eq!(title(catalog.active(), 23), last);
    assert!(catalog.insert_blank(23));
    assert_eq!(title(catalog.active(), 2), last);
    assert_eq!(inventory(&catalog), all);
    catalog.save(Some(23), "测试", r"C:\demo.txt").unwrap();
    let all = inventory(&catalog);
    assert!(catalog.insert_blank(0));
    assert_eq!(catalog.active().free(), Some(0));
    assert_eq!(title(&catalog.groups[1], 8), "测试");
    assert_eq!(inventory(&catalog), all);
}

#[test]
fn pinyin_names_and_categories_keep_literal_matches_first() {
    let mut catalog = Catalog::empty();
    catalog.save(Some(0), "微信", r"C:\a.exe").unwrap();
    catalog.save(Some(1), "WX", r"C:\b.exe").unwrap();
    assert_eq!(
        catalog.find("weixin")[0].resolve(&catalog).unwrap().0.title,
        "微信"
    );
    let results = catalog.find("wx");
    assert_eq!(results[0].resolve(&catalog).unwrap().0.title, "WX");
    assert_eq!(results[1].resolve(&catalog).unwrap().0.title, "微信");
    assert_eq!(catalog.find("changyong").len(), 2);
}

#[test]
fn sample_matches_the_single_page_layout() {
    let catalog = Catalog::sample();
    let groups: Vec<_> = catalog
        .groups
        .iter()
        .map(|g| (g.name.as_str(), g.slots.iter().flatten().count()))
        .collect();
    assert_eq!(
        groups,
        [("常用", 23), ("办公", 8), ("开发", 12), ("收藏", 6)]
    );
    assert!(catalog.groups.iter().all(|g| g.slots.len() == 24));
    assert_eq!(catalog.active().free(), Some(19));
    assert_eq!(title(catalog.active(), 23), "Sublime");
    assert_eq!(title(&catalog.groups[3], 4), "Firefox");
    assert_eq!(title(&catalog.groups[3], 5), "Discord");
}

#[test]
fn search_matches_titles_paths_and_categories_in_display_order() {
    let catalog = Catalog::sample();
    assert!(catalog.find("  ").is_empty());
    assert_eq!(catalog.find("办公").len(), 8);
    let matches = catalog.find("  CoDeX  ");
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].resolve(&catalog).unwrap().1, "常用");
    assert_eq!(matches[1].resolve(&catalog).unwrap().1, "开发");
    let links = catalog.find("HUNLONGYU/mt");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].resolve(&catalog).unwrap().0.title, "MT");
}

#[test]
fn search_prioritizes_match_quality_then_frequency_recency_and_display_order() {
    let mut catalog = Catalog::empty();
    let labels = [
        "Visual Studio Code",
        "xxVSC",
        "VSC 1",
        "vsc 2",
        "VSC 3",
        "vsc 4",
        "vsc",
        "云端硬盘",
    ];
    let versions = labels
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let slot = catalog
                .save(Some(i), title, &format!(r"C:\tools\{i}.exe"))
                .unwrap();
            catalog.item(slot).unwrap().version
        })
        .collect::<Vec<_>>();
    for (i, when) in [(0, 98), (0, 99), (0, 100), (3, 1), (4, 2), (4, 3), (2, 4)] {
        catalog.record_launch(versions[i], when);
    }
    let names = catalog
        .find(" VSC ")
        .into_iter()
        .map(|hit| hit.resolve(&catalog).unwrap().0.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "vsc",
            "VSC 3",
            "VSC 1",
            "vsc 2",
            "vsc 4",
            "xxVSC",
            "Visual Studio Code"
        ]
    );
    assert_eq!(
        catalog.find("云盘")[0].resolve(&catalog).unwrap().0.title,
        "云端硬盘"
    );
    assert!(catalog.find("盘云").is_empty());
    assert_eq!(title(catalog.active(), 0), "Visual Studio Code");
}

#[test]
fn edit_preserves_statistics_only_for_the_same_launch_and_ignores_stale_completions() {
    let mut catalog = Catalog::empty();
    let slot = catalog.save(Some(1), "程序", r"C:\Tools\A.exe").unwrap();
    let original = catalog.item(slot).unwrap().version;
    catalog.record_launch(original, 88);
    catalog.save(Some(1), "改名", "c:/TOOLS/A.exe").unwrap();
    catalog.record_launch(original, 99);
    let item = catalog.item(slot).unwrap();
    assert_eq!((item.launches, item.last_used), (1, 88));
    catalog.save(Some(1), "新应用", "C:/tools/B.exe").unwrap();
    let replaced = catalog.item(slot).unwrap();
    assert_eq!((replaced.launches, replaced.last_used), (0, 0));
    let version = replaced.version;
    let target = catalog.neighbor(1);
    catalog.transfer(slot, target, Some(8)).unwrap();
    catalog.record_launch(version, 101);
    assert_eq!(
        catalog.group(target).unwrap().slots[8]
            .as_ref()
            .unwrap()
            .launches,
        1
    );
}

#[test]
fn running_program_choices_use_the_same_identity_as_save_across_categories() {
    let mut catalog = Catalog::empty();
    catalog
        .save(Some(7), "已有", r"C:\常用\Viewer.exe")
        .unwrap();
    catalog.current = catalog.neighbor(1);
    let options = Options {
        args: "--work".into(),
        ..Options::default()
    };
    catalog
        .save_with(Some(0), "工作", r"D:\工具\Viewer.exe", options.clone())
        .unwrap();
    let paths = vec![
        "c:/常用/viewer.EXE".to_owned(),
        r"D:\工具\Viewer.exe".to_owned(),
    ];
    let before = catalog.clone();
    assert_eq!(
        catalog.unlisted_programs(paths.clone(), &options),
        paths[..1]
    );
    let choices = catalog.unlisted_programs(paths.clone(), &Options::default());
    assert_eq!(choices, paths[1..]);
    assert_eq!(catalog, before);
    let slot = catalog.save(Some(4), "Viewer", &choices[0]).unwrap();
    assert_eq!(slot, catalog.slot(4));
    assert_eq!(catalog.item(slot).unwrap().launches, 0);
    assert!(
        catalog
            .unlisted_programs(paths, &Options::default())
            .is_empty()
    );
}

#[test]
fn duplicate_checks_span_categories_and_distinguish_arguments_directories_and_url_paths() {
    let mut catalog = Catalog::empty();
    let program = r"C:\Apps\Tool.exe";
    catalog.save(Some(2), "程序", program).unwrap();
    catalog.current = catalog.neighbor(1);
    let before = catalog.clone();
    assert!(
        catalog
            .save(Some(3), "别名", r#""c:/apps/tmp/../TOOL.exe""#)
            .is_err()
    );
    assert_eq!(catalog, before);
    let mut options = Options {
        args: "--work".into(),
        ..Options::default()
    };
    catalog
        .save_with(Some(4), "工作", program, options.clone())
        .unwrap();
    options.work_dir = r"D:\工作".into();
    catalog
        .save_with(Some(5), "工作区", program, options.clone())
        .unwrap();
    options.work_dir = "d:/工作/".into();
    assert!(
        catalog
            .save_with(Some(6), "重复", program, options)
            .is_err()
    );
    catalog
        .save(Some(7), "链接", "https://example.org/A")
        .unwrap();
    assert!(
        catalog
            .save(Some(8), "链接", "https://EXAMPLE.ORG:443/A")
            .is_err()
    );
    catalog
        .save(Some(8), "链接二", "https://example.org/a")
        .unwrap();
}

#[test]
fn batch_import_wraps_from_drop_slot_without_overwrite_or_duplicate_edits() {
    let mut catalog = Catalog::empty();
    catalog.current = catalog.neighbor(1);
    catalog.save(Some(23), "保留", r"C:\keep.txt").unwrap();
    let paths = [
        r"C:\工具.EXE",
        r"C:\快捷方式.Lnk",
        r"C:\报告.txt",
        r"C:\文件夹",
        "c:/工具.exe",
        "c:/KEEP.TXT",
        "relative.txt",
        "https://example.com",
        r"C:\bad*.txt",
    ]
    .map(PathBuf::from);
    let report = catalog.add_paths(Some(22), &paths);
    assert_eq!(report.first, Some(catalog.slot(22)));
    assert_eq!((report.added, report.duplicates, report.invalid), (4, 2, 3));
    assert_eq!(title(catalog.active(), 22), "工具");
    assert_eq!(title(catalog.active(), 23), "保留");
    assert_eq!(title(catalog.active(), 0), "快捷方式");
    assert_eq!(title(catalog.active(), 1), "报告.txt");
    assert_eq!(title(catalog.active(), 2), "文件夹");
    catalog.fit(DEFAULT, (3, 3));
    let before = catalog.clone();
    let report = catalog.add_paths(Some(0), &paths);
    assert_eq!((report.added, report.duplicates, report.invalid), (0, 6, 3));
    assert!(report.first.is_none());
    assert_eq!(catalog, before);
}

#[test]
fn shrinking_large_grids_reuses_gaps_then_allocates_unused_names_in_order() {
    let mut catalog = Catalog::empty();
    catalog.resize((20, 20));
    let selected = catalog.groups[2].id;
    catalog.current = selected;
    catalog
        .save_group(Some(catalog.groups[0].id), "其他")
        .unwrap();
    catalog
        .save_group(Some(catalog.groups[1].id), "其他 3")
        .unwrap();
    let files = (0..800)
        .map(|i| PathBuf::from(format!(r"C:\Tools\{i}.exe")))
        .collect::<Vec<_>>();
    assert_eq!(catalog.add_paths(Some(399), &files).added, 800);
    assert_eq!(title(catalog.active(), 399), "0");
    assert_eq!(title(catalog.active(), 0), "1");
    assert_eq!(title(&catalog.groups[0], 0), "400");
    let before = inventory(&catalog);
    catalog.resize_with_focus((3, 3), 0);
    assert_eq!(catalog.current, selected);
    assert_eq!(catalog.groups.len(), 89);
    assert_eq!(title(&catalog.groups[1], 0), "403");
    assert_eq!(title(&catalog.groups[3], 0), "412");
    assert_eq!(catalog.groups[4].name, "其他 2");
    assert_eq!(catalog.groups[5].name, "其他 4");
    assert_eq!(inventory(&catalog), before);
}

#[test]
fn batch_import_fills_other_categories_and_adds_distinct_overflow_groups() {
    let mut catalog = Catalog::empty();
    catalog.fit((3, 3), (3, 3));
    let first_id = catalog.current;
    catalog.save_group(Some(first_id), "其他").unwrap();
    catalog.current = catalog.neighbor(1);
    let paths: Vec<_> = (0..48)
        .map(|i| PathBuf::from(format!(r"C:\File{i}.txt")))
        .collect();
    let report = catalog.add_paths(None, &paths);
    assert_eq!(report.added, paths.len());
    assert_eq!(report.first, Some(catalog.slot(0)));
    assert_eq!(title(catalog.active(), 0), "File0.txt");
    assert_eq!(title(&catalog.groups[0], 0), "File9.txt");
    assert_eq!(catalog.groups[4].name, "其他 2");
    assert_eq!(catalog.groups[5].name, "其他 3");
    assert_eq!(title(&catalog.groups[5], 2), "File47.txt");
    assert_eq!(inventory(&catalog).len(), paths.len());
}

#[test]
fn widening_keeps_every_coordinate_and_leaves_new_columns_empty() {
    let original = Catalog::sample();
    let wide = (8, 6);
    for configured in [DEFAULT, wide] {
        let mut catalog = original.clone();
        catalog.configured = configured;
        assert_eq!(catalog.resize_with_focus(wide, 7), 11);
        assert_eq!(catalog.configured(), wide);
        assert_eq!(title(catalog.active(), 11), "终端");
        assert!(catalog.active().slots[7].is_none());
        for (old, new) in original.groups.iter().zip(&catalog.groups) {
            for row in 0..6 {
                assert_eq!(
                    new.slots[row * 8..row * 8 + 4],
                    old.slots[row * 4..row * 4 + 4]
                );
                assert!(
                    new.slots[row * 8 + 4..row * 8 + 8]
                        .iter()
                        .all(Option::is_none)
                );
            }
        }
        catalog.fit(DEFAULT, DEFAULT);
        assert_eq!(catalog, original);
    }
}

#[test]
fn width_removes_rightmost_empty_columns_per_category_and_grows_only_on_right() {
    let mut catalog = Catalog::empty();
    catalog.fit(DEFAULT, (6, 6));
    for (g, occupied) in [[0, 8, 16, 23, 35], [0, 1, 8, 15, 33]]
        .into_iter()
        .enumerate()
    {
        catalog.current = catalog.groups[g].id;
        for i in occupied {
            catalog
                .save(Some(i), &i.to_string(), &format!("{g}-{i}.exe"))
                .unwrap();
        }
    }
    catalog.current = catalog.groups[0].id;
    let original = catalog.clone();
    // Only the first category has gaps between occupied columns.
    assert_eq!(catalog.resize_with_focus((5, 6), 23), 19);
    for (i, name) in [(0, "0"), (7, "8"), (13, "16"), (19, "23"), (29, "35")] {
        assert_eq!(title(catalog.active(), i), name);
    }
    assert_eq!(title(&catalog.groups[1], 28), "33");
    assert_eq!(catalog.resize_with_focus(DEFAULT, 19), 15);
    let mut direct = original.clone();
    direct.fit(DEFAULT, DEFAULT);
    assert_eq!(catalog, direct);
    for (i, name) in [(0, "0"), (5, "8"), (10, "16"), (15, "23"), (23, "35")] {
        assert_eq!(title(catalog.active(), i), name);
    }
    assert_eq!(catalog.resize_with_focus((6, 6), 15), 21);
    for (i, name) in [(0, "0"), (7, "8"), (14, "16"), (21, "23"), (33, "35")] {
        assert_eq!(title(catalog.active(), i), name);
    }
    for group in &catalog.groups {
        assert!(
            group
                .slots
                .as_chunks::<6>()
                .0
                .iter()
                .all(|row| row[4..].iter().all(Option::is_none))
        );
    }
    assert_eq!(catalog.current, original.current);
    assert_eq!(inventory(&catalog), inventory(&original));
}

#[test]
fn shrinking_height_removes_empty_row_without_reordering_the_last_row() {
    let mut catalog = Catalog::empty();
    // 4x6: the second row is empty, the third only has its last slot filled.
    for i in [0, 2, 3, 11, 12, 15, 16, 17, 18, 19, 21, 22, 23] {
        catalog
            .save(Some(i), &format!("图标{i}"), &format!("{i}.exe"))
            .unwrap();
    }
    let mut expected = catalog.active().slots.clone();
    expected.drain(4..8);
    assert_eq!(catalog.resize_with_focus((4, 5), 11), 7);
    assert_eq!(catalog.active().slots, expected);
    assert_eq!(title(catalog.active(), 19), "图标23");
    assert!(catalog.active().slots[1].is_none());
    for _ in 0..3 {
        assert_eq!(catalog.resize_with_focus(DEFAULT, 7), 7);
        assert_eq!(catalog.active().slots[..20], expected);
        assert!(catalog.active().slots[20..].iter().all(Option::is_none));
        catalog.fit(DEFAULT, (4, 5));
        assert_eq!(catalog.active().slots, expected);
    }
}

#[test]
fn lower_empty_rows_go_first_and_each_category_uses_its_own_gaps() {
    let mut catalog = Catalog::empty();
    for (g, occupied) in [[0, 10, 19, 22], [1, 5, 8, 15]].into_iter().enumerate() {
        catalog.current = catalog.groups[g].id;
        for i in occupied {
            catalog
                .save(Some(i), &i.to_string(), &format!("{g}-{i}.exe"))
                .unwrap();
        }
    }
    let original = catalog.clone();
    catalog.fit(DEFAULT, (4, 5));
    assert_eq!(title(&catalog.groups[0], 10), "10");
    assert_eq!(title(&catalog.groups[0], 15), "19");
    assert_eq!(title(&catalog.groups[0], 18), "22");
    assert_eq!(catalog.groups[1].slots, original.groups[1].slots[..20]);
    catalog.fit(DEFAULT, (4, 4));
    let mut direct = original.clone();
    direct.fit((4, 4), (4, 4));
    assert_eq!(catalog.groups, direct.groups);
    assert_eq!(title(&catalog.groups[0], 6), "10");
    assert_eq!(title(&catalog.groups[0], 11), "19");
    assert_eq!(catalog.current, original.current);
    assert_eq!(inventory(&catalog), inventory(&original));
}

#[test]
fn corner_shrink_checks_all_original_columns_before_handling_overflow() {
    let mut catalog = Catalog::empty();
    for i in [1, 7, 8, 17, 22] {
        catalog
            .save(Some(i), &i.to_string(), &format!("{i}.exe"))
            .unwrap();
    }
    let before = inventory(&catalog);
    catalog.fit(DEFAULT, (3, 4));
    // Only row four was empty. Column four and the remaining sixth-row
    // item overflow in source order, after reserving the surviving cells.
    for (i, name) in [(0, "7"), (1, "1"), (2, "22"), (6, "8"), (10, "17")] {
        assert_eq!(title(catalog.active(), i), name);
    }
    assert_eq!(inventory(&catalog), before);
}

#[test]
fn changing_shape_with_equal_capacity_preserves_the_overlap() {
    let mut catalog = Catalog::sample();
    let original = catalog.clone();
    catalog.fit(DEFAULT, (8, 3));
    assert_eq!(title(catalog.active(), 11), "终端");
    assert_eq!(title(catalog.active(), 4), "邮件");
    assert_eq!(inventory(&catalog), inventory(&original));
    let mut catalog = original.clone();
    catalog.fit(DEFAULT, (3, 8));
    assert_eq!(title(catalog.active(), 3), "Figma");
    assert_eq!(title(catalog.active(), 15), "Postman");
    assert_eq!(inventory(&catalog), inventory(&original));
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(inventory(&catalog), inventory(&original));
    assert_eq!(title(catalog.active(), 9), "Codex");
}

#[test]
fn undo_after_widening_restores_the_original_row_and_column() {
    let mut catalog = Catalog::sample();
    let from = catalog.slot(7);
    let (_, change) = catalog.transfer(from, from.group, Some(19)).unwrap();
    catalog.fit(DEFAULT, (8, 6));
    assert_eq!(title(catalog.active(), 35), "终端");
    assert_eq!(catalog.undo(change.unwrap()), Some(11));
    assert_eq!(title(catalog.active(), 11), "终端");
    assert!(catalog.active().slots[35].is_none());
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(catalog, Catalog::sample());
}

#[test]
fn undo_with_a_removed_source_column_does_not_overwrite_a_shifted_item() {
    let mut catalog = Catalog::sample();
    let from = catalog.slot(7);
    let (_, change) = catalog.transfer(from, from.group, Some(0)).unwrap();
    catalog.fit(DEFAULT, (3, 6));
    let compact = catalog.clone();
    assert_eq!(catalog.undo(change.unwrap()), None);
    assert_eq!(catalog, compact);
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(inventory(&catalog), inventory(&Catalog::sample()));
    assert!(
        catalog
            .active()
            .slots
            .iter()
            .skip(3)
            .step_by(4)
            .all(Option::is_none)
    );
}

#[test]
fn shrinking_to_three_by_three_and_expanding_keeps_every_item() {
    let mut catalog = Catalog::sample();
    let before = catalog.clone();
    catalog.resize((3, 3));
    assert_eq!(catalog.groups.len(), 6);
    assert_eq!(inventory(&catalog), inventory(&before));
    for (old, new) in before.groups.iter().zip(&catalog.groups) {
        for row in 0..3 {
            for col in 0..3 {
                if let Some(item) = &old.slots[row * 4 + col] {
                    assert_eq!(new.slots[row * 3 + col].as_ref(), Some(item));
                }
            }
        }
    }
    assert_eq!(title(&catalog.groups[1], 8), "Notion");
    assert_eq!(title(&catalog.groups[3], 6), "终端");
    assert_eq!(catalog.groups[4].name, "其他");
    assert_eq!(title(&catalog.groups[4], 0), "日历");
    assert_eq!(catalog.groups[5].name, "其他 2");
    assert_eq!(title(&catalog.groups[5], 3), "MT");

    let compact = catalog.clone();
    catalog.resize((20, 20));
    assert_eq!(catalog.groups.len(), compact.groups.len());
    for old in &compact.groups {
        let slots = &catalog.group(old.id).unwrap().slots;
        assert_eq!(slots.len(), 400);
        for row in 0..3 {
            assert_eq!(
                slots[row * 20..row * 20 + 3],
                old.slots[row * 3..row * 3 + 3]
            );
            assert!(
                slots[row * 20 + 3..row * 20 + 20]
                    .iter()
                    .all(Option::is_none)
            );
        }
        assert!(slots[60..].iter().all(Option::is_none));
    }
}

#[test]
fn growing_after_real_overflow_adds_space_and_keeps_the_selected_tab() {
    let mut catalog = Catalog::sample();
    let initial = catalog.clone();
    catalog.fit(DEFAULT, (4, 5));
    assert_eq!(title(catalog.active(), 19), "Postman");
    assert_eq!(title(&catalog.groups[1], 8), "Docker");
    catalog.current = catalog.groups[1].id;
    let compact = catalog.clone();
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(catalog.active().name, "办公");
    for (old, new) in compact.groups.iter().zip(&catalog.groups) {
        assert_eq!(old.slots, new.slots[..20]);
        assert!(new.slots[20..].iter().all(Option::is_none));
    }
    assert_eq!(inventory(&catalog), inventory(&initial));
}

#[test]
fn window_fit_keeps_edits_in_extra_slots_and_commits_a_settings_change() {
    let mut catalog = Catalog::sample();
    catalog.fit(DEFAULT, (5, 7));
    catalog.save(Some(34), "新增", "added.exe").unwrap();
    let edited = catalog.clone();
    catalog.fit(DEFAULT, (4, 7));
    assert_eq!(inventory(&catalog), inventory(&edited));
    let narrow = catalog.clone();
    catalog.fit(DEFAULT, (5, 7));
    for (old, new) in narrow.groups.iter().zip(&catalog.groups) {
        for (a, b) in old
            .slots
            .as_chunks::<4>()
            .0
            .iter()
            .zip(new.slots.as_chunks::<5>().0)
        {
            assert_eq!(a, &b[..4]);
            assert!(b[4].is_none());
        }
    }
    catalog.fit((3, 5), (3, 3));
    let compact = catalog.clone();
    catalog.fit((3, 5), (3, 5));
    assert_eq!(catalog.configured(), (3, 5));
    for (old, new) in compact.groups.iter().zip(&catalog.groups) {
        assert_eq!(old.slots, new.slots[..9]);
        assert!(new.slots[9..].iter().all(Option::is_none));
    }
    assert_eq!(inventory(&catalog), inventory(&edited));
}

#[test]
fn window_fit_respects_manual_moves_undo_and_group_edits() {
    let mut catalog = Catalog::sample();
    catalog.fit(DEFAULT, (3, 3));
    let from = catalog.slot(0);
    let to = catalog.groups[1].id;
    let (_, change) = catalog.transfer(from, to, Some(0)).unwrap();
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(title(catalog.group(to).unwrap(), 0), "Chrome");
    assert_eq!(catalog.undo(change.unwrap()), Some(from.index));
    catalog.fit(DEFAULT, (3, 3));
    assert_eq!(title(catalog.active(), 0), "Chrome");
    let extra = catalog.groups.last().unwrap().id;
    catalog.save_group(Some(extra), "项目").unwrap();
    catalog.reorder(extra, from.group);
    catalog.remove(0);
    catalog.fit(DEFAULT, DEFAULT);
    assert_eq!(catalog.groups[0].name, "项目");
    assert!(catalog.item(from).is_none());
    assert_eq!(inventory(&catalog).len(), 48);
}

#[test]
fn shrinking_reuses_a_groups_own_gaps_before_cross_group_overflow() {
    let mut catalog = Catalog::sample();
    catalog.current = catalog.groups[2].id;
    catalog.remove(2);
    catalog.resize((3, 3));
    assert_eq!(catalog.active().name, "开发");
    assert_eq!(title(catalog.active(), 2), "Postman");
    assert_eq!(title(catalog.active(), 3), "Python");
}

#[test]
fn editing_and_removing_an_item_does_not_shift_other_slots() {
    let mut catalog = Catalog::sample();
    let original = catalog.active().clone();
    let logo = catalog.item(catalog.slot(0)).unwrap().logo;
    assert!(catalog.save(Some(0), " ", "x").is_err());
    assert!(catalog.save(Some(0), "x", " ").is_err());
    assert!(catalog.save(Some(24), "x", "y").is_err());
    assert_eq!(catalog.active(), &original);
    let slot = catalog
        .save(Some(0), " 浏览器 ", " https://example.com ")
        .unwrap();
    let item = catalog.item(slot).unwrap();
    assert_eq!(item.title, "浏览器");
    assert_eq!(item.path, "https://example.com");
    assert_eq!(item.logo, logo);
    catalog.remove(0);
    assert_eq!(catalog.active().free(), Some(0));
    assert_eq!(catalog.active().slots[1..], original.slots[1..]);
}

#[test]
fn category_names_are_trimmed_unique_and_required() {
    let mut catalog = Catalog::sample();
    let original = catalog.current;
    assert!(catalog.save_group(None, "   ").is_err());
    assert!(catalog.save_group(None, " 常用 ").is_err());
    assert!(catalog.save_group(Some(original), "办公").is_err());
    assert_eq!(catalog, Catalog::sample());
    catalog.save_group(None, " 项目 ").unwrap();
    let added = catalog.current;
    assert_eq!(catalog.active().name, "项目");
    assert_eq!(catalog.active().free(), Some(0));
    assert_eq!(catalog.remove_group(added), Some(0));
    assert_eq!(catalog.current, original);
    assert!(catalog.save_group(Some(added), "项目").is_err());
}

#[test]
fn removing_inactive_groups_keeps_the_current_group_and_protects_the_last_one() {
    let mut catalog = Catalog::sample();
    catalog.resize((20, 20));
    let before = inventory(&catalog);
    let active = catalog.current;
    for id in [
        catalog.groups[1].id,
        catalog.groups[2].id,
        catalog.groups[3].id,
    ] {
        assert_eq!(catalog.remove_group(id), None);
        assert_eq!(catalog.current, active);
    }
    assert_eq!(catalog.remove_group(active), None);
    assert_eq!(catalog.groups.len(), 1);
    assert_eq!(title(catalog.active(), 4), "Teams");
    assert_eq!(inventory(&catalog), before);
}

#[test]
fn adding_six_apps_then_deleting_a_full_group_keeps_all_fifty_five() {
    let mut catalog = Catalog::sample();
    catalog.resize((3, 3));
    for i in 1..=6 {
        let dest = catalog
            .save(
                catalog.active().free(),
                &format!("新增 {i}"),
                &format!("app-{i}.exe"),
            )
            .unwrap();
        assert_eq!(catalog.current, dest.group);
    }
    assert_eq!(catalog.active().name, "其他 3");
    let before = inventory(&catalog);
    assert_eq!(before.len(), 55);
    let target = catalog.current;
    let removed = catalog.groups[4].id;
    catalog.current = removed;
    assert_eq!(catalog.remove_group(removed), Some(1));
    assert_eq!(catalog.current, target);
    assert!(catalog.group(removed).is_none());
    assert_eq!(title(catalog.active(), 1), "日历");
    let new_group = catalog.groups.last().unwrap();
    assert_eq!(new_group.name, "其他 4");
    let id = new_group.id;
    catalog.save_group(Some(id), " 归档 ").unwrap();
    catalog.reorder(id, target);
    assert_eq!(catalog.group(id).unwrap().name, "归档");
    assert_eq!(inventory(&catalog), before);
}

#[test]
fn full_category_rejects_implicit_move_but_explicit_drop_swaps_and_undoes() {
    let mut catalog = Catalog::sample();
    catalog.resize((3, 3));
    let before = catalog.clone();
    let from = catalog.slot(0);
    catalog.current = catalog.neighbor(1);
    let to = catalog.slot(1);
    let (message, change) = catalog.transfer(from, to.group, None).unwrap();
    assert_eq!(message, "「办公」已满");
    assert!(change.is_none());
    assert_eq!(catalog.groups, before.groups);
    let (_, change) = catalog.transfer(from, to.group, Some(to.index)).unwrap();
    assert_eq!(catalog.item(from), before.item(to));
    assert_eq!(catalog.item(to), before.item(from));
    let change = change.unwrap();
    assert_eq!(catalog.undo(change), Some(from.index));
    assert_eq!(catalog, before);
    assert_eq!(catalog.undo(change), None);
}

#[test]
fn drag_origin_survives_wraparound_and_category_reordering() {
    let mut catalog = Catalog::sample();
    let from = catalog.slot(0);
    catalog.current = catalog.neighbor(-1);
    assert_eq!(catalog.active().name, "收藏");
    assert_eq!(catalog.neighbor(1), from.group);
    let target = catalog.current;
    catalog.reorder(target, from.group);
    assert_eq!(catalog.position(target), Some(0));
    let (_, change) = catalog.transfer(from, target, None).unwrap();
    assert!(catalog.item(from).is_none());
    assert_eq!(title(catalog.active(), 6), "Chrome");
    assert_eq!(catalog.undo(change.unwrap()), Some(from.index));
    assert_eq!(catalog.current, from.group);
    assert_eq!(title(catalog.active(), 0), "Chrome");
}

#[test]
fn undo_does_not_overwrite_an_edit_even_if_the_text_is_unchanged() {
    let mut catalog = Catalog::sample();
    let from = catalog.slot(0);
    let (_, change) = catalog.transfer(from, from.group, Some(19)).unwrap();
    let item = catalog.item(catalog.slot(19)).unwrap().clone();
    catalog.save(Some(19), &item.title, &item.path).unwrap();
    let edited = catalog.clone();
    assert_eq!(catalog.undo(change.unwrap()), None);
    assert_eq!(catalog, edited);
}

#[test]
fn undo_rejects_a_missing_origin_even_if_the_destination_still_matches() {
    let mut catalog = Catalog::sample();
    let from = catalog.slot(23);
    let (_, change) = catalog.transfer(from, catalog.neighbor(1), None).unwrap();
    let change = change.unwrap();
    let mut smaller = catalog.clone();
    smaller.resize((4, 3));
    catalog.remove_group(from.group);
    for mut changed in [smaller, catalog] {
        assert_eq!(changed.item(change.to).unwrap().title, "Sublime");
        let before = changed.clone();
        assert_eq!(changed.undo(change), None);
        assert_eq!(changed, before);
    }
}
