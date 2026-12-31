//! A visible row has a stable ID. Production results are filtered by the
//! database before applying the limit. Only test fixtures filter locally.
#[cfg(windows)]
use base64::prelude::*;
use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    sync::Arc,
};

mod color;
const THUMBNAIL_LIMIT: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Favorite,
    Pin,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Text,
    Image,
    File,
    Favorite,
}

impl Filter {
    pub const TABS: [Self; 4] = [Self::Text, Self::Image, Self::File, Self::Favorite];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Text => "文本",
            Self::Image => "图片",
            Self::File => "文件",
            Self::Favorite => "收藏",
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let options = [
            Self::All,
            Self::Text,
            Self::Image,
            Self::File,
            Self::Favorite,
        ];
        let index = options.iter().position(|f| *f == self).unwrap();
        options[(index + if forward { 1 } else { options.len() - 1 }) % options.len()]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Photo {
    #[cfg(test)]
    Sample {
        size: (u32, u32),
        jpeg: &'static [u8],
    },
    Recorded {
        size: (u32, u32),
        source: Arc<str>,
    },
}

impl Photo {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            #[cfg(test)]
            Self::Sample { size, .. } => *size,
            Self::Recorded { size, .. } => *size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text,
    Link,
    #[cfg(test)]
    Code,
    Sensitive,
    Rich,
    Formats,
    Color(u32),
    Photo(Photo),
    File {
        details: Arc<str>,
        paths: Arc<str>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub id: usize,
    pub text: Arc<str>,
    #[cfg(test)]
    minutes: u32,
    pub captured_ms: Option<i64>,
    pub content: Content,
    pub favorite: bool,
    pub pinned: bool,
}

impl Clip {
    pub fn kind(&self) -> Filter {
        match self.content {
            Content::Photo(_) => Filter::Image,
            Content::File { .. } => Filter::File,
            _ => Filter::Text,
        }
    }

    pub fn summary(&self, mask_sensitive: bool) -> &str {
        if self.content == Content::Sensitive && mask_sensitive {
            "••••••  敏感内容"
        } else {
            &self.text
        }
    }

    pub fn open_action(&self) -> Option<&'static str> {
        match self.content {
            Content::Link => {
                #[cfg(windows)]
                {
                    crate::platform::windows::clipboard::open_action(&self.text, &[])
                }
                #[cfg(not(windows))]
                {
                    Some("打开链接")
                }
            }
            Content::File { .. } => Some("定位文件"),
            _ => None,
        }
    }

    #[cfg(test)]
    fn matches(&self, query: &str, mask_sensitive: bool) -> bool {
        if query.is_empty() {
            return true;
        }
        let text = self.summary(mask_sensitive);
        match &self.content {
            Content::File { paths, .. } => format!("{text} {paths}").to_lowercase().contains(query),
            _ => text.to_lowercase().contains(query),
        }
    }
}

#[cfg(windows)]
impl Clip {
    pub fn recorded(row: crate::clips::Entry, mask: bool) -> Self {
        let mut text = row.text;
        let content = if mask && row.sensitive {
            text.clear();
            Content::Sensitive
        } else if !row.files.is_empty() {
            let name = std::path::Path::new(&row.files[0]);
            text = name.file_name().map_or_else(
                || row.files[0].clone(),
                |s| s.to_string_lossy().into_owned(),
            );
            let count = row.file_count.max(row.files.len());
            let details = if count == 1 {
                name.parent()
                    .map_or_else(|| "文件".to_owned(), |dir| dir.display().to_string())
            } else {
                format!("共 {count} 个文件")
            };
            Content::File {
                details: details.into(),
                paths: row.files.join("\n").into(),
            }
        } else if let Some(size) = row.image_size {
            text = format!("图片 {} × {}", size.0, size.1);
            Content::Photo(Photo::Recorded {
                size,
                source: Arc::default(),
            })
        } else if row.formats_only {
            text = "应用专用内容".into();
            Content::Formats
        } else if crate::platform::windows::clipboard::open_action(&text, &[]).is_some() {
            Content::Link
        } else if let Some(rgba) = color::swatch(&text) {
            Content::Color(rgba)
        } else if row.rich {
            if text.trim().is_empty() {
                text = "富文本".into();
            }
            Content::Rich
        } else {
            Content::Text
        };
        Self {
            id: row.id,
            text: text.into(),
            captured_ms: Some(row.captured_ms),
            #[cfg(test)]
            minutes: 0,
            content,
            favorite: row.favorite,
            pinned: row.pinned,
        }
    }

    pub fn full(mut self, payload: crate::clips::Payload, mask: bool) -> Self {
        if mask && payload.sensitive {
            self.content = Content::Sensitive;
            self.text = "".into();
            return self;
        }
        match &mut self.content {
            Content::Photo(Photo::Recorded { source, .. }) => *source = png_url(&payload.image),
            Content::File { paths, .. } => *paths = payload.files.join("\n").into(),
            _ if !payload.text.is_empty() => self.text = payload.text.into(),
            _ => {}
        }
        self
    }
}

#[cfg(windows)]
pub(crate) fn png_url(png: &[u8]) -> Arc<str> {
    format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png)).into()
}

#[derive(Clone, PartialEq)]
struct Search {
    previous_selection: Option<usize>,
    previous_scroll: f32,
    query: String,
}

#[derive(Clone, PartialEq)]
pub struct History {
    entries: Vec<Clip>,
    positions: HashMap<usize, usize>,
    // Entries never own a full history of encoded image URLs.
    thumbnails: VecDeque<(usize, Arc<str>)>,
    #[cfg(test)]
    live: bool,
    pub filter: Filter,
    pub selected: Option<usize>,
    pub mask_sensitive: bool,
    limit: usize,
    search: Option<Search>,
}

impl History {
    #[cfg(test)]
    pub fn sample() -> Self {
        use Content::{Code, Color, File, Link, Sensitive, Text};
        let photo = |size, jpeg: &'static [u8]| Content::Photo(Photo::Sample { size, jpeg });
        let samples = [
            (
                Text,
                "周五 14:30 设计评审\n会议室 A302，带上新版交互稿。",
                24,
            ),
            (
                photo(
                    (1152, 769),
                    include_bytes!("../prototypes/assets/sunrise.jpg"),
                ),
                "多洛米蒂山日出.jpg",
                0,
            ),
            (Link, "https://github.com/Hunlongyu/mt", 2),
            (
                File {
                    details: "8.6 MB".into(),
                    paths: r"D:\设计\交互设计稿.fig".into(),
                },
                "交互设计稿.fig",
                8,
            ),
            (Code, "cargo build --release --locked", 12),
            (Color(0x2367e8ff), "#2367E8", 16),
            (
                Text,
                "周四前确认第二版导出格式。\n保留原始分辨率，封面和目录另存为 PDF。\n图标需要同时提供 SVG 和 PNG 两种格式。",
                36,
            ),
            (
                File {
                    details: "32 KB".into(),
                    paths: r"D:\文档\会议纪要.docx".into(),
                },
                "会议纪要.docx",
                48,
            ),
            (
                photo(
                    (1920, 1282),
                    include_bytes!("../prototypes/assets/mist.jpg"),
                ),
                "山间薄雾.jpg",
                74,
            ),
            (
                Link,
                "https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html",
                135,
            ),
            (
                File {
                    details: "共 3 个文件 · 2.4 MB".into(),
                    paths:
                        "D:\\下载\\图标资源.zip\nD:\\下载\\配色与字体.pdf\nD:\\下载\\应用图标.svg"
                            .into(),
                },
                "图标资源.zip",
                252,
            ),
            (Sensitive, "验证码 053297", 406),
            (Text, "下次出行\n苏州站 → 拙政园 → 平江路 → 金鸡湖", 1442),
            (
                Text,
                include_str!("../resources/samples/itinerary.txt").trim_end(),
                1,
            ),
            (
                photo(
                    (1080, 3840),
                    include_bytes!("../prototypes/assets/itinerary.jpg"),
                ),
                "四姑娘山徒步手记.jpg",
                1,
            ),
        ];
        let entries = samples
            .into_iter()
            .enumerate()
            .map(|(i, (content, text, minutes))| Clip {
                id: i + 1,
                text: text.into(),
                captured_ms: None,
                minutes,
                content,
                favorite: matches!(i + 1, 2 | 4 | 13),
                pinned: i == 0,
            })
            .collect();
        Self {
            live: false,
            positions: HashMap::new(),
            thumbnails: VecDeque::new(),
            entries,
            filter: Filter::All,
            selected: Some(2),
            mask_sensitive: true,
            limit: 500,
            search: None,
        }
    }

    pub fn empty() -> Self {
        Self {
            entries: Vec::new(),
            #[cfg(test)]
            live: true,
            positions: HashMap::new(),
            thumbnails: VecDeque::new(),
            filter: Filter::All,
            selected: None,
            mask_sensitive: true,
            limit: 500,
            search: None,
        }
    }

    pub fn configure(&mut self, mask: bool, limit: usize) {
        if mask != self.mask_sensitive {
            self.clear_rows();
        }
        self.mask_sensitive = mask;
        self.limit = limit;
    }

    pub(crate) fn clear_rows(&mut self) {
        #[cfg(test)]
        if !self.live {
            return;
        }
        // The next query supplies fresh containers. Release a large result
        // even when its replacement is delayed or fails.
        self.entries = Vec::new();
        self.positions = HashMap::new();
        self.thumbnails.clear();
    }

    pub fn replace_rows(&mut self, rows: Vec<Clip>, select: Option<usize>) {
        let index = self.selected_index().unwrap_or(0);
        self.positions = rows.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
        self.thumbnails.retain(|(id, _)| {
            self.positions
                .get(id)
                .is_some_and(|&idx| matches!(rows[idx].content, Content::Photo(_)))
        });
        self.entries = rows;
        if select.is_some() {
            self.selected = select;
        }
        self.reselect(index);
    }

    pub fn set_thumbnail(&mut self, id: usize, source: Arc<str>) {
        let Some(&i) = self.positions.get(&id) else {
            return;
        };
        if !matches!(
            self.entries[i].content,
            Content::Photo(Photo::Recorded { .. })
        ) {
            return;
        }
        self.thumbnails.retain(|(key, _)| *key != id);
        self.thumbnails.push_front((id, source));
        self.thumbnails.truncate(THUMBNAIL_LIMIT);
    }

    pub fn thumbnail(&self, id: usize) -> Option<Arc<str>> {
        self.thumbnails
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, url)| url.clone())
    }

    pub fn visible(&self) -> Cow<'_, [Clip]> {
        #[cfg(test)]
        if !self.live {
            return self.sample_rows();
        }
        Cow::Borrowed(&self.entries)
    }

    #[cfg(test)]
    fn sample_rows(&self) -> Cow<'_, [Clip]> {
        let mut recent = self.entries.clone();
        recent.sort_by_key(|c| (!c.pinned, c.minutes));
        let mut ordinary = 0;
        let query = self.search.as_ref().map(|s| s.query.trim().to_lowercase());
        recent.retain(|c| {
            if !c.favorite && !c.pinned {
                ordinary += 1;
                if ordinary > self.limit {
                    return false;
                }
            }
            match &query {
                Some(query) => c.matches(query, self.mask_sensitive),
                None => match self.filter {
                    Filter::All => true,
                    Filter::Favorite => c.favorite,
                    kind => kind == c.kind(),
                },
            }
        });
        Cow::Owned(recent)
    }

    pub fn clip(&self, id: usize) -> Option<Clip> {
        #[cfg(test)]
        if !self.live {
            return self.entries.iter().find(|c| c.id == id).cloned();
        }
        self.positions.get(&id).map(|&i| self.entries[i].clone())
    }

    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    pub fn query(&self) -> &str {
        self.search.as_ref().map_or("", |s| s.query.as_str())
    }

    pub fn empty_label(&self) -> &'static str {
        if !self.query().trim().is_empty() {
            "没有匹配的记录"
        } else if self.filter == Filter::Favorite {
            "暂无收藏"
        } else {
            "暂无记录"
        }
    }

    pub fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.clear_rows();
        let first = self.visible().first().map(|c| c.id);
        self.selected = first;
    }

    pub fn start_search(&mut self, scroll: f32) {
        self.search.get_or_insert(Search {
            query: String::new(),
            previous_selection: self.selected,
            previous_scroll: scroll,
        });
        self.refresh_search(0);
    }

    pub fn set_query(&mut self, query: &str) {
        let index = self.selected_index().unwrap_or_default();
        if let Some(search) = self.search.as_mut() {
            if search.query == query {
                return;
            }
            query.clone_into(&mut search.query);
            self.refresh_search(index);
        }
    }

    pub fn end_search(&mut self) -> Option<f32> {
        let state = self.search.take()?;
        self.selected = state.previous_selection;
        self.refresh_search(0);
        Some(state.previous_scroll)
    }

    fn refresh_search(&mut self, _previous_index: usize) {
        self.clear_rows();
        #[cfg(test)]
        if !self.live {
            self.reselect(_previous_index);
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.index(self.selected?)
    }

    pub fn index(&self, id: usize) -> Option<usize> {
        #[cfg(test)]
        if !self.live {
            return self.visible().iter().position(|c| c.id == id);
        }
        self.positions.get(&id).copied()
    }

    pub fn select_index(&mut self, index: usize) {
        let next = {
            let visible = self.visible();
            visible.get(index).or_else(|| visible.last()).map(|c| c.id)
        };
        self.selected = next;
    }

    fn reselect(&mut self, old_index: usize) {
        if self.selected_index().is_none() {
            self.select_index(old_index);
        }
    }

    /// Returns the removed record so undo can restore the same item and its flags.
    #[cfg(test)]
    pub fn apply(&mut self, id: usize, action: Action) -> Option<Clip> {
        let old_index = self.visible().iter().position(|c| c.id == id)?;
        self.selected = Some(id);
        let index = self.entries.iter().position(|c| c.id == id)?;
        let clip = &mut self.entries[index];
        let mut removed = None;
        match action {
            Action::Favorite => clip.favorite = !clip.favorite,
            Action::Pin => clip.pinned = !clip.pinned,
            Action::Remove => removed = Some(self.entries.remove(index)),
        }
        self.reselect(old_index);
        removed
    }

    #[cfg(test)]
    pub fn restore(&mut self, clip: Clip) {
        if self.clip(clip.id).is_some() {
            return;
        }
        let id = clip.id;
        self.entries.push(clip);
        self.entries.sort_by_key(|c| c.id);
        self.selected = Some(id);
        self.reselect(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(history: &History) -> Vec<usize> {
        history.visible().iter().map(|c| c.id).collect()
    }

    #[cfg(windows)]
    #[test]
    fn color_preserves_the_original_text_and_never_bypasses_masking() {
        let entry = crate::clips::Entry {
            text: "background: #0fa4;".into(),
            rich: true,
            ..Default::default()
        };
        let color = Clip::recorded(entry.clone(), true);
        assert_eq!(color.content, Content::Color(0x00ffaa44));
        assert_eq!(color.text.as_ref(), "background: #0fa4;");
        let hidden = Clip::recorded(
            crate::clips::Entry {
                sensitive: true,
                ..entry
            },
            true,
        );
        assert_eq!(hidden.content, Content::Sensitive);
        assert!(hidden.text.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn file_count_survives_summary_and_full_preview_loads_all_paths() {
        let files = vec![r"D:\a".to_owned(), r"D:\b".to_owned()];
        let summary = Clip::recorded(
            crate::clips::Entry {
                file_count: files.len(),
                files: files[..1].to_owned(),
                ..Default::default()
            },
            true,
        );
        assert!(
            matches!(&summary.content,Content::File{details,paths} if details.as_ref()=="共 2 个文件" && paths.as_ref()==r"D:\a")
        );
        let full = summary.full(
            crate::clips::Payload {
                files,
                ..Default::default()
            },
            true,
        );
        assert!(matches!(full.content,Content::File{paths,..} if paths.as_ref()=="D:\\a\nD:\\b"));
    }

    #[test]
    fn large_results_are_borrowed_and_only_recent_thumbnails_are_retained() {
        const N: usize = 100_000;
        let mut h = History::empty();
        let sample = Clip {
            id: 1,
            text: "图片 1920 × 1080".into(),
            minutes: 0,
            captured_ms: Some(1),
            favorite: false,
            pinned: false,
            content: Content::Photo(Photo::Recorded {
                size: (1920, 1080),
                source: Arc::default(),
            }),
        };
        h.replace_rows(
            (1..=N)
                .map(|id| Clip {
                    id,
                    ..sample.clone()
                })
                .collect(),
            None,
        );
        assert!(matches!(h.visible(), Cow::Borrowed(_)));
        let start = std::time::Instant::now();
        for i in 0..N {
            h.select_index(i);
            assert_eq!(h.selected_index(), Some(i));
            assert_eq!(h.clip(i + 1).unwrap().id, i + 1);
        }
        eprintln!("{N} selections and id lookups in {:?}", start.elapsed());

        let first = Arc::<str>::from("first thumbnail");
        let weak = Arc::downgrade(&first);
        h.set_thumbnail(1, first);
        for id in 2..=THUMBNAIL_LIMIT + 1 {
            h.set_thumbnail(id, id.to_string().into());
        }
        assert_eq!(h.thumbnails.len(), THUMBNAIL_LIMIT);
        assert!(weak.upgrade().is_none());
        assert_eq!(h.thumbnail(2).as_deref(), Some("2"));
        h.set_thumbnail(2, "updated".into());
        assert_eq!(h.thumbnails.len(), THUMBNAIL_LIMIT);
        assert_eq!(h.thumbnail(2).as_deref(), Some("updated"));
        h.replace_rows(vec![sample], None);
        assert!(h.thumbnails.is_empty());
        h.set_thumbnail(2, "stale".into());
        assert!(h.thumbnails.is_empty());
        h.set_thumbnail(1, "only".into());
        h.configure(false, 500);
        assert!(h.thumbnails.is_empty());
    }

    #[test]
    fn sample_order_and_filters_match_the_panels() {
        let mut h = History::sample();
        assert_eq!(ids(&h), [1, 2, 14, 15, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
        assert_eq!(h.selected, Some(2));
        for (filter, expected) in [
            (Filter::Text, vec![1, 14, 3, 5, 6, 7, 10, 12, 13]),
            (Filter::Image, vec![2, 15, 9]),
            (Filter::File, vec![4, 8, 11]),
            (Filter::Favorite, vec![2, 4, 13]),
        ] {
            h.set_filter(filter);
            assert_eq!(h.selected, Some(expected[0]));
            assert_eq!(ids(&h), expected);
        }
        assert_eq!(Filter::Favorite.cycle(true), Filter::All);
        assert_eq!(Filter::All.cycle(false), Filter::Favorite);
    }

    #[test]
    fn unpin_restores_chronological_position() {
        let mut h = History::sample();
        h.apply(3, Action::Pin);
        assert_eq!(&ids(&h)[..3], &[3, 1, 2]);
        h.apply(3, Action::Pin);
        h.apply(1, Action::Pin);
        assert_eq!(&ids(&h)[..8], &[2, 14, 15, 3, 4, 5, 6, 1]);
    }

    #[test]
    fn undo_preserves_id_and_flags_after_filtered_edits() {
        let mut h = History::sample();
        h.set_filter(Filter::Favorite);
        h.apply(4, Action::Pin);
        let old = h.apply(4, Action::Remove).unwrap();
        assert_eq!(h.selected, Some(2));
        h.apply(2, Action::Favorite);
        assert_eq!(ids(&h), vec![13]);
        assert_eq!(h.selected, Some(13));
        h.restore(old.clone());
        h.restore(old.clone());
        assert_eq!(ids(&h), vec![4, 13]);
        assert_eq!(h.clip(4), Some(old));
        assert_eq!(h.selected, Some(4));
    }

    #[test]
    fn search_ignores_tab_and_restores_scroll_and_visible_selection() {
        let mut h = History::sample();
        h.set_filter(Filter::Image);
        h.select_index(2);
        h.start_search(74.0);
        h.set_query("  应用图标.SVG  ");
        assert_eq!(h.query(), "  应用图标.SVG  ");
        assert_eq!(ids(&h), vec![11]);
        h.set_query(r".FIG d:\设计");
        assert_eq!(ids(&h), vec![4]);
        h.set_query("格桑花");
        assert_eq!(ids(&h), vec![14]);
        h.set_query("053297");
        assert!(ids(&h).is_empty());
        assert!(h.selected.is_none());
        h.mask_sensitive = false;
        h.set_query("053297");
        assert_eq!(ids(&h), vec![12]);
        assert_eq!(h.end_search(), Some(74.0));
        assert_eq!(h.selected, Some(9));
        h.start_search(0.0);
        h.apply(9, Action::Remove);
        h.end_search();
        assert_eq!(h.selected, Some(2));
    }

    #[test]
    fn empty_tabs_search_and_undo_keep_selection_in_the_visible_list() {
        let mut h = History::sample();
        h.set_filter(Filter::Favorite);
        for id in [2, 4, 13] {
            h.apply(id, Action::Favorite);
        }
        assert_eq!(h.empty_label(), "暂无收藏");
        assert_eq!(h.selected, None);
        h.start_search(0.0);
        h.set_query("github");
        let removed = h.apply(3, Action::Remove).unwrap();
        assert_eq!(h.empty_label(), "没有匹配的记录");
        assert_eq!(h.selected, None);
        h.set_query("");
        h.select_index(usize::MAX);
        assert_eq!(h.selected, Some(13));
        h.end_search();
        h.restore(removed);
        assert!(h.visible().is_empty());
        assert_eq!(h.selected, None);
        h.set_filter(Filter::All);
        assert_eq!(ids(&h), ids(&History::sample()));
    }

    #[test]
    fn history_limit_preserves_pins_and_favorites() {
        let mut h = History::sample();
        h.limit = 1;
        assert_eq!(ids(&h), vec![1, 2, 14, 4, 13]);
        h.apply(14, Action::Remove);
        assert_eq!(ids(&h), vec![1, 2, 15, 4, 13]);
    }
}
