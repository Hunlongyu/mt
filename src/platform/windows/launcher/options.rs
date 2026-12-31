//! Resolve only on activation or inspection. An editor, drag preview or menu must not
//! traverse a network location or ask the Shell to load a shortcut.
use super::*;
use windows::Win32::{
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
    UI::Shell::{IShellLinkDataList, IShellLinkW, SLDF_RUNAS_USER, SLGP_RAWPATH, ShellLink},
};
use windows_core::{HSTRING, Interface};

const ONLY_APP: &str = "仅程序、批处理脚本及其快捷方式支持启动选项或接收文件";
const BAD_LINK: &str = "无法读取快捷方式，请检查目标程序";
const BAD_DIR: &str = "请填写工作目录的完整路径";
const LONG_COMMAND: &str = "启动命令过长，请减少参数或文件数量";

pub(super) struct Plan {
    pub target: Target,
    pub args: String,
    pub directory: Option<PathBuf>,
}

fn app(target: &Target) -> bool {
    matches!(target, Target::Path(p) if executable(p) || batch(p) || extension_is(p, "lnk"))
}

pub(super) fn executable(path: &Path) -> bool {
    extension_is(path, "exe") || extension_is(path, "com")
}

fn batch(path: &Path) -> bool {
    extension_is(path, "bat") || extension_is(path, "cmd")
}

pub(crate) fn is_app(target: &str) -> bool {
    parse(target).is_ok_and(|target| app(&target))
}

pub(super) fn directory(value: &str) -> Result<Option<PathBuf>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    unquote(value)
        .and_then(|path| parse_path(path, false))
        .map(Some)
        .map_err(|_| BAD_DIR.into())
}

fn check_args(args: &str, target: &Target) -> Result<(), String> {
    let Target::Path(path) = target else {
        return if args.is_empty() {
            Ok(())
        } else {
            Err(ONLY_APP.into())
        };
    };
    if args.contains(['\0', '\r', '\n']) {
        return Err("启动参数不能含有换行或空字符".into());
    }
    // Include the two quotes around the executable and the separating space.
    let width = path.as_os_str().encode_wide().count() + 3 + args.encode_utf16().count();
    if batch(path) {
        // The Shell hands a batch file to cmd. Quoting does not suppress all
        // expansion, and %* or %~1 can strip quotes again inside the script.
        // Refuse metacharacters even in quoted or dropped arguments.
        let unsafe_text = |text: &str| {
            text.contains(['%', '!', '^', '&', '|', '<', '>', '(', ')'])
                || text.chars().any(char::is_control)
        };
        if unsafe_text(&path.to_string_lossy()) || unsafe_text(args) {
            return Err("批处理路径和参数不能包含 % ! ^ & | < > ( ) 或控制字符".into());
        }
        if !balanced(args) || !args.matches('"').count().is_multiple_of(2) {
            return Err("请先补全批处理参数中的引号".into());
        }
        // Leave space for the interpreter and its switches.
        if width > 8_191 - 260 {
            return Err(LONG_COMMAND.into());
        }
    }
    if !args.is_empty() && width >= MAX_WIDE {
        return Err(LONG_COMMAND.into());
    }
    Ok(())
}

fn checked(target: &str, args: &str, work_dir: &str, advanced: bool) -> Result<Plan, String> {
    let target = parse(target)?;
    if advanced && !app(&target) {
        return Err(ONLY_APP.into());
    }
    check_args(args, &target)?;
    Ok(Plan {
        target,
        args: args.into(),
        directory: directory(work_dir)?,
    })
}

pub(crate) fn validate_options(
    target: &str,
    args: &str,
    work_dir: &str,
    admin: bool,
) -> Result<(), String> {
    checked(
        target,
        args,
        work_dir,
        admin || !args.is_empty() || !work_dir.trim().is_empty(),
    )
    .map(drop)
}

fn append(tail: &mut String, value: &str) {
    if !value.is_empty() {
        if !tail.is_empty() {
            tail.push(' ');
        }
        tail.push_str(value);
    }
}

// A validated Windows path cannot contain a quote. Double trailing
// backslashes so that they don't escape the closing quote, e.g. a drive root.
fn quoted(path: &str) -> String {
    let trailing = path.len() - path.trim_end_matches('\\').len();
    format!("\"{path}{}\"", "\\".repeat(trailing))
}

/// Display/copy only. The launch path is never recovered by splitting this.
pub(crate) fn command(target: &str, args: &str) -> String {
    let mut command = quoted(unquote(target).unwrap_or(target.trim()));
    append(&mut command, args);
    command
}

fn balanced(args: &str) -> bool {
    let mut quoted = false;
    let mut escaped = false;
    for c in args.chars() {
        if c == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = c == '\\' && !escaped;
    }
    !quoted
}

fn append_files(args: &mut String, files: &[PathBuf]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    if !balanced(args) {
        return Err("请先补全启动参数中的引号".into());
    }
    let mut width = args.encode_utf16().count();
    for file in files {
        let path = file.to_str().ok_or("无法读取拖入文件的路径")?;
        // Treat a filename containing %NAME% literally. Only a configured
        // target or working directory participates in environment expansion.
        if !absolute(path) || path.contains('"') || path.chars().any(char::is_control) {
            return Err("拖入文件的路径无效".into());
        }
        let arg = quoted(path);
        width += arg.encode_utf16().count() + usize::from(!args.is_empty());
        if width >= MAX_WIDE {
            return Err(LONG_COMMAND.into());
        }
        append(args, &arg);
    }
    Ok(())
}

fn string(buffer: &[u16]) -> Result<String, String> {
    let end = buffer.iter().position(|&c| c == 0).ok_or(BAD_LINK)?;
    String::from_utf16(&buffer[..end]).map_err(|_| BAD_LINK.into())
}

pub(super) struct Link {
    // Packaged applications and virtual Shell items may have no file path.
    pub target: Option<PathBuf>,
    pub args: String,
    pub work_dir: String,
    pub elevated: bool,
}

pub(super) fn read_link(path: &Path) -> Result<Link, String> {
    let mut buffer = vec![0; MAX_WIDE + 1];
    // SAFETY: the worker owns a COM apartment. The link and all buffers live
    // until their last synchronous call. No interactive Resolve is requested.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|_| BAD_LINK)?;
        link.cast::<IPersistFile>()
            .and_then(|file| file.Load(&HSTRING::from(path.as_os_str()), STGM_READ))
            .map_err(|_| BAD_LINK)?;
        link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .map_err(|_| BAD_LINK)?;
        let target = parse_path(&string(&buffer)?, false).ok();
        buffer.fill(0);
        link.GetArguments(&mut buffer).map_err(|_| BAD_LINK)?;
        let args = string(&buffer)?;
        buffer.fill(0);
        link.GetWorkingDirectory(&mut buffer)
            .map_err(|_| BAD_LINK)?;
        let work_dir = string(&buffer)?;
        let elevated = link
            .cast::<IShellLinkDataList>()
            .and_then(|data| data.GetFlags())
            .map_or(true, |flags| flags & SLDF_RUNAS_USER.0 as u32 != 0);
        Ok(Link {
            target,
            args,
            work_dir,
            elevated,
        })
    }
}

// Leave plain shortcuts to the Shell. With extra options, check the actual
// executable before appending arguments or requesting elevation.
fn shortcut(plan: &mut Plan) -> Result<(), String> {
    let Target::Path(path) = &plan.target else {
        return Err(BAD_LINK.into());
    };
    let mut link = read_link(path)?;
    let target = link.target.ok_or(BAD_LINK)?;
    if !(executable(&target) || batch(&target)) || !metadata(&target)?.is_file() {
        return Err(ONLY_APP.into());
    }
    plan.target = Target::Path(target);
    append(&mut link.args, &plan.args);
    plan.args = link.args;
    if plan.directory.is_none() {
        plan.directory = directory(&link.work_dir)?;
    }
    Ok(())
}

pub(super) fn prepare(
    target: &str,
    args: &str,
    work_dir: &str,
    admin: bool,
    files: &[PathBuf],
) -> Result<Plan, String> {
    let advanced = admin || !args.is_empty() || !work_dir.trim().is_empty() || !files.is_empty();
    let mut plan = checked(target, args, work_dir, advanced)?;
    let Target::Path(path) = &plan.target else {
        return Ok(plan);
    };
    if !metadata(path)?.is_file() {
        return if advanced {
            Err(ONLY_APP.into())
        } else {
            Ok(plan)
        };
    }
    if extension_is(path, "url") {
        plan.target = Target::Url(internet_shortcut(path)?);
        return Ok(plan);
    }
    if advanced && extension_is(path, "lnk") {
        shortcut(&mut plan)?;
    }
    append_files(&mut plan.args, files)?;
    check_args(&plan.args, &plan.target)?;
    if let Some(dir) = &plan.directory {
        if !metadata(dir)
            .map_err(|e| format!("工作目录不可用。{e}"))?
            .is_dir()
        {
            return Err("工作目录必须是文件夹".into());
        }
    } else if let Target::Path(path) = &plan.target
        && (executable(path) || batch(path))
    {
        plan.directory = path.parent().map(Path::to_path_buf);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menus_and_editor_classify_without_probing_the_disk() {
        assert!(is_app(r"Z:\未连接\程序.EXE"));
        assert!(is_app(r#""D:\含 空格\程序.Lnk""#));
        assert!(is_app(r"Z:\未连接\脚本.CMD"));
        assert!(is_app(r"Z:\未连接\脚本.bat"));
        assert!(is_app(r"Z:\未连接\程序.com"));
        assert!(validate_options("notepad.exe", "/a", "%SystemRoot%", true).is_ok());
        for value in [
            r"C:\说明.txt",
            r"C:\网址.url",
            "https://example.org/tool.exe",
            "steam://open/main",
            "mailto:user@example.org",
        ] {
            assert!(!is_app(value));
            assert!(validate_options(value, "", "", false).is_ok());
            assert!(validate_options(value, "", "", true).is_err());
            assert!(validate_options(value, "--flag", "", false).is_err());
            assert!(validate_options(value, "", r"C:\", false).is_err());
            assert!(prepare(value, "", "", false, &[r"C:\a".into()]).is_err());
        }
        for invalid in ["https://example.org", "relative", "test.exe", r"C:dir"] {
            assert!(validate_options("tool.exe", "", invalid, false).is_err());
        }
        for invalid in ["x\0y", "x\ny", &"界".repeat(MAX_WIDE)] {
            assert!(validate_options("tool.exe", invalid, "", false).is_err());
        }
    }

    #[test]
    fn batch_files_accept_literal_options_but_never_command_syntax() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().to_str().unwrap();
        for ext in ["CMD", "bat", "com"] {
            let script = dir.path().join(format!("脚本 1.{ext}"));
            fs::write(&script, b"dummy").unwrap();
            let path = script.to_str().unwrap();
            let plan =
                prepare(path, r#"--name "测试 1""#, work, true, &[r"C:\a b".into()]).unwrap();
            assert_eq!(plan.args, r#"--name "测试 1" "C:\a b""#);
            assert_eq!(plan.directory.as_deref(), Some(dir.path()));
            if ext != "com" {
                for args in [
                    "%TEMP%", "^", "&&", "||", ">", "!name!", "(dir)", "\"open", "\"&\"",
                ] {
                    assert!(validate_options(path, args, work, false).is_err(), "{args}");
                }
                for file in [r"C:\a & b", r"C:\%name%", r"C:\!x!"] {
                    assert!(prepare(path, "", "", true, &[file.into()]).is_err());
                }
                assert!(validate_options(path, &"a".repeat(8192), "", false).is_err());
            }
        }
        assert!(validate_options(r"C:\a&b.cmd", "", "", false).is_err());
    }

    #[test]
    fn raw_arguments_are_preserved_and_each_drop_gets_its_own_argument() {
        let raw = r#"--mode "有 空格" --text \"x\""#;
        assert_eq!(
            command(r#""C:\My App\tool.exe""#, raw),
            format!(r#""C:\My App\tool.exe" {raw}"#)
        );
        let mut args = raw.to_owned();
        append_files(
            &mut args,
            &[
                r"C:\测试\a & b.txt".into(),
                r"D:\%SystemRoot%\z".into(),
                r"E:\".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            args,
            format!(r#"{raw} "C:\测试\a & b.txt" "D:\%SystemRoot%\z" "E:\\""#)
        );
        for path in [r#"C:\a" --flag"#, "--flag", "C:\\name\0x"] {
            assert!(append_files(&mut String::new(), &[path.into()]).is_err());
        }
        assert!(append_files(&mut String::from("--open \""), &[r"C:\a".into()]).is_err());
    }

    #[test]
    fn working_directory_and_missing_target_checks_precede_shell_calls() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("示例.exe");
        let path = exe.to_str().unwrap();
        assert!(reveal(path).is_err());
        assert!(reveal("https://example.org").is_err());
        fs::write(&exe, b"dummy").unwrap();
        let plan = prepare(path, "--ok", "", false, &[]).unwrap();
        assert_eq!(plan.directory.as_deref(), Some(dir.path()));
        assert!(prepare(path, "", path, false, &[]).is_err());
        let missing = dir.path().join("missing");
        assert!(prepare(path, "", missing.to_str().unwrap(), false, &[]).is_err());
        let folder = dir.path().join("folder.exe");
        fs::create_dir(&folder).unwrap();
        assert!(prepare(folder.to_str().unwrap(), "", "", true, &[]).is_err());
    }

    #[test]
    fn shortcut_options_preserve_stored_arguments_and_allow_a_directory_override() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("示例.exe");
        fs::write(&exe, b"dummy").unwrap();
        let link = dir.path().join("示例.lnk");
        let work = dir.path().join("工作目录");
        fs::create_dir(&work).unwrap();
        let _com = Apartment::enter().unwrap();
        // SAFETY: all strings live through the synchronous calls. This test
        // only inspects a launch plan and never executes the temporary file.
        unsafe {
            let item: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            item.SetPath(&HSTRING::from(exe.as_os_str())).unwrap();
            item.SetArguments(&HSTRING::from("--stored")).unwrap();
            item.SetWorkingDirectory(&HSTRING::from(work.as_os_str()))
                .unwrap();
            item.cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(link.as_os_str()), true)
                .unwrap();
        }
        let path = link.to_str().unwrap();
        let plan = prepare(path, "--new", "", false, &[r"C:\drop me".into()]).unwrap();
        // ShellLink can expand an 8.3 TEMP path to its long name.
        let Target::Path(target) = plan.target else {
            panic!("快捷方式应指向程序文件");
        };
        assert_eq!(target.canonicalize().unwrap(), exe.canonicalize().unwrap());
        assert_eq!(
            plan.directory.unwrap().canonicalize().unwrap(),
            work.canonicalize().unwrap()
        );
        assert_eq!(plan.args, r#"--stored --new "C:\drop me""#);
        let plan = prepare(path, "", dir.path().to_str().unwrap(), true, &[]).unwrap();
        assert_eq!(plan.directory.as_deref(), Some(dir.path()));
        assert_eq!(plan.args, "--stored");
        assert_eq!(health(path, ""), None);
        fs::remove_file(exe).unwrap();
        assert_eq!(health(path, ""), Some("快捷方式目标不存在".into()));
    }
}
