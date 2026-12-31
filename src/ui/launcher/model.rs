//! Fixed slots are addressed by stable category IDs, including during wheel navigation.
use crate::launcher_layout::DEFAULT;
use entries::Vacancies;
use serde::{Deserialize, Serialize};

mod entries;
pub(super) mod search;
pub mod storage;

pub type Id = usize;
type Shape = (u16, u16); // columns, rows

fn slot_count((cols, rows): Shape) -> usize {
    usize::from(cols) * usize::from(rows)
}

// Remove just enough empty rows or columns, starting with the outermost.
// Leave occupied indices in source order even when some will overflow.
fn kept_indices(old: u16, new: u16, empty: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut keep: Vec<_> = (0..usize::from(old)).collect();
    for index in (0..keep.len()).rev() {
        if keep.len() <= usize::from(new) {
            break;
        }
        if empty(index) {
            keep.remove(index);
        }
    }
    keep
}

fn index_in(index: usize, old_cols: u16, (cols, rows): Shape) -> Option<usize> {
    let (old_cols, cols) = (usize::from(old_cols), usize::from(cols));
    let (row, col) = (index / old_cols, index % old_cols);
    (row < usize::from(rows) && col < cols).then_some(row * cols + col)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Logo {
    pub mark: &'static str,
    pub svg: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub args: String,
    pub work_dir: String,
    pub icon: String,
    pub admin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub title: String,
    pub path: String,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub launches: u64,
    #[serde(default)]
    pub last_used: u64,
    #[cfg(test)]
    #[serde(skip)]
    pub logo: Option<Logo>,
    pub version: Id,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub duplicates: usize,
    pub invalid: usize,
    pub first: Option<Slot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: Id,
    pub name: String,
    pub slots: Vec<Option<Item>>,
}

impl Group {
    pub fn free(&self) -> Option<usize> {
        self.slots.iter().position(Option::is_none)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub group: Id,
    pub index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer {
    from: Slot,
    pub to: Slot,
    columns: u16,
    app: Id,
    other: Option<Id>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub groups: Vec<Group>,
    pub current: Id,
    shape: Shape,
    configured: Shape,
    next_id: Id,
    // Read only to validate snapshots written by earlier versions.
    // After validation the visible grid is authoritative.
    before_fit: Option<Box<Self>>,
}

impl Catalog {
    fn new() -> Self {
        Self {
            groups: vec![],
            current: 0,
            shape: DEFAULT,
            configured: DEFAULT,
            next_id: 1,
            before_fit: None,
        }
    }

    pub fn empty() -> Self {
        let mut catalog = Self::new();
        for name in ["常用", "办公", "开发", "收藏"] {
            catalog.add_group(name.into());
        }
        catalog.current = catalog.groups[0].id;
        catalog
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    #[cfg(test)]
    pub fn configured(&self) -> Shape {
        self.configured
    }

    #[cfg(test)]
    pub fn sample() -> Self {
        let mut catalog = Self::new();
        macro_rules! app {
            ($mark:literal, $title:literal) => {
                app!(
                    $mark,
                    $title,
                    concat!("D:\\Apps\\", $title, "\\", $title, ".exe")
                )
            };
            ($mark:literal, $title:literal, $path:expr) => {
                Some(Item {
                    title: $title.to_owned(),
                    path: $path.to_owned(),
                    options: Options::default(),
                    launches: 0,
                    last_used: 0,
                    version: catalog.id(),
                    logo: Some(Logo {
                        mark: $mark,
                        svg: include_str!(concat!(
                            "../../../prototypes/assets/apps/",
                            $mark,
                            ".svg"
                        )),
                    }),
                })
            };
        }
        for (name, mut slots) in [
            (
                "常用",
                vec![
                    app!("chrome", "Chrome"),
                    app!("visual-studio-code", "VS Code"),
                    app!("telegram", "Telegram"),
                    app!("notion-icon", "Notion"),
                    app!("figma", "Figma"),
                    app!("obsidian-icon", "Obsidian"),
                    app!("github-icon", "GitHub", "https://github.com"),
                    app!("terminal", "终端"),
                    app!("microsoft-edge", "Edge"),
                    app!("codex", "Codex"),
                    app!("slack-icon", "Slack"),
                    app!("spotify-icon", "Spotify"),
                    app!("google-gmail", "邮件"),
                    app!("google-calendar", "日历"),
                    app!("google-drive", "云端硬盘"),
                    app!("google-photos", "相册"),
                    app!("adobe-photoshop", "Photoshop"),
                    app!("adobe-illustrator", "Illustrator"),
                    app!("sketch", "Sketch"),
                    None,
                    app!("postman-icon", "Postman"),
                    app!("docker-icon", "Docker"),
                    app!("git-icon", "Git"),
                    app!("sublimetext-icon", "Sublime"),
                ],
            ),
            (
                "办公",
                vec![
                    app!("microsoft-teams", "Teams"),
                    app!("zoom-icon", "Zoom"),
                    app!("microsoft-onedrive", "OneDrive"),
                    app!("dropbox", "Dropbox"),
                    app!("google-gmail", "Gmail"),
                    app!("google-calendar", "Google 日历"),
                    app!("notion-icon", "项目周报"),
                    app!("slack-icon", "Slack"),
                ],
            ),
            (
                "开发",
                vec![
                    app!("visual-studio", "Visual Studio"),
                    app!("cursor-icon", "Cursor"),
                    app!("jetbrains-icon", "JetBrains"),
                    app!("postman-icon", "Postman"),
                    app!("python", "Python"),
                    app!("nodejs-icon", "Node.js"),
                    app!("rust", "Rust 文档", "https://doc.rust-lang.org/"),
                    app!("git-icon", "Git Bash"),
                    app!("docker-icon", "Docker Desktop"),
                    app!("terminal", "PowerShell"),
                    app!("codex", "Codex"),
                    app!("github-icon", "MT", "https://github.com/Hunlongyu/mt"),
                ],
            ),
            (
                "收藏",
                vec![
                    app!("openai-icon", "ChatGPT", "https://chatgpt.com/"),
                    app!("youtube-icon", "YouTube", "https://www.youtube.com/"),
                    app!("google-maps", "地图", "https://maps.google.com/"),
                    app!("figma", "Figma 社区", "https://www.figma.com/community"),
                    app!("firefox", "Firefox"),
                    app!("discord-icon", "Discord"),
                ],
            ),
        ] {
            slots.resize(slot_count(catalog.shape), None);
            let id = catalog.id();
            catalog.groups.push(Group {
                id,
                name: name.into(),
                slots,
            });
        }
        catalog.current = catalog.groups[0].id;
        catalog
    }

    fn id(&mut self) -> Id {
        let next = self.next_id;
        self.next_id += 1;
        next
    }

    pub fn position(&self, id: Id) -> Option<usize> {
        self.groups.iter().position(|g| g.id == id)
    }

    pub fn group(&self, id: Id) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn active(&self) -> &Group {
        self.group(self.current).expect("current group")
    }

    pub fn neighbor(&self, direction: isize) -> Id {
        let i = self.position(self.current).expect("current group") as isize;
        self.groups[(i + direction).rem_euclid(self.groups.len() as isize) as usize].id
    }

    pub fn slot(&self, index: usize) -> Slot {
        Slot {
            group: self.current,
            index,
        }
    }

    pub fn item(&self, slot: Slot) -> Option<&Item> {
        self.group(slot.group)?.slots.get(slot.index)?.as_ref()
    }

    fn slot_mut(&mut self, slot: Slot) -> Option<&mut Option<Item>> {
        self.groups
            .iter_mut()
            .find(|g| g.id == slot.group)?
            .slots
            .get_mut(slot.index)
    }

    fn add_group(&mut self, name: String) -> Id {
        let id = self.id();
        self.groups.push(Group {
            id,
            name,
            slots: vec![None; slot_count(self.shape)],
        });
        id
    }

    pub fn save_group(&mut self, group: Option<Id>, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("请填写名称");
        }
        if self
            .groups
            .iter()
            .any(|g| Some(g.id) != group && g.name == name)
        {
            return Err("已有同名分类");
        }
        if let Some(id) = group {
            let index = self.position(id).ok_or("分类已删除")?;
            self.groups[index].name = name.to_owned();
        } else {
            self.current = self.add_group(name.to_owned());
        }
        Ok(())
    }

    pub fn reorder(&mut self, from: Id, to: Id) {
        if let (Some(i), Some(j)) = (self.position(from), self.position(to))
            && i != j
        {
            let group = self.groups.remove(i);
            self.groups.insert(j, group);
        }
    }

    pub fn remove_group(&mut self, group: Id) -> Option<usize> {
        if self.groups.len() == 1 {
            return None;
        }
        let i = self.position(group)?;
        let old = self.groups.remove(i);
        let mut vacancies = Vacancies::excluding(old.name);
        let mut first = None;
        for item in old.slots.into_iter().flatten() {
            let next = vacancies.place(self, item);
            first.get_or_insert(next);
        }
        if self.current != group {
            return None;
        }
        let first = first.unwrap_or(Slot {
            group: self.groups[0].id,
            index: 0,
        });
        self.current = first.group;
        Some(first.index)
    }

    /// Commit one explicit grid edit. A temporary window size never defines
    /// the stride of the stored slots, even on a smaller display.
    pub fn resize_with_focus(&mut self, shape: Shape, index: usize) -> usize {
        let focused = self.item(self.slot(index)).map(|item| item.version);
        let old_cols = usize::from(self.shape.0);
        self.resize(shape);
        self.configured = shape;
        if let Some(id) = focused
            && let Some(index) = self
                .active()
                .slots
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|item| item.version == id))
        {
            return index;
        }
        // An empty cell or an item moved to another category has no local anchor.
        let (cols, rows) = shape;
        let col = (index % old_cols).min(usize::from(cols) - 1);
        let row = (index / old_cols).min(usize::from(rows) - 1);
        row * usize::from(cols) + col
    }

    // Construct legacy states where the configured and saved shapes differ.
    #[cfg(test)]
    pub fn fit(&mut self, configured: Shape, visible: Shape) {
        self.resize(visible);
        self.configured = configured;
    }

    fn resize(&mut self, shape: Shape) {
        self.remap_slots(shape, true);
    }

    fn remap_slots(&mut self, shape: Shape, trim_empty: bool) {
        if shape == self.shape {
            return;
        }
        let (old_cols, old_rows) = self.shape;
        let stride = usize::from(old_cols);
        self.shape = shape;
        let mut overflow = vec![];
        for group in &mut self.groups {
            if old_cols == shape.0 && old_rows < shape.1 {
                group.slots.resize_with(slot_count(shape), || None);
                continue;
            }
            // Decide both axes against the complete original grid. A column
            // with its only item in a clipped row is still occupied.
            let mut old = std::mem::replace(&mut group.slots, vec![None; slot_count(shape)]);
            let cols = kept_indices(old_cols, shape.0, |col| {
                trim_empty && old[col..].iter().step_by(stride).all(Option::is_none)
            });
            let rows = kept_indices(old_rows, shape.1, |row| {
                trim_empty
                    && old[row * stride..(row + 1) * stride]
                        .iter()
                        .all(Option::is_none)
            });
            // Reserve all surviving coordinates before filling any gaps.
            let mut excess = vec![];
            for (y, row) in rows.into_iter().enumerate() {
                for (x, &col) in cols.iter().enumerate() {
                    let Some(item) = old[row * stride + col].take() else {
                        continue;
                    };
                    if x < usize::from(shape.0) && y < usize::from(shape.1) {
                        group.slots[y * usize::from(shape.0) + x] = Some(item);
                    } else {
                        excess.push(item);
                    }
                }
            }
            let gaps = group.slots.iter_mut().filter(|s| s.is_none());
            let mut excess = excess.into_iter();
            for (gap, item) in gaps.zip(excess.by_ref()) {
                *gap = Some(item);
            }
            overflow.extend(excess);
        }
        let mut vacancies = Vacancies::default();
        for item in overflow {
            vacancies.place(self, item);
        }
    }

    pub fn insert_blank(&mut self, i: usize) -> bool {
        if self.item(self.slot(i)).is_none() {
            return false;
        }
        let group = self.position(self.current).unwrap();
        let slots = &mut self.groups[group].slots;
        let end = slots[i..]
            .iter()
            .position(Option::is_none)
            .map_or(slots.len() - 1, |n| i + n);
        slots[i..=end].rotate_right(1);
        // Keep the insertion point occupied until overflow has found another
        // slot, including a possible earlier gap in the current category.
        if let Some(last) = slots[i].clone() {
            Vacancies::default().place(self, last);
            self.groups[group].slots[i] = None;
        }
        true
    }

    pub fn remove(&mut self, i: usize) {
        if let Some(slot) = self.slot_mut(self.slot(i)) {
            *slot = None;
        }
    }

    fn swap(&mut self, from: Slot, to: Slot) {
        let app = self.slot_mut(from).unwrap().take();
        let other = std::mem::replace(self.slot_mut(to).unwrap(), app);
        *self.slot_mut(from).unwrap() = other;
    }

    pub fn transfer(
        &mut self,
        from: Slot,
        group: Id,
        index: Option<usize>,
    ) -> Option<(String, Option<Transfer>)> {
        let app = self.item(from)?.version;
        let dest = self.group(group)?;
        let Some(index) = index.or_else(|| dest.free()) else {
            return Some((format!("「{}」已满", dest.name), None));
        };
        let to = Slot { group, index };
        if from == to {
            return None;
        }
        let other = dest.slots.get(index)?.as_ref().map(|item| item.version);
        let message = if other.is_some() {
            "已交换位置".into()
        } else if from.group == group {
            "已移动".into()
        } else {
            format!("已移至「{}」", dest.name)
        };
        self.swap(from, to);
        Some((
            message,
            Some(Transfer {
                from,
                to,
                columns: self.shape.0,
                app,
                other,
            }),
        ))
    }

    pub fn undo(&mut self, change: Transfer) -> Option<usize> {
        let project = |slot: Slot| {
            index_in(slot.index, change.columns, self.shape).map(|index| Slot { index, ..slot })
        };
        let from = project(change.from)?;
        let to = project(change.to)?;
        // A deleted group or a now-out-of-range slot is different from an empty slot.
        if self.slot_mut(from).is_none()
            || self.item(from).map(|i| i.version) != change.other
            || self.item(to).map(|i| i.version) != Some(change.app)
        {
            return None;
        }
        self.swap(from, to);
        self.current = from.group;
        Some(from.index)
    }
}

#[cfg(test)]
mod tests;
