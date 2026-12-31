//! Parsing and validation do not probe files. Only explicit activation runs
//! the Shell action. The icon worker reads local targets separately.
use std::{
    ffi::OsStr,
    fs,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr::null,
};
use url::Url;
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_BAD_EXE_FORMAT,
            ERROR_BAD_NET_NAME, ERROR_BAD_NETPATH, ERROR_CANCELLED, ERROR_DIRECTORY,
            ERROR_DLL_NOT_FOUND, ERROR_ELEVATION_REQUIRED, ERROR_EXE_MACHINE_TYPE_MISMATCH,
            ERROR_FILE_NOT_FOUND, ERROR_FILENAME_EXCED_RANGE, ERROR_INVALID_DRIVE,
            ERROR_INVALID_NAME, ERROR_NETWORK_ACCESS_DENIED, ERROR_NETWORK_UNREACHABLE,
            ERROR_NO_ASSOCIATION, ERROR_NOT_READY, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION,
            GetLastError, SetLastError,
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            Environment::ExpandEnvironmentStringsW,
            SystemInformation::GetSystemDirectoryW,
            WindowsProgramming::GetPrivateProfileStringW,
        },
        UI::{
            Shell::{
                ILCreateFromPathW, ILFree, SE_ERR_ACCESSDENIED, SE_ERR_ASSOCINCOMPLETE,
                SE_ERR_DLLNOTFOUND, SE_ERR_FNF, SE_ERR_NOASSOC, SE_ERR_PNF, SE_ERR_SHARE,
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
                SHOpenFolderAndSelectItems, ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::w,
};

mod inspect;
mod options;
mod running;
pub(crate) use inspect::{health, local_attributes};
pub(crate) use options::{command, is_app, validate_options};
pub(crate) use running::{running_program_paths, running_programs, running_targets};

const MAX_WIDE: usize = 32_767;
const PATH_HINT: &str = "请填写完整路径、HTTP(S) 网址或协议链接";
const URL_HINT: &str = "请填写有效的 HTTP(S) 网址";
const PROTOCOL_HINT: &str = "请填写有效的应用协议链接";
const TOO_LONG: &str = "路径或网址过长";

#[derive(Debug, PartialEq)]
pub(crate) enum Target {
    Path(PathBuf),
    Url(Url),
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

// URLs never pass through path expansion, including any %XX escapes.
fn expand(path: &str) -> Result<String, String> {
    if !path.contains('%') {
        return Ok(path.to_owned());
    }
    let input = wide(OsStr::new(path));
    let mut buf = vec![0; MAX_WIDE];
    // SAFETY: input is terminated and buf has the stated capacity in WCHARs.
    let n = unsafe { ExpandEnvironmentStringsW(input.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
        as usize;
    if n == 0 || n > buf.len() {
        return Err("无法展开路径中的环境变量".into());
    }
    String::from_utf16(&buf[..n - 1]).map_err(|_| PATH_HINT.into())
}

fn system_tool(name: &str) -> Result<PathBuf, String> {
    // Resolve names like notepad.exe strictly inside the system directory.
    // The launcher's working directory and PATH are not search locations.
    let mut buf = [0; 260];
    // SAFETY: the buffer is writable for the given number of WCHARs.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err("请填写程序完整路径".into());
    }
    let dir = String::from_utf16(&buf[..n]).map_err(|_| PATH_HINT)?;
    Ok(Path::new(&dir).join(name))
}

fn www(text: &str) -> bool {
    text.get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case("www."))
}

fn web_url(text: &str) -> Result<Url, String> {
    let prefixed;
    let url = if www(text) {
        prefixed = format!("https://{text}");
        &prefixed
    } else {
        text
    };
    // Url::parse also accepts inputs such as "https:example.org" and
    // backslashes. Require an explicit, non-empty authority instead.
    let (scheme, rest) = url.split_once("://").ok_or(URL_HINT)?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || rest.starts_with('/')
        || url.contains(['\\', '"'])
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(URL_HINT.into());
    }
    let parsed = Url::parse(url).map_err(|_| URL_HINT)?;
    if !parsed.has_host() || parsed.host_str() == Some("www.") {
        return Err(URL_HINT.into());
    }
    if parsed.as_str().len() >= MAX_WIDE {
        return Err(TOO_LONG.into());
    }
    Ok(parsed)
}

// Custom protocols are allowed only as explicit entries. Never feed a URI
// through environment expansion or a command interpreter. A .url shortcut
// must still contain an ordinary web URL.
fn protocol(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| PROTOCOL_HINT)?;
    let scheme = url.scheme();
    if matches!(
        scheme,
        "file"
            | "ftp"
            | "shell"
            | "javascript"
            | "vbscript"
            | "data"
            | "blob"
            | "about"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "mshta"
            | "ms-msdt"
            | "ms-appinstaller"
            | "search"
            | "search-ms"
            | "ms-search"
            | "ms-officecmd"
    ) {
        return Err("不支持此协议".into());
    }
    let body = &text[scheme.len() + 1..];
    let malformed = body.is_empty()
        || body.starts_with(['?', '#'])
        || body.starts_with('/') && !url.has_host()
        || text.contains(['\\', '<', '>', '|'])
        || text.chars().any(char::is_whitespace)
        || !url.username().is_empty()
        || url.password().is_some()
        || (scheme == "mailto" && (url.has_host() || !url.path().contains('@')));
    if malformed {
        return Err(PROTOCOL_HINT.into());
    }
    for (i, _) in text.match_indices('%') {
        let byte = text
            .get(i + 1..i + 3)
            .and_then(|s| u8::from_str_radix(s, 16).ok());
        if byte.is_none_or(|byte| byte.is_ascii_control() || byte == b'"') {
            return Err(PROTOCOL_HINT.into());
        }
    }
    if url.as_str().len() >= MAX_WIDE {
        return Err(TOO_LONG.into());
    }
    Ok(url)
}

fn unquote(target: &str) -> Result<&str, String> {
    let value = target.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    if value.is_empty() || value.contains('"') || value.chars().any(char::is_control) {
        return Err(PATH_HINT.into());
    }
    if value.encode_utf16().count() >= MAX_WIDE {
        return Err(TOO_LONG.into());
    }
    Ok(value)
}

pub(crate) fn parse(target: &str) -> Result<Target, String> {
    let value = unquote(target)?;
    if www(value) {
        return web_url(value).map(Target::Url);
    }
    if let Some((scheme, _)) = value.split_once(':')
        && scheme.len() > 1
    {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            return web_url(value).map(Target::Url);
        }
        return protocol(value).map(Target::Url);
    }
    parse_path(value, true).map(Target::Path)
}

fn parse_path(value: &str, system_names: bool) -> Result<PathBuf, String> {
    let path = expand(value)?.replace('/', "\\");
    if path.chars().any(char::is_control) || path.contains(['"', '*', '?', '<', '>', '|']) {
        return Err(PATH_HINT.into());
    }
    let file = Path::new(&path);
    if system_names && !path.contains(['\\', ':']) && extension_is(file, "exe") {
        return system_tool(&path);
    }
    if !absolute(&path) {
        return Err(PATH_HINT.into());
    }
    Ok(PathBuf::from(path))
}

fn absolute(path: &str) -> bool {
    let file = Path::new(path);
    let Some(Component::Prefix(prefix)) = file.components().next() else {
        return false;
    };
    let valid = match prefix.kind() {
        Prefix::Disk(_) => !path[2..].contains(':'),
        Prefix::UNC(_, _) => !path.contains(':'),
        _ => false,
    };
    valid && file.is_absolute()
}

pub(crate) fn validate(target: &str) -> Result<(), String> {
    parse(target).map(drop)
}

fn extension_is(path: &Path, expected: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

// Internet shortcuts contain a second, untrusted URI. Open the checked URL
// directly instead of asking the .url association to interpret the file again.
pub(super) fn internet_shortcut(path: &Path) -> Result<Url, String> {
    let name = wide(path.as_os_str());
    let mut buf = vec![0; MAX_WIDE + 1];
    // SAFETY: the INI section, key and absolute filename are terminated. The
    // output buffer is writable and a null default means the empty string.
    let n = unsafe {
        GetPrivateProfileStringW(
            w!("InternetShortcut"),
            w!("URL"),
            null(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            name.as_ptr(),
        )
    } as usize;
    if n == 0 || n >= MAX_WIDE {
        return Err("网址快捷方式无效".into());
    }
    web_url(&String::from_utf16(&buf[..n]).map_err(|_| URL_HINT)?)
}

// COM initialization belongs to one thread. The private marker prevents
// constructing a guard without initializing COM or moving one across threads.
pub(super) struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl Apartment {
    pub(super) fn enter() -> Result<Self, String> {
        // SAFETY: on the invoking worker only. Both S_OK and S_FALSE acquire
        // a COM initialization count that Drop releases on this same thread.
        let mode = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        if unsafe { CoInitializeEx(null(), mode as u32) } < 0 {
            return Err("无法初始化启动服务".into());
        }
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: only constructed by a successful CoInitializeEx in enter().
        unsafe { CoUninitialize() }
    }
}

fn metadata(path: &Path) -> Result<fs::Metadata, String> {
    fs::metadata(path).map_err(|e| error(e.raw_os_error().unwrap_or(0) as u32, 0))
}

/// Run on a worker. Explorer selects the item itself, including a .lnk,
/// without interpreting a command line or following a shortcut.
pub(crate) fn reveal(target: &str) -> Result<(), String> {
    let Target::Path(path) = parse(target)? else {
        return Err("网址和协议链接没有所在文件夹".into());
    };
    metadata(&path)?;
    let _com = Apartment::enter()?;
    let value = wide(path.as_os_str());
    // SAFETY: the PIDL belongs to this call. A null child array with a count
    // of zero selects the given absolute PIDL in its parent folder.
    let selected = unsafe {
        let item = ILCreateFromPathW(value.as_ptr());
        if item.is_null() {
            return Err("无法定位此项目".into());
        }
        let ok = SHOpenFolderAndSelectItems(item, 0, null(), 0) >= 0;
        ILFree(item);
        ok
    };
    selected
        .then_some(())
        .ok_or_else(|| "无法打开所在文件夹".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenMode {
    PreferExisting,
    AlwaysLaunch,
}

impl OpenMode {
    pub(crate) fn for_options(args: &str, work_dir: &str, admin: bool) -> Self {
        if !admin && args.is_empty() && work_dir.trim().is_empty() {
            Self::PreferExisting
        } else {
            Self::AlwaysLaunch
        }
    }
}

pub(crate) fn open_with(
    target: &str,
    args: &str,
    work_dir: &str,
    admin: bool,
    files: &[PathBuf],
) -> Result<(), String> {
    let mode = OpenMode::for_options(args, work_dir, admin);
    open_with_mode(target, args, work_dir, admin, files, mode)
}

/// Run on a worker. Elevation applies to this launch only, through Windows UAC.
pub(crate) fn open_with_mode(
    target: &str,
    args: &str,
    work_dir: &str,
    admin: bool,
    files: &[PathBuf],
    mode: OpenMode,
) -> Result<(), String> {
    let _com = Apartment::enter()?;
    let plan = options::prepare(target, args, work_dir, admin, files)?;
    if let Target::Url(url) = &plan.target
        && let Some(reason) = inspect::protocol_issue(url)
    {
        return Err(reason);
    }
    if mode == OpenMode::PreferExisting && files.is_empty() && running::activate(&plan.target)? {
        return Ok(());
    }
    let directory = plan.directory.as_ref().map(|dir| wide(dir.as_os_str()));
    let parameters = (!plan.args.is_empty()).then(|| wide(OsStr::new(&plan.args)));
    let file = match &plan.target {
        Target::Path(path) => wide(path.as_os_str()),
        Target::Url(url) => wide(OsStr::new(url.as_str())),
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if admin { w!("runas") } else { w!("open") },
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ref().map_or(null(), |args| args.as_ptr()),
        lpDirectory: directory.as_ref().map_or(null(), |dir| dir.as_ptr()),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: all string pointers remain valid until the synchronous shell
    // call completes. ShellExecuteExW gets a separate file and argument tail.
    unsafe {
        SetLastError(0);
        if ShellExecuteExW(&mut info) == 0 {
            return Err(error(GetLastError(), info.hInstApp as usize as u32));
        }
    }
    Ok(())
}

fn error(code: u32, shell: u32) -> String {
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_DRIVE | ERROR_DIRECTORY => {
            "目标不存在，请检查完整路径"
        }
        ERROR_ACCESS_DENIED | ERROR_NETWORK_ACCESS_DENIED | ERROR_ACCESS_DISABLED_BY_POLICY => {
            "没有权限打开此目标"
        }
        ERROR_CANCELLED => "已取消启动",
        ERROR_NO_ASSOCIATION => "没有可用的关联程序",
        ERROR_ELEVATION_REQUIRED => "该程序需要管理员权限",
        ERROR_BAD_EXE_FORMAT | ERROR_EXE_MACHINE_TYPE_MISMATCH => "程序格式无效或不兼容",
        ERROR_BAD_NETPATH | ERROR_BAD_NET_NAME | ERROR_NETWORK_UNREACHABLE => "网络路径不可用",
        ERROR_NOT_READY => "设备尚未就绪",
        ERROR_FILENAME_EXCED_RANGE => TOO_LONG,
        ERROR_INVALID_NAME => PATH_HINT,
        ERROR_DLL_NOT_FOUND => "程序缺少依赖库",
        ERROR_SHARING_VIOLATION => "文件正被占用",
        _ => match shell {
            SE_ERR_FNF | SE_ERR_PNF => "目标不存在，请检查完整路径",
            SE_ERR_NOASSOC | SE_ERR_ASSOCINCOMPLETE => "没有可用的关联程序",
            SE_ERR_ACCESSDENIED => "没有权限打开此目标",
            SE_ERR_DLLNOTFOUND => "程序缺少依赖库",
            SE_ERR_SHARE => "文件正被占用",
            _ if code != 0 => return format!("启动失败（系统错误 {code}）"),
            _ => "无法打开此目标",
        },
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_spaces_and_unicode_and_strip_balanced_quotes() {
        for (input, expected) in [
            (r#"  "D:/我的文档/草稿 1.txt"  "#, r"D:\我的文档\草稿 1.txt"),
            (r"C:\Program Files\MT\mt.exe", r"C:\Program Files\MT\mt.exe"),
            (
                r"\\server\share\我的快捷方式.lnk",
                r"\\server\share\我的快捷方式.lnk",
            ),
            (r"D:\", r"D:\"),
        ] {
            assert_eq!(parse(input), Ok(Target::Path(expected.into())));
        }
        assert!(validate(r"Z:\尚未连接的磁盘\应用程序.exe").is_ok());
        for invalid in [
            "",
            "  ",
            r#"C:\Bad"name.exe"#,
            r#""C:\tool.exe" /arg"#,
            r"C:relative.exe",
            r"\not-absolute",
            r"bin\tool.exe",
            "notepad.exe test.txt",
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device",
            r"C:\doc:stream",
            r"C:\*.txt",
            "C:\\foo\0bar",
            "C:\\first\nC:\\second",
        ] {
            assert!(validate(invalid).is_err(), "{invalid:?}");
        }
        assert_eq!(validate(&"a".repeat(MAX_WIDE)), Err(TOO_LONG.into()));
    }

    #[test]
    fn expansion_is_path_only_and_plain_tools_never_search_the_current_directory() {
        let Target::Path(tool) = parse("NOTEPAD.EXE").unwrap() else {
            panic!()
        };
        assert!(tool.is_absolute());
        assert_eq!(tool.file_name().unwrap(), "NOTEPAD.EXE");
        assert!(
            tool.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .eq_ignore_ascii_case("System32")
        );
        let expanded = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("Fonts");
        assert_eq!(parse(r#""%SystemRoot%\Fonts""#), Ok(Target::Path(expanded)));
        assert!(validate(r"%MT_UNKNOWN_ENV_551639%\tool.exe").is_err());
    }

    #[test]
    fn web_and_application_links_preserve_escapes_and_never_expand_paths() {
        for (input, expected) in [
            ("www.example.org", "https://www.example.org/"),
            ("HTTP://Example.org:80/path", "http://example.org/path"),
            ("steam://open/main", "steam://open/main"),
            ("vscode://file/C:/My%20File", "vscode://file/C:/My%20File"),
            ("mailto:a@example.org", "mailto:a@example.org"),
            ("ms-settings:display", "ms-settings:display"),
            (
                "https://example.org/a%20b?x=1&y=2#c",
                "https://example.org/a%20b?x=1&y=2#c",
            ),
        ] {
            let Target::Url(url) = parse(input).unwrap() else {
                panic!()
            };
            assert_eq!(url.as_str(), expected);
        }
        for invalid in [
            "file:///C:/tool.exe",
            "shell:AppsFolder",
            "javascript:alert(1)",
            "data:,text",
            "ftp://example.org",
            "ms-msdt:/id",
            "cmd://launch",
            "mailto:a@example.org?subject=%0aBcc",
            "steam://",
            "steam://open/%22foo",
            "vscode://file/%SystemRoot%/test",
            "steam://user:password@example.org",
            "vscode://file/C:/with space",
            "vscode://file/C:/bad%2",
            r"vscode://file\path",
            "http:example.org",
            "http:///example.org",
            r"https:\\example.org",
            "https://",
            "https://one example.org",
            "www.",
        ] {
            assert!(validate(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn missing_targets_and_unsafe_internet_shortcuts_stop_before_shell_execution() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("链接.URL");
        assert_eq!(
            open_with(path.to_str().unwrap(), "", "", false, &[]),
            Err(error(ERROR_FILE_NOT_FOUND, 0))
        );
        fs::write(&path, "[InternetShortcut]\r\nURL=javascript:alert(1)\r\n").unwrap();
        assert_eq!(internet_shortcut(&path), Err(URL_HINT.into()));
        let valid = temp.path().join("test.url");
        fs::write(&valid, "[InternetShortcut]\r\nURL=https://example.org/\r\n").unwrap();
        assert_eq!(
            internet_shortcut(&valid).unwrap().as_str(),
            "https://example.org/"
        );
    }

    #[test]
    fn distinguishes_win32_errors_from_legacy_shell_codes() {
        assert_eq!(error(ERROR_CANCELLED, SE_ERR_ACCESSDENIED), "已取消启动");
        assert_eq!(error(ERROR_ACCESS_DENIED, 0), "没有权限打开此目标");
        assert_eq!(error(ERROR_NO_ASSOCIATION, 0), error(0, SE_ERR_NOASSOC));
        // Both constants are 32 but come from different APIs.
        assert_ne!(
            error(ERROR_SHARING_VIOLATION, 0),
            error(0, SE_ERR_DLLNOTFOUND)
        );
    }
}
