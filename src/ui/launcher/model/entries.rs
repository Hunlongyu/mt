use super::{Catalog, Id, ImportReport, Item, Options, Slot, slot_count};
use crate::platform::windows::launcher::{self, Target};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

// Use the same expansion as activation. Avoid filesystem canonicalization:
// disconnected drives and network shares must not block a drop or an edit.
fn normalize(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    match launcher::parse(value) {
        Ok(Target::Url(url)) => url.into(),
        Ok(Target::Path(path)) => {
            let mut normalized = PathBuf::new();
            for part in path.components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        normalized.pop();
                    }
                    _ => normalized.push(part),
                }
            }
            normalized.to_string_lossy().to_lowercase()
        }
        // Legacy entries can contain incomplete paths.
        Err(_) => value.trim().replace('/', "\\").to_lowercase(),
    }
}

#[derive(PartialEq, Eq, Hash)]
struct Identity {
    target: String,
    args: String,
    work_dir: String,
}

impl Identity {
    fn new(path: &str, options: &Options) -> Self {
        Self {
            target: normalize(path),
            args: options.args.trim().into(),
            work_dir: normalize(&options.work_dir),
        }
    }
}

impl Item {
    fn identity(&self) -> Identity {
        Identity::new(&self.path, &self.options)
    }
}

fn drop_title(path: &Path, text: &str) -> String {
    let mut name = path.file_name();
    if path.extension().is_some_and(|ext| {
        ["exe", "lnk", "url"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
    }) {
        name = path.file_stem();
    }
    name.and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(text)
        .chars()
        .take(256)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Walk each slot at most once. A drop starts in the chosen group and
/// wraps there, then all other groups follow their original display order.
/// The only structural change allowed during a batch is appending groups.
#[derive(Default)]
pub(super) struct Vacancies {
    first: Option<usize>,
    offset: usize,
    group: usize,
    index: usize,
    names: HashSet<String>,
    number: usize,
}

impl Vacancies {
    pub(super) fn excluding(name: String) -> Self {
        Self {
            names: HashSet::from([name]),
            ..Self::default()
        }
    }

    fn next_name(&mut self, catalog: &Catalog) -> String {
        if self.number == 0 {
            self.names
                .extend(catalog.groups.iter().map(|g| g.name.clone()));
        }
        loop {
            self.number += 1;
            let name = match self.number {
                1 => "其他".into(),
                n => format!("其他 {n}"),
            };
            if self.names.insert(name.clone()) {
                return name;
            }
        }
    }

    pub(super) fn place(&mut self, catalog: &mut Catalog, item: Item) -> Slot {
        let count = slot_count(catalog.shape);
        loop {
            if self.group == catalog.groups.len() {
                catalog.add_group(self.next_name(catalog));
            }
            let position = match self.first {
                Some(first) if self.group == 0 => first,
                Some(first) if self.group <= first => self.group - 1,
                _ => self.group,
            };
            let group = &mut catalog.groups[position];
            while self.index < count {
                let index = (self.offset + self.index) % count;
                self.index += 1;
                if group.slots[index].is_none() {
                    group.slots[index] = Some(item);
                    return Slot {
                        group: group.id,
                        index,
                    };
                }
            }
            self.group += 1;
            self.index = 0;
            self.offset = 0;
        }
    }
}

impl Catalog {
    pub(in crate::ui::launcher) fn items(&self) -> impl Iterator<Item = &Item> {
        self.groups
            .iter()
            .flat_map(|group| group.slots.iter().flatten())
    }

    pub(in crate::ui::launcher) fn unlisted_programs(
        &self,
        mut paths: Vec<String>,
        options: &Options,
    ) -> Vec<String> {
        let existing: HashSet<_> = self.items().map(Item::identity).collect();
        paths.retain(|path| !existing.contains(&Identity::new(path, options)));
        paths
    }

    #[cfg(test)]
    pub fn save(
        &mut self,
        index: Option<usize>,
        title: &str,
        path: &str,
    ) -> Result<Slot, &'static str> {
        self.save_with(index, title, path, Options::default())
    }

    pub fn save_with(
        &mut self,
        index: Option<usize>,
        title: &str,
        path: &str,
        options: Options,
    ) -> Result<Slot, &'static str> {
        let (title, path) = (title.trim(), path.trim());
        if title.is_empty() {
            return Err("请填写名称");
        }
        if path.is_empty() {
            return Err("请填写路径或网址");
        }
        if index.is_some_and(|i| i >= slot_count(self.shape)) {
            return Err("位置已更改");
        }
        let previous = index.and_then(|i| self.item(self.slot(i)));
        let identity = Identity::new(path, &options);
        // Let users rename or customize existing duplicates from older files.
        let same = previous.filter(|item| item.identity() == identity);
        if same.is_none() && self.items().any(|item| item.identity() == identity) {
            return Err("已有相同目标、参数和工作目录的启动项");
        }
        let app = Item {
            #[cfg(test)]
            logo: previous.and_then(|item| item.logo),
            title: title.into(),
            path: path.into(),
            options,
            launches: same.map_or(0, |item| item.launches),
            last_used: same.map_or(0, |item| item.last_used),
            version: self.id(),
        };
        let dest = if let Some(i) = index.or_else(|| self.active().free()) {
            let slot = self.slot(i);
            *self.slot_mut(slot).ok_or("位置已更改")? = Some(app);
            slot
        } else {
            Vacancies::default().place(self, app)
        };
        self.current = dest.group;
        Ok(dest)
    }

    pub fn add_paths(&mut self, start: Option<usize>, paths: &[PathBuf]) -> ImportReport {
        let mut report = ImportReport::default();
        let mut seen: HashSet<_> = self.items().map(Item::identity).collect();
        let mut vacancies = Vacancies {
            first: self.position(self.current),
            offset: start
                .filter(|&i| i < slot_count(self.shape))
                .unwrap_or_default(),
            ..Vacancies::default()
        };
        for path in paths {
            let Some(text) = path
                .to_str()
                .filter(|s| path.is_absolute() && *s == s.trim() && launcher::validate(s).is_ok())
            else {
                report.invalid += 1;
                continue;
            };
            let options = Options::default();
            if !seen.insert(Identity::new(text, &options)) {
                report.duplicates += 1;
                continue;
            }
            let item = Item {
                title: drop_title(path, text),
                path: text.to_owned(),
                #[cfg(test)]
                logo: None,
                options,
                launches: 0,
                last_used: 0,
                version: self.id(),
            };
            let slot = vacancies.place(self, item);
            report.added += 1;
            report.first.get_or_insert(slot);
        }
        if let Some(first) = report.first {
            self.current = first.group;
        }
        report
    }

    pub fn record_launch(&mut self, version: Id, now: u64) {
        // An activation can finish after a move, resize, deletion or edit.
        // Only update the original item, wherever the grid placed it.
        let Some(item) = self
            .groups
            .iter_mut()
            .flat_map(|g| g.slots.iter_mut().flatten())
            .find(|item| item.version == version)
        else {
            return;
        };
        item.launches = item.launches.saturating_add(1);
        item.last_used = now;
    }
}
