//! Synthetic data only. Run with --release -- --ignored --nocapture --test-threads=1.
use super::*;
use std::{collections::BTreeSet, hint::black_box, time::Instant};

fn catalog(entries: usize) -> Catalog {
    let mut catalog = Catalog::empty();
    for i in 0..entries {
        let group = i / 24;
        if group == catalog.groups.len() {
            catalog.add_group(format!("工具组{group}"));
        }
        let version = catalog.id();
        catalog.groups[group].slots[i % 24] = Some(Item {
            title: format!("文档管理工具第{i}版"),
            path: format!("D:/tools/office/app-{i}.exe"),
            options: Options::default(),
            launches: 0,
            last_used: 0,
            logo: None,
            version,
        });
    }
    catalog
}

#[test]
#[ignore = "显式测量日常 100 项搜索及更大目录的压力样本"]
fn audit_mt_launcher_search() {
    for n in [100, 1_000, 10_000] {
        let catalog = catalog(n);
        for query in ["wd", "wznotfound"] {
            let mut times = Vec::new();
            for trial in 0..23 {
                let start = Instant::now();
                let hits = black_box(catalog.find(black_box(query)));
                let elapsed = start.elapsed();
                if trial >= 2 {
                    times.push(elapsed.as_micros());
                }
                assert_eq!(hits.len(), if query == "wd" { n } else { 0 });
            }
            times.sort_unstable();
            println!("search n={n} query={query} median_us={}", times[10]);
        }
    }
}

#[test]
#[ignore = "显式测量满网格缩小后的跨分类溢出"]
fn audit_mt_grid_fit() {
    let versions = |c: &Catalog| c.items().map(|item| item.version).collect::<BTreeSet<_>>();
    for n in [240, 1_008, 2_400, 4_800, 9_600] {
        let catalog = catalog(n);
        let expected = versions(&catalog);
        let mut times = Vec::new();
        for trial in 0..4 {
            let mut copy = catalog.clone();
            let start = Instant::now();
            copy.resize_with_focus((3, 3), 0);
            let elapsed = start.elapsed();
            if trial > 0 {
                times.push(elapsed.as_micros());
            }
            assert_eq!(copy.items().count(), n);
            assert_eq!(versions(&copy), expected);
            assert_eq!(copy.groups.len(), n.div_ceil(9));
        }
        times.sort_unstable();
        println!(
            "fit 4x6 -> 3x3 fully occupied n={n} groups {}->{} median_us={}",
            n / 24,
            n.div_ceil(9),
            times[1]
        );
    }
}
