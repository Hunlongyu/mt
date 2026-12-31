//! Launcher data is independent of the Qt profile. Loading is strictly a
//! JSON operation: paths in launch entries need not exist or be reachable.
use super::super::{HoverEffect, TabAnimation, TabSpeed};
use super::{Catalog, slot_count};
use crate::{
    data::atomic,
    launcher_layout::{MAX, MIN},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

use crate::data::files::LAUNCHER as FILE;
const BACKUP: &str = "launcher-rust.json.bak";
const LEGACY_BACKUP: &str = "launcher-rust.v1.json.bak";
const IMPORT_BACKUP: &str = "launcher-rust.before-import.json.bak";
const V2_BACKUP: &str = "launcher-rust.v2.json.bak";
const VERSION: u32 = 3;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const CONFLICT: &str = "启动面板文件已被其他程序更改，请重新加载后再保存";

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub catalog: Catalog,
    #[serde(default)]
    pub theme: Theme,
    pub hover: HoverEffect,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tab_animation: TabAnimation,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tab_speed: TabSpeed,
    pub opacity: u8,
    #[serde(default)]
    pub activation: crate::ui::activation::Activation,
    #[serde(default)]
    pub favicons: bool,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<T> {
    version: u32,
    state: T,
}

pub struct Store {
    root: PathBuf,
    revision: blake3::Hash,
    legacy: Option<&'static str>,
}

impl Store {
    pub fn load(root: &Path) -> Result<(Self, State), String> {
        fs::create_dir_all(root).map_err(|_| "无法创建启动面板数据目录")?;
        let path = root.join(FILE);
        let (bytes, state, legacy) = match read(&path) {
            Ok(bytes) => {
                let (state, legacy) = State::decode(&bytes)?;
                (bytes, state, legacy)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                for backup in [BACKUP, LEGACY_BACKUP, V2_BACKUP, IMPORT_BACKUP] {
                    if root
                        .join(backup)
                        .try_exists()
                        .map_err(|_| "无法检查启动面板备份")?
                    {
                        return Err(format!("启动面板文件缺失，请检查备份 {backup}"));
                    }
                }
                let state = State {
                    catalog: Catalog::empty(),
                    theme: Theme::default(),
                    hover: HoverEffect::Particles,
                    tab_animation: TabAnimation::default(),
                    tab_speed: TabSpeed::default(),
                    opacity: 95,
                    activation: Default::default(),
                    favicons: false,
                };
                let bytes = state.encode()?;
                stage(root, &bytes)?
                    .persist_noclobber(&path)
                    .map_err(|_| "无法创建启动面板文件，已保留已有文件")?;
                (bytes, state, None)
            }
            Err(_) => return Err("无法读取启动面板文件，已保留原文件".into()),
        };
        let store = Self {
            root: root.to_owned(),
            revision: blake3::hash(&bytes),
            legacy,
        };
        Ok((store, state))
    }

    pub fn save(&mut self, state: &State) -> Result<(), String> {
        self.commit(state, false)
    }

    pub fn save_import(&mut self, state: &State) -> Result<(), String> {
        self.commit(state, true)
    }

    fn commit(&mut self, state: &State, import: bool) -> Result<(), String> {
        let bytes = state.encode()?;
        let path = self.root.join(FILE);
        // The primary's file identity changes on replacement. Lock a stable
        // sibling across comparison, backup and commit, releasing it on drop.
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("launcher-rust.lock"))
            .map_err(|_| "无法打开启动面板写入锁")?;
        lock.try_lock()
            .map_err(|_| "启动面板文件正在写入，请稍后重试")?;
        let current = read(&path).map_err(|_| "无法核对启动面板文件，已取消保存")?;
        if blake3::hash(&current) != self.revision {
            return Err(CONFLICT.into());
        }
        if bytes == current {
            return Ok(());
        }
        let next = stage(&self.root, &bytes)?;
        let backup = stage(&self.root, &current)?;
        // Other editors need not honor MT's lock. Recheck after staging.
        if read(&path).as_deref().ok() != Some(current.as_slice()) {
            return Err(CONFLICT.into());
        }
        // Preserve the previous version independently of the rotating backup. Opening a legacy
        // file alone never upgrades it. Interrupted upgrades can be retried.
        if let Some(backup_name) = self.legacy {
            let legacy = self.root.join(backup_name);
            match read(&legacy) {
                Ok(saved) if saved == current => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    stage(&self.root, &current)?
                        .persist_noclobber(legacy)
                        .map_err(|_| "无法备份旧版启动面板，已取消升级")?;
                }
                _ => return Err(format!("无法核对旧版备份 {backup_name}，已取消升级")),
            }
        }
        if import {
            stage(&self.root, &current)?
                .persist(self.root.join(IMPORT_BACKUP))
                .map_err(|_| "无法备份当前配置，已取消导入")?;
        }
        backup
            .persist(self.root.join(BACKUP))
            .map_err(|_| "备份启动面板文件失败，已取消保存")?;
        next.persist(path)
            .map_err(|_| "无法替换启动面板文件，已保留备份")?;
        self.revision = blake3::hash(&bytes);
        self.legacy = None;
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    atomic::read(path, MAX_BYTES)
}

fn stage(root: &Path, bytes: &[u8]) -> Result<NamedTempFile, String> {
    atomic::stage(root, bytes).map_err(|_| "写入启动面板临时文件失败".into())
}

impl State {
    fn decode(bytes: &[u8]) -> Result<(Self, Option<&'static str>), String> {
        let mut document = serde_json::from_slice::<Document<State>>(bytes)
            .map_err(|_| "启动面板文件损坏或格式不兼容，已保留原文件")?;
        if !matches!(document.version, 1 | 2 | VERSION) {
            return Err("不支持此启动面板文件版本，已保留原文件".into());
        }
        document.state.validate()?;
        // Only discard the old resize snapshot once both layouts agree.
        document.state.catalog.before_fit = None;
        let legacy = match document.version {
            1 => Some(LEGACY_BACKUP),
            2 => Some(V2_BACKUP),
            _ => None,
        };
        if document.version == 1
            && document.state.catalog.items().any(|item| {
                item.options != super::Options::default()
                    || item.launches != 0
                    || item.last_used != 0
            })
        {
            return Err("旧版启动面板文件包含未知配置，已保留原文件".into());
        }
        Ok((document.state, legacy))
    }

    pub fn import(path: &Path) -> Result<Self, String> {
        let bytes = read(path).map_err(|_| "无法读取配置文件或文件超过 16 MB")?;
        Self::decode(&bytes).map(|(state, _)| state)
    }

    pub fn export(&self, path: &Path) -> Result<(), String> {
        let filename = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("无效的配置文件名")?
            .to_lowercase();
        if !filename.ends_with(".json")
            || filename.contains(':')
            || crate::data::files::RESERVED.contains(&filename.as_str())
        {
            return Err("请另选 JSON 文件，不能覆盖 MT 的工作配置".into());
        }
        let dir = path.parent().ok_or("无效的导出目录")?;
        stage(dir, &self.encode()?)?
            .persist(path)
            .map_err(|_| "导出失败，请检查文件是否只读或被占用")?;
        Ok(())
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(&Document {
            version: VERSION,
            state: self,
        })
        .map_err(|_| "无法编码启动面板数据")?;
        if bytes.len() > MAX_BYTES {
            return Err("启动面板文件超过 16 MB，未保存".into());
        }
        Ok(bytes)
    }

    fn validate(&self) -> Result<(), String> {
        self.activation.validate()?;
        if !(30..=100).contains(&self.opacity) {
            return Err("启动面板不透明度应为 30% 至 100%".into());
        }
        let catalog = &self.catalog;
        let entries = validate_grid(catalog)?;
        if let Some(original) = &catalog.before_fit {
            if original.before_fit.is_some()
                || original.configured != catalog.configured
                || original.shape == catalog.shape
            {
                return Err("启动面板原始布局无效".into());
            }
            if original.groups.len() > catalog.groups.len() || validate_grid(original)? != entries {
                return Err("启动面板原始布局与当前数量不一致".into());
            }
            // Reflow is deterministic except for the independently selected
            // tab. Refuse a snapshot that could drop edits on the next resize.
            let mut projected = (**original).clone();
            // Historical snapshots mapped coordinates without trimming gaps.
            projected.remap_slots(catalog.shape, false);
            if projected.groups != catalog.groups || projected.next_id != catalog.next_id {
                return Err("启动面板原始布局与当前内容不一致".into());
            }
        }
        Ok(())
    }
}

fn validate_grid(catalog: &Catalog) -> Result<usize, &'static str> {
    for (cols, rows) in [catalog.shape, catalog.configured] {
        if !(MIN..=MAX).contains(&cols) || !(MIN..=MAX).contains(&rows) {
            return Err("启动面板网格大小无效");
        }
    }
    if catalog.group(catalog.current).is_none() || catalog.next_id > usize::MAX / 2 {
        return Err("启动面板当前分类或编号无效");
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut valid_id = |id| id > 0 && id < catalog.next_id && ids.insert(id);
    // Use the same Unicode scalar count as NSH's input max_length.
    let valid_text = |s: &str, max: usize| {
        !s.is_empty() && s == s.trim() && !s.contains('\0') && s.chars().count() <= max
    };
    for group in &catalog.groups {
        if !valid_id(group.id)
            || !valid_text(&group.name, 256)
            || !names.insert(&group.name)
            || group.slots.len() != slot_count(catalog.shape)
        {
            return Err("启动面板分类或槽位无效");
        }
        for item in group.slots.iter().flatten() {
            if !valid_id(item.version)
                || !valid_text(&item.title, 256)
                || !valid_text(&item.path, 32767)
                || [
                    &item.options.args,
                    &item.options.work_dir,
                    &item.options.icon,
                ]
                .iter()
                .any(|s| s.contains('\0') || s.chars().count() > 32767)
            {
                return Err("启动项编号、名称、路径或参数无效");
            }
        }
    }
    Ok(ids.len() - catalog.groups.len())
}

#[cfg(test)]
mod tests;
