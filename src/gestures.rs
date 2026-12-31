//! Mouse strokes, process rules and the built-in MT bindings. Screen coordinates
//! are physical pixels, with positive Y pointing down.
mod recognizer;
pub mod shortcut;
pub mod storage;
pub use recognizer::{Analysis, record_path, similar_paths};
use serde::{Deserialize, Serialize};

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

pub const TRAIL_RGB: u32 = 0x00a0ff;
pub const MAX_SAMPLES: usize = 4096;
pub const DIRECTIONS: &str = "12346789";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Minimize,
    Bottom,
    Delete,
    Back,
    Forward,
    Cancel,
    Top,
    ToggleMaximize,
    CloseWindow,
    Refresh,
    OpenDirectory,
    CloseTab,
    NewTab,
    Copy,
    Paste,
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    Maximize,
    Restore,
    NoOp,
    Shortcut,
    Open,
}

impl Action {
    pub const ALL: [(Self, &'static str); 24] = [
        (Self::Shortcut, "发送快捷键"),
        (Self::Open, "打开指定目标"),
        (Self::Minimize, "最小化"),
        (Self::Bottom, "滚动到底部"),
        (Self::Delete, "删除"),
        (Self::Back, "后退"),
        (Self::Forward, "前进"),
        (Self::Cancel, "取消"),
        (Self::Top, "滚动到顶部"),
        (Self::ToggleMaximize, "最大化或还原"),
        (Self::CloseWindow, "关闭窗口"),
        (Self::Refresh, "刷新"),
        (Self::OpenDirectory, "打开程序所在文件夹"),
        (Self::CloseTab, "关闭标签页"),
        (Self::NewTab, "新建标签页"),
        (Self::Copy, "复制"),
        (Self::Paste, "粘贴"),
        (Self::VolumeUp, "增大音量"),
        (Self::VolumeDown, "减小音量"),
        (Self::Mute, "静音"),
        (Self::PlayPause, "播放或暂停"),
        (Self::Maximize, "最大化"),
        (Self::Restore, "还原窗口"),
        (Self::NoOp, "无动作"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(a, _)| *a == self).unwrap().1
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub path: String,
    pub action: Action,
    pub process: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

impl Rule {
    pub fn new(path: &str, action: Action, process: &str) -> Result<Self, &'static str> {
        Self::with_value(path, action, process, "")
    }

    pub fn with_value(
        path: &str,
        action: Action,
        process: &str,
        value: &str,
    ) -> Result<Self, &'static str> {
        let mut normalized = String::new();
        for digit in path.trim().chars() {
            if !DIRECTIONS.contains(digit) {
                return Err("请选择八个方向中的一个");
            }
            if !normalized.ends_with(digit) {
                normalized.push(digit);
            }
        }
        if !(1..=15).contains(&normalized.len()) {
            return Err("手势需要 1 到 15 个方向");
        }
        Ok(Self {
            path: normalized,
            action,
            process: process_name(process)?,
            value: match action {
                Action::Shortcut => shortcut::normalize(value)?,
                Action::Open => open_target(value)?,
                _ => String::new(),
            },
        })
    }

    pub fn label(&self) -> String {
        match self.action {
            Action::Shortcut => self.value.clone(),
            Action::Open => format!(
                "打开 {}",
                self.value
                    .rsplit(['/', '\\'])
                    .find(|s| !s.is_empty())
                    .unwrap_or(&self.value)
            ),
            other => other.label().into(),
        }
    }
}

fn open_target(value: &str) -> Result<String, &'static str> {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    if value.is_empty()
        || value.encode_utf16().count() > 4096
        || value.contains('"')
        || value.chars().any(char::is_control)
    {
        return Err("请选择程序、文件或文件夹，或填写完整网址");
    }
    #[cfg(windows)]
    match crate::platform::windows::launcher::parse(value) {
        Ok(crate::platform::windows::launcher::Target::Path(_))
            if std::path::Path::new(value).is_absolute() => {}
        Ok(crate::platform::windows::launcher::Target::Url(url))
            if matches!(url.scheme(), "http" | "https") => {}
        _ => return Err("请使用绝对路径或 HTTP(S) 网址"),
    }
    Ok(value.to_owned())
}

pub fn arrows(path: &str) -> String {
    path.chars()
        .filter_map(|c| DIRECTIONS.find(c).and_then(|i| "↙↓↘←→↖↑↗".chars().nth(i)))
        .collect()
}

pub(crate) fn process_name(s: &str) -> Result<String, &'static str> {
    let s = s.trim();
    if s.encode_utf16().count() > 260
        || s.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || s.chars().any(char::is_control)
    {
        return Err("请填写程序文件名，例如 game.exe");
    }
    Ok(s.to_lowercase())
}

pub fn process_list(s: &str) -> Result<Vec<String>, &'static str> {
    let mut names = Vec::new();
    for part in s.split([',', '，', ';', '；', '\n']) {
        let name = process_name(part)?;
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    if names.len() > 64 {
        return Err("每份程序名单最多 64 项");
    }
    Ok(names)
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub trigger: Trigger,
    pub threshold: u32,
    pub timeout_ms: u32,
    pub trail: bool,
    pub show_name: bool,
    pub strict: bool,
    pub dpi_aware: bool,
    // Never request elevation on startup or on behalf of a file on disk.
    #[serde(skip)]
    pub admin: bool,
    pub suppress_fullscreen: bool,
    pub excluded: Vec<String>,
    pub allowed: Vec<String>,
    pub rules: Vec<Rule>,
}

impl Default for Config {
    fn default() -> Self {
        use Action::*;
        let mut rules: Vec<_> = [
            ("1", Minimize),
            ("2", Bottom),
            ("3", Delete),
            ("4", Back),
            ("6", Forward),
            ("7", Cancel),
            ("8", Top),
            ("9", ToggleMaximize),
            ("26", CloseWindow),
            ("39", Refresh),
            ("86", OpenDirectory),
        ]
        .into_iter()
        .map(|(key, action)| Rule::new(key, action, "").unwrap())
        .collect();
        for browser in ["chrome.exe", "msedge.exe"] {
            rules.push(Rule::new("26", CloseTab, browser).unwrap());
        }
        Self {
            enabled: false,
            trigger: Trigger::Right,
            threshold: 20,
            timeout_ms: 1000,
            trail: true,
            show_name: true,
            strict: true,
            dpi_aware: true,
            admin: false,
            suppress_fullscreen: true,
            excluded: Vec::new(),
            allowed: Vec::new(),
            rules,
        }
    }
}

impl Config {
    pub fn effective_threshold(&self, scale: f32) -> u32 {
        if self.dpi_aware {
            (self.threshold as f32 * scale.clamp(1.0, 8.0)).round() as u32
        } else {
            self.threshold
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.admin && (!self.enabled || self.trigger != Trigger::Right) {
            return Err("管理员窗口支持需要启用右键手势");
        }
        for list in [&self.excluded, &self.allowed] {
            if list.len() > 64 || process_list(&list.join(","))? != *list {
                return Err("程序名单格式无效");
            }
        }
        if !(5..=200).contains(&self.threshold) {
            return Err("分段阈值应为 5 到 200 像素");
        }
        if self.timeout_ms != 0 && !(200..=10000).contains(&self.timeout_ms) {
            return Err("停顿时间应为 200 到 10000 毫秒，填 0 关闭");
        }
        if self.enabled && self.rules.is_empty() {
            return Err("启用前请至少添加一条手势");
        }
        let mut seen = HashSet::new();
        let mut apps = std::collections::HashMap::new();
        for rule in &self.rules {
            if Rule::with_value(&rule.path, rule.action, &rule.process, &rule.value)? != *rule {
                return Err("手势规则内容无效");
            }
            if !seen.insert((&rule.process, &rule.path)) {
                return Err("该程序已有相同方向的手势");
            }
            let count = apps.entry(&rule.process).or_insert(0);
            *count += 1;
            if *count > if rule.process.is_empty() { 128 } else { 64 } {
                return Err("全局最多 128 条规则，每个程序最多 64 条");
            }
        }
        if apps.keys().filter(|p| !p.is_empty()).count() > 64 {
            return Err("最多为 64 个程序单独配置手势");
        }
        Ok(())
    }

    pub(crate) fn restriction(&self, name: &str) -> Option<&'static str> {
        if self.excluded.iter().any(|p| p == name) {
            Some("程序在排除名单中")
        } else if !self.allowed.is_empty() && !self.allowed.iter().any(|p| p == name) {
            Some("程序不在允许名单中")
        } else {
            None
        }
    }

    fn in_scope(&self, name: &str, fullscreen: bool) -> bool {
        !name.is_empty()
            && !(fullscreen && self.suppress_fullscreen)
            && self.restriction(name).is_none()
    }

    pub fn permits(&self, process: &str, fullscreen: bool) -> bool {
        let name = process.to_lowercase();
        self.in_scope(&name, fullscreen)
            && self
                .rules
                .iter()
                .any(|rule| rule.process.is_empty() || rule.process == name)
    }

    pub(crate) fn binding(&self, key: &str, name: &str) -> Option<&Rule> {
        self.rules
            .iter()
            .filter(|r| r.path == key && (r.process.is_empty() || r.process == name))
            .max_by_key(|r| !r.process.is_empty())
    }

    #[cfg(test)]
    pub fn analyze(&self, points: &[Point], process: &str) -> Analysis {
        self.analyze_at(points, process, self.threshold).0
    }

    pub(crate) fn analyze_at(
        &self,
        points: &[Point],
        process: &str,
        threshold: u32,
    ) -> (Analysis, Option<&Rule>) {
        let name = process.to_lowercase();
        let eligible = self
            .rules
            .iter()
            .filter(|r| r.process.is_empty() || r.process == name);
        self.evaluate(points, threshold, eligible)
    }

    fn evaluate<'a>(
        &self,
        points: &[Point],
        threshold: u32,
        eligible: impl Iterator<Item = &'a Rule> + Clone,
    ) -> (Analysis, Option<&'a Rule>) {
        // An application override (including "no action") must stay in the
        // candidate set; removing its direction could activate a shorter prefix.
        let mut result =
            recognizer::analyze(points, threshold, eligible.clone().map(|r| r.path.as_str()));
        let Some(key) = result.path.as_deref() else {
            return (result, None);
        };
        let Some(rule) = eligible
            .filter(|r| r.path == key)
            .max_by_key(|r| !r.process.is_empty())
        else {
            return (result, None);
        };
        // Even if the user removes the refresh binding and turns off strict
        // matching, a visible V reversal must never fall back to Delete.
        if key == "3"
            && (rule.action == Action::Delete
                || (rule.action == Action::Shortcut && rule.value.ends_with("Delete")))
            && recognizer::started_refresh(points, f64::from(threshold))
        {
            result.path = None;
            result.reason = "右上回折未完成";
        } else if self.strict
            && (matches!(
                rule.action,
                Action::Delete | Action::CloseWindow | Action::CloseTab | Action::Open
            ) || (rule.action == Action::Shortcut && shortcut::sensitive(&rule.value)))
            && !recognizer::precise_match(points, threshold, key, result.score)
        {
            result.path = None;
            result.reason = "轨迹不够明确，已阻止敏感操作";
        }
        let accepted = result.path.is_some().then_some(rule);
        (result, accepted)
    }

    #[cfg(test)]
    pub fn identify(&self, points: &[Point], process: &str) -> Option<&Rule> {
        self.identify_at(points, process, self.threshold)
    }

    #[cfg(test)]
    pub fn identify_at(&self, points: &[Point], process: &str, threshold: u32) -> Option<&Rule> {
        self.analyze_at(points, process, threshold).1
    }
}

/// Compiled once per input service. Target process names are already lowercase.
/// Keep indexes into the immutable configuration instead of cloning rules.
pub(crate) struct Matcher {
    config: Config,
    global: Vec<usize>,
    programs: HashMap<String, Vec<usize>>,
}

impl Matcher {
    pub(crate) fn new(config: Config) -> Self {
        let mut global = Vec::new();
        let mut programs = HashMap::<String, Vec<usize>>::new();
        for (index, rule) in config.rules.iter().enumerate() {
            if rule.process.is_empty() {
                global.push(index);
            } else {
                programs
                    .entry(rule.process.clone())
                    .or_default()
                    .push(index);
            }
        }
        Self {
            config,
            global,
            programs,
        }
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    pub(crate) fn permits(&self, name: &str, fullscreen: bool) -> bool {
        self.config.in_scope(name, fullscreen)
            && (!self.global.is_empty() || self.programs.contains_key(name))
    }

    pub(crate) fn identify_at(
        &self,
        points: &[Point],
        name: &str,
        threshold: u32,
    ) -> Option<&Rule> {
        let eligible = self
            .global
            .iter()
            .chain(self.programs.get(name).into_iter().flatten())
            .map(|&i| &self.config.rules[i]);
        self.config.evaluate(points, threshold, eligible).1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Click,
    Stroke,
    Cancelled,
}

/// Keep physical click slop separate from the recognition threshold. Once
/// dragging, neither an unknown shape nor a timeout may open a context menu.
pub struct Stroke {
    pub points: Vec<Point>,
    last_move: Instant,
    expired: Option<Outcome>,
    dragging: bool,
}

impl Stroke {
    pub fn begin(at: Point, now: Instant) -> Self {
        let mut points = Vec::with_capacity(MAX_SAMPLES);
        points.push(at);
        Self {
            points,
            last_move: now,
            expired: None,
            dragging: false,
        }
    }

    pub fn outcome(&self) -> Outcome {
        self.expired.unwrap_or(if self.dragging {
            Outcome::Stroke
        } else {
            Outcome::Click
        })
    }

    pub fn cancel(&mut self) {
        self.expired = Some(Outcome::Cancelled);
    }

    pub fn expire(&mut self, now: Instant, timeout_ms: u32) {
        if self.expired.is_none()
            && timeout_ms > 0
            && now.duration_since(self.last_move) >= Duration::from_millis(timeout_ms.into())
        {
            self.expired = Some(if self.dragging {
                Outcome::Cancelled
            } else {
                Outcome::Click
            });
        }
    }

    pub fn sample(&mut self, at: Point, now: Instant, timeout_ms: u32) {
        self.expire(now, timeout_ms);
        if self.expired.is_some() {
            return;
        }
        let distance = |p: Point| (at.x as f64 - p.x as f64).hypot(at.y as f64 - p.y as f64);
        if distance(*self.points.last().unwrap()) < 2.0 {
            return;
        }
        if self.points.len() >= MAX_SAMPLES {
            self.cancel();
            return;
        }
        self.dragging |= distance(self.points[0]) >= 5.0;
        self.last_move = now;
        self.points.push(at);
    }
}

#[cfg(test)]
mod tests;
