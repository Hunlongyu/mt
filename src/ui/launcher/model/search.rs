use super::{Catalog, Id, Item, Slot};
use pinyin::ToPinyin;
use std::cmp::Reverse;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    Exact,
    Prefix,
    Contains,
    Subsequence,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Title,
    TitlePinyin,
    Category,
    CategoryPinyin,
    Target,
}

type Relevance = (Match, Field, usize);

fn relevance(value: &str, query: &str, field: Field) -> Option<Relevance> {
    if value == query {
        return Some((Match::Exact, field, 0));
    }
    if value.starts_with(query) {
        return Some((Match::Prefix, field, 0));
    }
    if let Some(start) = value.find(query) {
        return Some((Match::Contains, field, value[..start].chars().count()));
    }
    // Walk Unicode scalars once. Abbreviations like "vsc" and "云盘"
    // can skip punctuation and intervening words without matching backwards.
    // Keep a full path searchable literally, but avoid forming abbreviations
    // across directories and extensions ("VS Code.exe" must not match "codex").
    let fuzzy = if field == Field::Target {
        let base = value.rsplit(['/', '\\']).next()?;
        base.rsplit_once('.').map_or(base, |(stem, _)| stem)
    } else {
        value
    };
    let mut remaining = fuzzy.chars();
    let mut skipped = 0;
    for ch in query.chars() {
        skipped += remaining.position(|candidate| candidate == ch)?;
    }
    Some((Match::Subsequence, field, skipped))
}

fn name_relevance(value: &str, query: &str, field: Field, alias: Field) -> Option<Relevance> {
    let direct = relevance(&value.to_lowercase(), query, field);
    if !query.is_ascii() || value.is_ascii() || matches!(direct, Some((Match::Exact, ..))) {
        return direct;
    }
    let mut full = String::new();
    let mut initials = String::new();
    let mut chinese = false;
    for c in value.chars() {
        if let Some(py) = c.to_pinyin() {
            chinese = true;
            full.push_str(py.plain());
            initials.extend(py.plain().chars().next());
        } else if c.is_alphanumeric() {
            full.extend(c.to_lowercase());
            initials.extend(c.to_lowercase());
        }
    }
    if !chinese {
        return direct;
    }
    [
        direct,
        relevance(&full, query, alias),
        relevance(&initials, query, alias),
    ]
    .into_iter()
    .flatten()
    .min()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub slot: Slot,
    pub version: Id,
}

impl Hit {
    pub fn resolve(self, catalog: &Catalog) -> Option<(&Item, &str)> {
        let group = catalog.group(self.slot.group)?;
        let item = group.slots.get(self.slot.index)?.as_ref()?;
        (item.version == self.version).then_some((item, &group.name))
    }
}

impl Catalog {
    pub fn find(&self, text: &str) -> Vec<Hit> {
        let query = text.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        for group in &self.groups {
            let category =
                name_relevance(&group.name, &query, Field::Category, Field::CategoryPinyin);
            for (index, slot) in group.slots.iter().enumerate() {
                let Some(item) = slot else { continue };
                let best = [
                    name_relevance(&item.title, &query, Field::Title, Field::TitlePinyin),
                    category,
                    relevance(&item.path.to_lowercase(), &query, Field::Target),
                ]
                .into_iter()
                .flatten()
                .min();
                if let Some((kind, field, distance)) = best {
                    let usage = Reverse((item.launches, item.last_used));
                    let hit = Hit {
                        slot: Slot {
                            group: group.id,
                            index,
                        },
                        version: item.version,
                    };
                    results.push(((kind, field, usage, distance), hit));
                }
            }
        }
        // Stable ties retain the user's category and slot order.
        results.sort_by_key(|&(key, _)| key);
        results.into_iter().map(|(_, hit)| hit).collect()
    }
}
