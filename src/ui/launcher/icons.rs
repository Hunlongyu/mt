//! Only finished CPU pixel buffers cross the thread boundary. Views subscribe
//! to the exact target, not to a slot that may now show a different item.
use super::*;
use crate::platform::windows::launcher::OpenMode;
use crate::platform::windows::launcher_icons::{EDGE, Loader};
use model::search::Hit;
use std::collections::{BTreeSet, HashSet};

#[derive(PartialEq)]
pub(super) enum Inspection {
    Pending,
    Failed,
    Done(Vec<(Hit, String)>),
}

#[derive(Clone, PartialEq)]
pub(super) struct Icon {
    pub(super) source: ImageSrc,
    pub(super) glow: AdaptiveColor,
}

impl Icon {
    fn new(rgba: Vec<u8>) -> Self {
        Self {
            glow: grid::glow::native(&rgba, EDGE),
            source: ImageSrc::rgba(EDGE as u32, EDGE as u32, rgba),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Entry {
    icon: Option<Icon>,
    issue: Option<String>,
    site: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Icons {
    local: Signal<HashMap<Source, Entry>>,
    web: Signal<HashMap<String, Option<Icon>>>,
    running: Signal<HashMap<String, OpenMode>>,
    refresh: Signal<u64>,
    pub(super) inspection: Signal<Inspection>,
    pub(super) search: Signal<Vec<Hit>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Source {
    target: String,
    custom: String,
    dir: String,
}

impl Item {
    pub(super) fn icon_source(&self) -> Source {
        Source {
            target: self.path.clone(),
            custom: self.options.icon.clone(),
            dir: self.options.work_dir.clone(),
        }
    }
}

impl Icons {
    pub(super) fn new() -> Self {
        Self {
            local: signal(HashMap::new()),
            web: signal(HashMap::new()),
            running: signal(HashMap::new()),
            refresh: signal(0),
            inspection: signal(Inspection::Failed),
            search: signal(vec![]),
        }
    }

    pub(super) fn reload(self, ui: Launcher, item: Option<&Item>) {
        #[cfg(test)]
        if ui.shell.in_memory() {
            ui.shell.notify(Panel::Launcher, "预览模式使用示例图标");
            return;
        }
        batch(|| {
            if let Some(item) = item {
                let source = item.icon_source();
                if let Some(site) = self
                    .local
                    .with_untracked(|v| v.get(&source).and_then(|e| e.site.clone()))
                {
                    self.web.update(|c| {
                        c.remove(&site);
                    });
                }
                self.local.update(|v| {
                    v.remove(&source);
                });
            } else {
                self.local.set(HashMap::new());
                self.web.set(HashMap::new());
            }
            self.refresh.update(|v| *v = v.wrapping_add(1));
        });
        ui.shell.notify(Panel::Launcher, "正在刷新图标");
    }

    pub(super) fn bind(self, ui: Launcher) {
        #[cfg(test)]
        if ui.shell.in_memory() {
            return;
        }
        let Some(loader) = Loader::new() else { return };
        let loader = stored(loader);
        self.bind_inspection(ui, loader);
        let targets = computed(move || {
            if !ui.shown() || !ui.shell.launcher_data.activation.with(|a| a.enabled) {
                return Vec::new();
            }
            ui.displayed(|c| self.search.with(|hits| visible_sources(c, hits)))
        });
        let sites = signal(BTreeSet::<String>::new());
        effect(move || {
            let _ = self.refresh.get();
            let demand = targets.get();
            // Updating the same set is a no-op. Clearing it on every scroll
            // would restart a pending download even when the site stays visible.
            if demand.is_empty() {
                sites.set(BTreeSet::new());
                ui.catalog
                    .with_untracked(|catalog| self.retain_catalog(catalog));
                return;
            }
            drop(spawn(async move {
                for source in &demand {
                    if self
                        .local
                        .with_untracked(|cache| cache.contains_key(source))
                    {
                        continue;
                    }
                    let request = loader.with(|worker| {
                        worker.request(
                            source.target.clone(),
                            source.custom.clone(),
                            source.dir.clone(),
                        )
                    });
                    let Ok(lookup) = request.await else {
                        return;
                    };
                    let entry = Entry {
                        icon: lookup.pixels.map(Icon::new),
                        issue: lookup.issue,
                        site: lookup.site,
                    };
                    self.local.update(|cache| {
                        cache.insert(source.clone(), entry);
                    });
                }
                sites.set(self.local.with_untracked(|cache| {
                    demand
                        .iter()
                        .filter_map(|s| cache.get(s)?.site.clone())
                        .collect()
                }));
            }));
        });

        // Only examine the current category while visible. A hidden panel has
        // neither a timer nor any ongoing window enumeration.
        let current = computed(move || {
            ui.displayed(|c| {
                c.active()
                    .slots
                    .iter()
                    .flatten()
                    .filter(|item| crate::platform::windows::launcher::is_app(&item.path))
                    .map(|item| item.path.clone())
                    .collect::<Vec<_>>()
            })
        });
        effect(move || {
            if !ui.shown() {
                self.running.set(HashMap::new());
                return;
            }
            let paths = current.get();
            if paths.is_empty() {
                self.running.set(HashMap::new());
                return;
            }
            drop(spawn(async move {
                loop {
                    let reply = loader.with(|worker| worker.running(paths.clone()));
                    let Ok(status) = reply.await else { return };
                    self.running.set(
                        paths
                            .iter()
                            .zip(status)
                            .filter_map(|(p, mode)| mode.map(|m| (p.clone(), m)))
                            .collect(),
                    );
                    timer(Duration::from_secs(3)).await;
                }
            }));
        });

        // One separate worker prevents a slow website from delaying Shell icons.
        // Only owned data crosses threads, including during teardown.
        type Job = (String, tokio::sync::oneshot::Sender<Option<Vec<u8>>>);
        let (tx, queue) = std::sync::mpsc::channel::<Job>();
        if std::thread::Builder::new()
            .name("mt-site-icons".into())
            .spawn(move || {
                for (site, reply) in queue {
                    if !reply.is_closed() {
                        let _ = reply.send(crate::platform::windows::favicon::fetch(&site));
                    }
                }
            })
            .is_err()
        {
            return;
        }
        effect(move || {
            if !ui.shell.launcher_data.favicons.get()
                || !ui.shell.launcher_data.activation.with(|a| a.enabled)
            {
                self.web.set(HashMap::new());
                return;
            }
            let _ = self.refresh.get();
            let demand = sites.get();
            if demand.is_empty() {
                return;
            }
            let tx = tx.clone();
            drop(spawn(async move {
                for site in demand {
                    if self.web.with_untracked(|cache| cache.contains_key(&site)) {
                        continue;
                    }
                    let (reply, rx) = tokio::sync::oneshot::channel();
                    if tx.send((site.clone(), reply)).is_err() {
                        return;
                    }
                    let Ok(pixels) = rx.await else {
                        return;
                    };
                    self.web.update(|cache| {
                        cache.insert(site, pixels.map(Icon::new));
                    });
                }
            }));
        });
    }

    // Keep cached icons across category changes. When the panel closes,
    // drop only sources no longer referenced by the user's catalog.
    fn retain_catalog(self, catalog: &Catalog) {
        if self.local.with_untracked(HashMap::is_empty) {
            return;
        }
        let sources: HashSet<_> = catalog.items().map(Item::icon_source).collect();
        self.local
            .update(|cache| cache.retain(|src, _| sources.contains(src)));
        self.local.with_untracked(|cache| {
            let sites: HashSet<_> = cache.values().filter_map(|e| e.site.as_ref()).collect();
            self.web
                .update(|web| web.retain(|site, _| sites.contains(site)));
        });
    }

    fn bind_inspection(self, ui: Launcher, loader: Stored<Loader>) {
        effect(move || {
            if !ui.inspecting.get() || !ui.shell.launcher_search.get() {
                self.inspection.set(Inspection::Pending);
                return;
            }
            let checks = ui.catalog.with(inspection_targets);
            self.inspection.set(Inspection::Pending);
            // The task belongs to this effect. A catalog edit or closing the
            // search window cancels the reply and prevents stale updates.
            drop(spawn(async move {
                let mut results = Vec::new();
                for chunk in checks.chunks(24) {
                    let paths = chunk
                        .iter()
                        .map(|(_, s)| (s.target.clone(), s.dir.clone()))
                        .collect();
                    let Ok(issues) = loader.with(|worker| worker.health(paths)).await else {
                        self.inspection.set(Inspection::Failed);
                        return;
                    };
                    let changed = self.local.with_untracked(|cache| {
                        chunk.iter().zip(&issues).any(|((_, source), problem)| {
                            cache
                                .get(source)
                                .is_some_and(|entry| entry.issue != *problem)
                        })
                    });
                    if changed {
                        self.local.update(|cache| {
                            for ((_, source), problem) in chunk.iter().zip(&issues) {
                                if let Some(entry) = cache.get_mut(source) {
                                    entry.issue.clone_from(problem);
                                }
                            }
                        });
                    }
                    results.extend(
                        chunk
                            .iter()
                            .zip(issues)
                            .filter_map(|((hit, _), reason)| Some((*hit, reason?))),
                    );
                }
                self.inspection.set(Inspection::Done(results));
            }));
        });
    }

    pub(super) fn issue(self, source: &Source) -> Option<String> {
        self.local
            .with(|c| c.get(source).and_then(|e| e.issue.clone()))
    }

    pub(super) fn is_running(self, source: &Source) -> bool {
        self.running
            .with(|paths| paths.contains_key(&source.target))
    }

    pub(super) fn can_open_again(self, item: &Item) -> bool {
        item.open_mode() == OpenMode::PreferExisting
            && self
                .running
                .with_untracked(|paths| paths.get(&item.path) == Some(&OpenMode::PreferExisting))
    }

    pub(super) fn get(self, source: &Source) -> Option<Icon> {
        self.local.with(|cache| {
            let entry = cache.get(source)?;
            entry
                .site
                .as_ref()
                .and_then(|site| self.web.with(|c| c.get(site).cloned().flatten()))
                .or_else(|| entry.icon.clone())
        })
    }
}

fn visible_sources(catalog: &Catalog, search: &[Hit]) -> Vec<Source> {
    let mut seen = HashSet::new();
    catalog
        .active()
        .slots
        .iter()
        .flatten()
        .chain(
            search
                .iter()
                .filter_map(|hit| hit.resolve(catalog).map(|(item, _)| item)),
        )
        .map(Item::icon_source)
        .filter(|source| seen.insert(source.clone()))
        .collect()
}

fn inspection_targets(catalog: &Catalog) -> Vec<(Hit, Source)> {
    std::iter::once(catalog.active())
        .chain(catalog.groups.iter().filter(|g| g.id != catalog.current))
        .flat_map(|g| {
            g.slots.iter().enumerate().filter_map(move |(index, item)| {
                let item = item.as_ref()?;
                let hit = Hit {
                    slot: Slot { group: g.id, index },
                    version: item.version,
                };
                Some((hit, item.icon_source()))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_again_only_applies_to_running_programs_without_launch_options() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, icons) = nsh_core::element::create_root(Icons::new);
        let catalog = Catalog::sample();
        let mut item = catalog.item(catalog.slot(0)).unwrap().clone();
        assert!(!icons.can_open_again(&item));
        let running = |mode| {
            icons
                .running
                .set(HashMap::from([(item.path.clone(), mode)]))
        };
        running(OpenMode::AlwaysLaunch);
        assert!(icons.is_running(&item.icon_source()));
        assert!(!icons.can_open_again(&item));
        running(OpenMode::PreferExisting);
        assert!(icons.can_open_again(&item));
        item.options.args = "--profile test".into();
        assert!(!icons.can_open_again(&item));
        item.options.args.clear();
        item.options.work_dir = r"C:\Work".into();
        assert!(!icons.can_open_again(&item));
        item.options.work_dir.clear();
        item.options.admin = true;
        assert!(!icons.can_open_again(&item));
        owner.dispose();
    }

    #[test]
    fn cached_icons_survive_switches_but_not_removing_their_last_source() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, icons) = nsh_core::element::create_root(Icons::new);
        let mut catalog = Catalog::empty();
        let path = "https://example.com";
        catalog.save(Some(0), "网站", path).unwrap();
        let source = catalog.active().slots[0].as_ref().unwrap().icon_source();
        icons.local.update(|cache| {
            cache.insert(
                source.clone(),
                Entry {
                    icon: None,
                    issue: None,
                    site: Some(path.into()),
                },
            );
        });
        icons.web.update(|cache| {
            cache.insert(path.into(), None);
        });
        catalog.current = catalog.neighbor(1);
        icons.retain_catalog(&catalog);
        assert!(icons.local.with(|cache| cache.contains_key(&source)));
        assert!(icons.web.with(|cache| cache.contains_key(path)));
        catalog.current = catalog.neighbor(-1);
        catalog
            .save(Some(0), "新目标", r"C:\Tools\demo.exe")
            .unwrap();
        icons.retain_catalog(&catalog);
        assert!(icons.local.with(HashMap::is_empty));
        assert!(icons.web.with(HashMap::is_empty));
        owner.dispose();
    }

    #[test]
    fn icon_demand_is_visible_first_and_only_explicit_inspection_visits_every_group() {
        let mut catalog = Catalog::sample();
        catalog.current = catalog.groups[1].id;
        let current = catalog.active().slots[0].as_ref().unwrap().icon_source();
        let remote = catalog.groups[2].slots[0].as_ref().unwrap().icon_source();
        let checks = inspection_targets(&catalog);
        let remote_hit = checks
            .iter()
            .find(|(_, source)| *source == remote)
            .unwrap()
            .0;
        let demand = visible_sources(&catalog, &[remote_hit, checks[0].0]);
        assert_eq!(demand.len(), 9);
        assert!(demand.first() == Some(&current));
        assert!(demand.last() == Some(&remote));
        assert_eq!(checks.len(), 49);
        assert!(
            checks[..8]
                .iter()
                .all(|(hit, _)| hit.slot.group == catalog.current)
        );
        assert!(checks.iter().all(|(hit, s)| {
            hit.resolve(&catalog)
                .is_some_and(|(item, _)| item.icon_source() == *s)
        }));
    }
}
