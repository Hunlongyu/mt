use crate::data::atomic::Profile;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::fs;
use std::path::PathBuf;

const INVALID: &str = "无法读取更新设置，已暂停自动检查并保留原文件";
const WRITE: &str = "无法保存更新设置";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    auto_check: bool,
}

#[derive(Clone)]
pub(crate) struct Store {
    pub root: PathBuf,
    revision: Option<blake3::Hash>,
}

const PROFILE: Profile = Profile {
    file: crate::data::files::UPDATES,
    backup: None,
    lock: "updates.lock",
    limit: 4096,
    write_error: WRITE,
    conflict: "更新设置已被其他程序修改，请重新启动 MT",
    busy: "更新设置正在保存，请稍后重试",
};

impl Store {
    pub fn load(root: PathBuf) -> Result<(Self, bool), &'static str> {
        let bytes = PROFILE.load(&root, INVALID, INVALID)?;
        let enabled = match &bytes {
            None => true,
            Some(data) => {
                let doc: Document = serde_json::from_slice(data).map_err(|_| INVALID)?;
                if doc.version != 1 {
                    return Err(INVALID);
                }
                doc.auto_check
            }
        };
        Ok((
            Self {
                root,
                revision: bytes.as_deref().map(blake3::hash),
            },
            enabled,
        ))
    }

    pub fn save(&mut self, auto_check: bool) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(&Document {
            version: 1,
            auto_check,
        })
        .map_err(|_| WRITE)?;
        PROFILE.save(&self.root, &mut self.revision, &bytes)
    }
}

#[test]
fn update_settings_default_save_conflict_and_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let load = || Store::load(dir.path().to_owned());
    let (mut a, default) = load().unwrap();
    assert!(default);
    let mut b = a.clone();
    a.save(false).unwrap();
    assert!(!load().unwrap().1);
    assert!(b.save(true).is_err());
    a.save(true).unwrap();
    assert!(load().unwrap().1);
    let file = dir.path().join("updates.json");
    fs::write(&file, b"{").unwrap();
    assert!(load().is_err() && a.save(false).is_err());
    assert_eq!(fs::read(file).unwrap(), b"{");
}
