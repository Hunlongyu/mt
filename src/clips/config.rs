use crate::data::atomic;
use nsh_core::desktop::Shortcut;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub enabled: bool,
    pub paused: bool,
    pub paste_on_confirm: bool,
    pub admin_paste: bool,
    pub suppress_fullscreen: bool,
    pub center_fallback: bool,
    pub hover_preview: bool,
    pub space_preview: bool,
    pub preview_left: bool,
    pub mask_sensitive: bool,
    pub display_limit: usize,
    pub storage_limit: usize,
    pub opacity: u8,
    pub hotkey: String,
    pub open_key: String,
    pub open_mouse: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            enabled: true,
            paused: false,
            paste_on_confirm: true,
            admin_paste: false,
            suppress_fullscreen: true,
            center_fallback: false,
            hover_preview: true,
            space_preview: true,
            preview_left: true,
            mask_sensitive: true,
            display_limit: 500,
            storage_limit: 1000,
            opacity: 95,
            hotkey: "Alt+C".into(),
            open_key: "O".into(),
            open_mouse: "middle".into(),
        }
    }
}

impl Prefs {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=100_000).contains(&self.storage_limit)
            || !(1..=self.storage_limit).contains(&self.display_limit)
        {
            return Err("显示条数应在 1 到存储上限之间，最多 100000 条".into());
        }
        if !(50..=100).contains(&self.opacity) {
            return Err("不透明度应为 50% 至 100%".into());
        }
        if !self.open_key.is_empty()
            && (self.open_key.len() != 1 || !super::OPEN_KEYS.contains(&self.open_key))
        {
            return Err("打开按键应为未占用的单个英文字母".into());
        }
        if !matches!(self.open_mouse.as_str(), "middle" | "right" | "none") {
            return Err("请选择鼠标打开方式".into());
        }
        Self::validate_hotkey(&self.hotkey)
    }

    // Both panels use the same recorder. Their configurable shortcuts are
    // compared together after both drafts have been edited.
    pub(crate) fn validate_hotkey(hotkey: &str) -> Result<(), String> {
        let Ok(key) = Shortcut::parse(hotkey, false) else {
            return Err("唤起快捷键无效".into());
        };
        if !(key.alt || key.ctrl || key.meta || key.shift)
            || [
                "Ctrl+,",
                "Ctrl+F",
                "Ctrl+D",
                "Ctrl+P",
                "Shift+Tab",
                "Shift+Enter",
                "Shift+1",
                "Shift+2",
                "Shift+3",
                "Shift+4",
                "Shift+5",
            ]
            .iter()
            .any(|s| Shortcut::parse(s, false).is_ok_and(|k| k == key))
        {
            return Err("请使用带修饰键且不与其他面板冲突的快捷键".into());
        }
        Ok(())
    }
}

/// Keep the new database and preferences independent of every Qt schema.
/// Tests without a data root never probe a portable or local profile.
pub struct Profile {
    pub root: Option<PathBuf>,
    pub prefs: Prefs,
    source: Option<Vec<u8>>,
}

use crate::data::files::CLIPBOARD as SETTINGS;
const FILE: atomic::Profile = atomic::Profile {
    file: SETTINGS,
    lock: "clipboard-rust.json.lock",
    backup: None,
    limit: 1024 * 1024,
    write_error: "无法写入剪贴板配置，请检查目录权限和可用空间",
    conflict: "剪贴板配置已在外部更改，请重启 MT 后再保存",
    busy: "剪贴板配置正忙，请稍后重试",
};

impl Profile {
    pub fn from_root(root: Option<PathBuf>) -> Result<Self, String> {
        match root {
            Some(root) => Self::load(root),
            None => Ok(Self {
                root: None,
                prefs: Prefs::default(),
                source: None,
            }),
        }
    }

    fn load(root: PathBuf) -> Result<Self, String> {
        let source = FILE.load(&root, "无法读取剪贴板配置，已停止记录", FILE.conflict)?;
        let prefs = match source.as_deref() {
            Some(bytes) => serde_json::from_slice::<Prefs>(bytes)
                .map_err(|_| "剪贴板配置损坏，已停止记录并保留原文件")?,
            None => Prefs::default(),
        };
        prefs.validate()?;
        Ok(Self {
            root: Some(root),
            prefs,
            source,
        })
    }

    /// Publish defaults only after the worker has opened and counted the
    /// existing database. A crash or a failed snapshot must leave a missing
    /// file missing so the next startup repeats the safety check.
    pub(super) fn ensure_retention(
        &mut self,
        saved: usize,
        protect: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        let missing = self.source.is_none();
        let limit = self.prefs.storage_limit;
        if saved > 100_000 {
            return Err("现有历史超过存储上限，已保留原库并停止记录".into());
        }
        if saved < limit || (saved == limit && !missing) {
            if missing {
                self.save(self.prefs.clone())?;
            }
            return Ok(None);
        }
        protect()?;
        // Do not silently enable long-term retention after losing preferences.
        // Leave room for a normal batch of new copies once recording is resumed.
        let capacity = (saved + Prefs::default().storage_limit).min(100_000);
        self.save(Prefs {
            storage_limit: capacity,
            paused: true,
            ..self.prefs.clone()
        })?;
        Ok(Some(if saved == capacity {
            "已独立备份，历史已满，暂停记录。恢复记录后将按上限清理旧条目。".to_owned()
        } else {
            format!(
                "已独立备份并保留 {saved} 条普通记录，记录已暂停。请核对存储上限（{capacity} 条）后恢复记录。"
            )
        }))
    }

    pub(super) fn save(&mut self, prefs: Prefs) -> Result<(), String> {
        let root = self.root.as_deref().ok_or("未指定剪贴板数据目录")?;
        self.source = Some(save(root, &prefs, self.source.as_deref())?);
        self.prefs = prefs;
        Ok(())
    }
}

fn save(root: &Path, prefs: &Prefs, source: Option<&[u8]>) -> Result<Vec<u8>, String> {
    prefs.validate()?;
    let mut json = match source {
        Some(bytes) => serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(bytes)
            .map_err(|_| "剪贴板配置损坏，已保留原文件")?,
        None => Default::default(),
    };
    let updated = serde_json::to_value(prefs).map_err(|_| "无法编码剪贴板配置")?;
    json.extend(updated.as_object().ok_or("无效的剪贴板配置")?.clone());
    let bytes = serde_json::to_vec_pretty(&json).map_err(|_| "保存剪贴板配置失败")?;
    FILE.save(root, &mut source.map(blake3::hash), &bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_preferences_at_the_limit_require_protection_and_a_full_library_stays_paused() {
        let dir = tempfile::tempdir().unwrap();
        let load = || Profile::load(dir.path().into()).unwrap();
        assert!(
            load()
                .ensure_retention(1000, || Err("blocked".into()))
                .is_err()
        );
        assert!(!dir.path().join(SETTINGS).exists());
        assert!(load().ensure_retention(100_001, || panic!()).is_err());
        assert!(!dir.path().join(SETTINGS).exists());
        assert!(
            load()
                .ensure_retention(100_000, || Ok(()))
                .unwrap()
                .is_some()
        );
        let mut reopened = load();
        assert!(reopened.prefs.paused);
        assert_eq!(reopened.prefs.storage_limit, 100_000);
        assert!(
            reopened
                .ensure_retention(100_000, || panic!())
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn profile_is_independent_and_refuses_broken_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let file = path.join(SETTINGS);
        fs::write(&file, r#"{"paused":true,"extra":1}"#).unwrap();
        let mut profile = Profile::load(path.into()).unwrap();
        let mut p = profile.prefs.clone();
        assert!(p.paused);
        p.opacity = 84;
        profile.save(p.clone()).unwrap();
        assert_eq!(Profile::load(path.into()).unwrap().prefs, p);
        assert!(fs::read_to_string(&file).unwrap().contains("extra"));
        fs::write(&file, r#"{"paused":false}"#).unwrap();
        assert!(profile.save(p.clone()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"paused":false}"#);
        fs::remove_file(&file).unwrap();
        assert!(profile.save(p.clone()).is_err());
        assert!(!file.exists());
        fs::write(&file, "broken").unwrap();
        assert!(Profile::load(path.into()).is_err());
        assert!(profile.save(p).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "broken");
    }
}
