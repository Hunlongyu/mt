//! No caller supplies a replacement destination or backup path. Both are
//! fixed relatives of the verified running executable.
use super::Result;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr::null,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    ReplaceFileW,
};

pub(super) const PREFIX: &str = ".mt-update-";
pub(super) const RANDOM: usize = 24;
pub(super) const HELPER: &str = "mt-update.exe";
pub(super) const BACKUP: &str = "mt.exe.bak";
pub(super) const DOWNLOAD: &str = "download.tmp";
pub(super) const INVALID: &str = "更新文件或安装路径不符合要求";
const MAX_SIZE: usize = 128 * 1024 * 1024;

pub(super) fn check(bytes: &[u8], expected: &str) -> Result<()> {
    if bytes.len() > MAX_SIZE || !amd64_gui(bytes) {
        return Err("需要 Windows x64 的 MT 程序".into());
    }
    if !nsh_updater::sha256(bytes).eq_ignore_ascii_case(expected) {
        return Err("更新文件的 SHA-256 校验失败".into());
    }
    Ok(())
}

fn amd64_gui(bytes: &[u8]) -> bool {
    let Some(offset) = bytes
        .get(60..64)
        .and_then(|v| v.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        return false;
    };
    let Some(header) = bytes.get(offset as usize..) else {
        return false;
    };
    // PE signature, AMD64 COFF executable (not a DLL), PE32+ and GUI subsystem.
    bytes.starts_with(b"MZ")
        && offset >= 64
        && header.len() >= 94
        && header.starts_with(b"PE\0\0\x64\x86")
        && header[22] & 2 != 0
        && header[23] & 0x20 == 0
        && header[24..26] == [0x0b, 0x02]
        && header[92..94] == [2, 0]
}

pub(super) fn current() -> Result<PathBuf> {
    let exe = env::current_exe().map_err(|_| INVALID)?;
    if linked(&exe)? {
        return Err(INVALID.into());
    }
    fs::canonicalize(exe).map_err(|_| INVALID.into())
}

fn linked(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path).map_err(|_| INVALID)?;
    Ok(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

pub(super) fn install_dir(path: &Path) -> Result<&Path> {
    if path
        .file_name()
        .is_none_or(|name| !name.eq_ignore_ascii_case("mt.exe"))
    {
        return Err("请将程序命名为 mt.exe 后再更新".into());
    }
    path.parent().ok_or_else(|| INVALID.into())
}

pub(super) fn staging<'a>(helper: &'a Path, installed: &Path) -> Result<&'a Path> {
    let dir = helper.parent().ok_or(INVALID)?;
    let id = dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(PREFIX))
        .ok_or(INVALID)?;
    if helper.file_name().is_none_or(|name| name != HELPER)
        || dir.parent() != Some(install_dir(installed)?)
        || id.len() != RANDOM
        || !id.bytes().all(|c| c.is_ascii_alphanumeric())
        || linked(dir)?
    {
        return Err(INVALID.into());
    }
    Ok(dir)
}

/// Deny rename and deletion of both directory roots during the transaction.
pub(super) fn pin(dir: &Path) -> Result<File> {
    let handle = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir)
        .map_err(|_| "无法打开更新目录")?;
    let meta = handle.metadata().map_err(|_| INVALID)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(INVALID.into());
    }
    Ok(handle)
}

/// A live read handle prevents concurrent writes and renames. Do not follow
/// a junction, symlink, or a second hard link to an unrelated file.
pub(super) fn open(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| format!("无法读取更新文件（{e}）"))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the information belongs to this open handle, not a fresh lookup.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_SIZE as u64)
    {
        return Err(INVALID.into());
    }
    Ok(file)
}

pub(super) fn read(mut file: &File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|_| INVALID)?;
    Ok(bytes)
}

pub(super) fn verify(path: &Path, hash: &str) -> Result<File> {
    let file = open(path)?;
    check(&read(&file)?, hash)?;
    Ok(file)
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)
        .map_err(|e| format!("无法创建更新文件（{e}）"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("无法写入更新文件（{e}）"))
}

pub(super) fn replace(target: &Path, source: &Path) -> Result<()> {
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let target = wide(target);
    let source = wide(source);
    // SAFETY: both paths are local, NUL terminated and stay live for the
    // call. ReplaceFile preserves the target's ACL and never falls back to
    // a cross-volume copy. An independent verified backup is already pinned.
    if unsafe { ReplaceFileW(target.as_ptr(), source.as_ptr(), null(), 0, null(), null()) } == 0 {
        return Err(format!("无法替换程序（{}）", io::Error::last_os_error()));
    }
    Ok(())
}
