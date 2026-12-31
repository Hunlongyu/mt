//! Configuration is separate from clipboard history and launcher state.
use super::Config;
use crate::data::atomic::Profile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::data::files::GESTURES as FILE;
const BACKUP: &str = "gestures-rust.json.bak";
const CONFLICT: &str = "手势配置已被外部修改，请重启 MT 后再编辑";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const INVALID: &str = "手势配置损坏或版本不支持，已停用并保留原文件";
const WRITE: &str = "无法写入手势配置，已保留原设置";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    config: Config,
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    revision: Option<blake3::Hash>,
}

const PROFILE: Profile = Profile {
    file: FILE,
    backup: Some(BACKUP),
    lock: "gestures-rust.lock",
    limit: MAX_BYTES,
    write_error: WRITE,
    busy: "手势配置正在写入，请稍后重试",
    conflict: CONFLICT,
};

fn read(root: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    PROFILE.load(root, INVALID, "手势配置缺失，已保留备份，请先检查备份文件")
}

impl Store {
    pub fn load(root: PathBuf) -> Result<(Self, Config), &'static str> {
        let bytes = read(&root)?;
        let config = match bytes.as_deref() {
            Some(bytes) => {
                let doc: Document = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
                if doc.version != 1 {
                    return Err(INVALID);
                }
                doc.config.validate().map_err(|_| INVALID)?;
                doc.config
            }
            None => Config::default(),
        };
        Ok((
            Self {
                root,
                revision: bytes.as_deref().map(blake3::hash),
            },
            config,
        ))
    }

    pub fn save(&mut self, config: &Config) -> Result<(), &'static str> {
        config.validate()?;
        let data = serde_json::to_vec_pretty(&Document {
            version: 1,
            config: config.clone(),
        })
        .map_err(|_| WRITE)?;
        if data.len() > MAX_BYTES {
            return Err("手势配置过大，请减少规则");
        }
        PROFILE.save(&self.root, &mut self.revision, &data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gestures::{Action, Rule};
    use std::fs;

    #[test]
    fn saves_custom_rules_but_never_grants_elevation_on_restart() {
        let d = tempfile::tempdir().unwrap();
        let (mut store, mut config) = Store::load(d.path().into()).unwrap();
        config
            .rules
            .push(Rule::with_value("48", Action::Shortcut, "App.exe", "ctrl+shift+t").unwrap());
        config
            .rules
            .push(Rule::with_value("64", Action::Open, "", "https://example.org/").unwrap());
        config.enabled = true;
        config.admin = true;
        config.strict = false;
        config.allowed.push("app.exe".to_owned());
        store.save(&config).unwrap();
        config.admin = false;
        let (mut second, loaded) = Store::load(d.path().into()).unwrap();
        assert_eq!(config, loaded);
        config.enabled = false;
        store.save(&config).unwrap();
        assert!(second.save(&loaded).is_err());
        assert_eq!(Store::load(d.path().into()).unwrap().1, config);
        assert_eq!(
            serde_json::from_slice::<Document>(&fs::read(d.path().join(BACKUP)).unwrap())
                .unwrap()
                .config,
            loaded
        );
    }

    #[test]
    fn unreadable_and_invalid_rules_never_replace_the_file() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(FILE);
        let mut config = Config::default();
        config.rules[0].path = "X".into();
        for bytes in [
            vec![b'{'],
            serde_json::to_vec(&Document { version: 1, config }).unwrap(),
        ] {
            fs::write(&path, &bytes).unwrap();
            assert!(Store::load(d.path().into()).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }
}
