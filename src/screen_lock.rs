//! Settings and password verification for the optional MT privacy curtain.
use crate::data::atomic::Profile;
use crate::{clips::Prefs, platform::windows::lock_password};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const DEFAULT_HOTKEY: &str = "Alt+L";
pub(crate) const MIN_SIZE: u16 = 12;
pub(crate) const MAX_SIZE: u16 = 72;
pub(crate) const MAX_TEXT: usize = 80;

pub(crate) fn unlock_hint(hotkey: &str, password: bool) -> String {
    if password {
        "输入密码后按回车解锁".to_owned()
    } else {
        format!("按回车或 {hotkey} 解锁")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TextStyle {
    #[default]
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl TextStyle {
    pub(crate) fn bold(self) -> bool {
        matches!(self, Self::Bold | Self::BoldItalic)
    }

    pub(crate) fn italic(self) -> bool {
        matches!(self, Self::Italic | Self::BoldItalic)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TextColor {
    #[default]
    White,
    Blue,
    Mint,
    Gold,
    Pink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Display {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blackout: bool,
    pub text: String,
    pub style: TextStyle,
    pub size: u16,
    pub color: TextColor,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            blackout: false,
            text: String::new(),
            style: TextStyle::default(),
            size: 16,
            color: TextColor::default(),
        }
    }
}

impl Display {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self
            .text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            return Err("锁屏文字不能包含换行或控制字符");
        }
        if self.text.chars().count() > MAX_TEXT {
            return Err("锁屏文字最多 80 个字符");
        }
        if !(MIN_SIZE..=MAX_SIZE).contains(&self.size) {
            return Err("锁屏字号应为 12–72");
        }
        Ok(())
    }
}

// Require an explicit unlock mode on disk. A missing or malformed verifier
// must never silently select the password-free mode.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Unlock {
    Shortcut {},
    Password { salt: [u8; 16], verifier: [u8; 32] },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub enabled: bool,
    pub paused: bool,
    pub hotkey: String,
    #[serde(default, skip_serializing_if = "Display::is_default")]
    pub display: Display,
    unlock: Unlock,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            paused: false,
            hotkey: DEFAULT_HOTKEY.to_owned(),
            display: Display::default(),
            unlock: Unlock::Shortcut {},
        }
    }
}

pub(crate) fn valid_password(password: &str) -> bool {
    (1..=128).contains(&password.len()) && password.bytes().all(|c| c.is_ascii_alphanumeric())
}

impl Config {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.hotkey.len() > 64 || self.hotkey.chars().any(char::is_control) {
            return Err("锁屏快捷键无效");
        }
        Prefs::validate_hotkey(&self.hotkey).map_err(|_| "锁屏快捷键无效或与面板操作冲突")?;
        self.display.validate()
    }

    pub(crate) fn requires_password(&self) -> bool {
        matches!(self.unlock, Unlock::Password { .. })
    }

    pub(crate) fn set_password(&mut self, password: Option<&str>) -> Result<(), &'static str> {
        self.unlock = match password {
            None => Unlock::Shortcut {},
            Some(password) => {
                if !valid_password(password) {
                    return Err("锁屏密码应为 1–128 位英文字母或数字");
                }
                let salt = lock_password::salt()?;
                let verifier = *lock_password::derive(password, &salt)?;
                Unlock::Password { salt, verifier }
            }
        };
        Ok(())
    }

    pub(crate) fn verify(&self, password: &str) -> Result<bool, &'static str> {
        let Unlock::Password { salt, verifier } = &self.unlock else {
            return Ok(false);
        };
        // Hash::from wraps the saved bytes without hashing them. Its comparison
        // with a 32-byte array is constant-time. The candidate is zeroed on drop.
        Ok(valid_password(password)
            && blake3::Hash::from(*verifier) == *lock_password::derive(password, salt)?)
    }
}

use crate::data::files::SCREEN_LOCK as FILE;
const BACKUP: &str = "screen-lock-rust.json.bak";
const INVALID: &str = "锁屏配置损坏或版本不支持，已停用锁屏并保留原文件";
const WRITE: &str = "无法写入锁屏配置，已保留原设置";
const CONFLICT: &str = "锁屏配置已被外部修改，请重启 MT 后再编辑";
const MAX_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    config: Config,
}

#[derive(Clone)]
pub(crate) struct Store {
    root: PathBuf,
    revision: Option<blake3::Hash>,
}

const PROFILE: Profile = Profile {
    file: FILE,
    backup: Some(BACKUP),
    lock: "screen-lock-rust.lock",
    limit: MAX_BYTES,
    write_error: WRITE,
    busy: "锁屏配置正在写入，请稍后重试",
    conflict: CONFLICT,
};

fn read(root: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    PROFILE.load(root, INVALID, "锁屏配置缺失，已保留备份，请先检查备份文件")
}

impl Store {
    pub(crate) fn load(root: &Path) -> Result<(Self, Config), &'static str> {
        let bytes = read(root)?;
        let config = if let Some(data) = &bytes {
            let doc: Document = serde_json::from_slice(data).map_err(|_| INVALID)?;
            if doc.version != 1 || doc.config.validate().is_err() {
                return Err(INVALID);
            }
            doc.config
        } else {
            Config::default()
        };
        Ok((
            Self {
                root: root.to_owned(),
                revision: bytes.as_deref().map(blake3::hash),
            },
            config,
        ))
    }

    pub(crate) fn save(&mut self, config: &Config) -> Result<(), &'static str> {
        config.validate()?;
        if self.revision.is_none() && config == &Config::default() {
            return if read(&self.root)?.is_none() {
                Ok(())
            } else {
                Err(CONFLICT)
            };
        }
        let data = serde_json::to_vec_pretty(&Document {
            version: 1,
            config: config.clone(),
        })
        .map_err(|_| WRITE)?;
        PROFILE.save(&self.root, &mut self.revision, &data)
    }
}

#[cfg(test)]
mod tests;
