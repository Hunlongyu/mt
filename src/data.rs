//! Choose the data directory once for every module in the same MT process.
pub(crate) mod atomic;

use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

/// Live configuration names are reserved even when the user selects another
/// data directory for export. The owning modules still define their formats.
pub(crate) mod files {
    pub const PORTABLE: &str = "settings.json";
    pub const LAUNCHER: &str = "launcher-rust.json";
    pub const CLIPBOARD: &str = "clipboard-rust.json";
    pub const GESTURES: &str = "gestures-rust.json";
    pub const SCREEN_LOCK: &str = "screen-lock-rust.json";
    pub const UPDATES: &str = "updates.json";
    pub const RESERVED: [&str; 8] = [
        PORTABLE,
        // Keep the 0.1.x catalog and recovery journal intact across upgrades.
        "launcher.json",
        "launcher-settings-rollback.json",
        LAUNCHER,
        CLIPBOARD,
        GESTURES,
        SCREEN_LOCK,
        UPDATES,
    ];
}

pub(crate) fn root() -> Result<PathBuf, String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let exe = env::current_exe().map_err(|_| "无法确定程序路径")?;
    let dir = exe.parent().ok_or("无法确定程序目录")?;
    data_dir(args, dir, env::var_os("LOCALAPPDATA"))
}

fn data_dir(args: Vec<OsString>, exe: &Path, local: Option<OsString>) -> Result<PathBuf, String> {
    if let Some(path) = explicit_dir(args)? {
        return Ok(path);
    }
    default_dir(exe, local)
}

pub(crate) fn explicit_dir(args: Vec<OsString>) -> Result<Option<PathBuf>, String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            return args
                .next()
                .filter(|s| !s.is_empty() && !s.to_string_lossy().starts_with("--"))
                .map(PathBuf::from)
                .map(Some)
                .ok_or_else(|| "请指定数据目录".into());
        }
        if let Some(value) = arg.to_str().and_then(|v| v.strip_prefix("--data-dir=")) {
            return if value.is_empty() {
                Err("请指定数据目录".into())
            } else {
                Ok(Some(value.into()))
            };
        }
    }
    Ok(None)
}

pub(crate) fn default_dir(exe: &Path, local: Option<OsString>) -> Result<PathBuf, String> {
    let portable = exe.join(files::PORTABLE);
    if portable.try_exists().map_err(|_| "无法检查便携配置")? {
        let bytes = fs::read(portable).map_err(|_| "便携配置无法读取")?;
        if !serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| v.is_object()) {
            return Err("便携配置损坏，已保留原文件".into());
        }
        return Ok(exe.into());
    }
    let base = PathBuf::from(
        local
            .filter(|p| !p.is_empty())
            .ok_or("无法确定本机应用数据目录")?,
    );
    let current = base.join("dev.hly.com").join("mt");
    let legacy = base.join("HunlongyuDevelopment").join("mt");
    if !current.try_exists().map_err(|_| "无法检查数据目录")? && legacy.is_dir() {
        Ok(legacy)
    } else {
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_directory_wins_and_corrupt_portable_never_falls_back() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::write(dir.join("settings.json"), b"{").unwrap();
        assert!(data_dir(vec![], dir, Some("local".into())).is_err());
        assert_eq!(
            data_dir(vec!["--data-dir".into(), "other".into()], dir, None).unwrap(),
            PathBuf::from("other")
        );
        assert!(data_dir(vec!["--data-dir".into()], dir, None).is_err());
    }
}
