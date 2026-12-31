//! Reuse a plain program's visible window. This is a point-in-time check on
//! the launch worker, not a process monitor or a change to default arguments.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging as wm,
};

fn executable_path(target: &Target) -> Option<(PathBuf, OpenMode)> {
    let Target::Path(path) = target else {
        return None;
    };
    if options::executable(path) {
        return Some((path.clone(), OpenMode::PreferExisting));
    }
    if !extension_is(path, "lnk") || local_attributes(path).is_none() {
        return None;
    }
    let link = options::read_link(path).ok()?;
    let exe = link.target?;
    if !options::executable(&exe) {
        return None;
    }
    // A shortcut with its own options can show a running indicator, but
    // opening it must still respect the user's requested launch settings.
    let mode = OpenMode::for_options(&link.args, &link.work_dir, link.elevated);
    Some((exe, mode))
}

fn same_image(actual: &[u16], expected: &[u16]) -> bool {
    // SAFETY: both lengths are explicit counts of readable WCHARs.
    unsafe {
        CompareStringOrdinal(
            actual.as_ptr(),
            actual.len() as i32,
            expected.as_ptr(),
            expected.len() as i32,
            1,
        ) == CSTR_EQUAL
    }
}

fn pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: invalid handles leave the initialized output at zero.
    unsafe { wm::GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn visible(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DWM writes only the supplied DWORD. A cloaked window may
    // belong to a different virtual desktop and is not a foreground target.
    unsafe {
        wm::IsWindowVisible(hwnd) != 0
            && DwmGetWindowAttribute(
                windows::Win32::Foundation::HWND(hwnd),
                DWMWA_CLOAKED,
                std::ptr::addr_of_mut!(cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
            && cloaked == 0
    }
}

struct Search<F> {
    buffer: Vec<u16>,
    visited: HashSet<u32>,
    action: F,
}

impl<F: FnMut(HWND, u32, OwnedHandle, &[u16]) -> bool> Search<F> {
    fn enumerate(action: F) {
        let mut search = Self {
            buffer: vec![0; MAX_WIDE + 1],
            visited: HashSet::new(),
            action,
        };
        // SAFETY: EnumWindows visits synchronously. No pointer or image
        // slice escapes the callback or crosses to another thread.
        unsafe {
            wm::EnumWindows(
                Some(Self::callback),
                std::ptr::addr_of_mut!(search) as LPARAM,
            );
        }
    }

    unsafe extern "system" fn callback(hwnd: HWND, context: LPARAM) -> i32 {
        catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: context is the exclusive pointer supplied by enumerate.
            let search = unsafe { &mut *(context as *mut Self) };
            i32::from(search.visit(hwnd))
        }))
        .unwrap_or(0)
    }

    fn visit(&mut self, hwnd: HWND) -> bool {
        let owner = pid(hwnd);
        // SAFETY: query-only APIs. Ignore owned dialogs, tool windows,
        // desktop surfaces, and the launcher itself.
        unsafe {
            if owner == 0
                || owner == GetCurrentProcessId()
                || !wm::GetWindow(hwnd, wm::GW_OWNER).is_null()
                || hwnd == wm::GetShellWindow()
                || wm::GetWindowLongW(hwnd, wm::GWL_EXSTYLE) as u32
                    & (wm::WS_EX_NOACTIVATE | wm::WS_EX_TOOLWINDOW)
                    != 0
                || !visible(hwnd)
                || !self.visited.insert(owner)
            {
                return true;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, owner);
            if process.is_null() {
                return true;
            }
            let process = OwnedHandle::from_raw_handle(process);
            let mut size = self.buffer.len() as u32;
            if QueryFullProcessImageNameW(
                process.as_raw_handle(),
                PROCESS_NAME_WIN32,
                self.buffer.as_mut_ptr(),
                &mut size,
            ) != 0
            {
                return (self.action)(hwnd, owner, process, &self.buffer[..size as usize]);
            }
        }
        true
    }
}

fn image_path(path: PathBuf) -> Vec<u16> {
    std::path::absolute(&path)
        .unwrap_or(path)
        .as_os_str()
        .encode_wide()
        .collect()
}

/// One snapshot of program names for the gesture rule picker, without window titles.
pub(crate) fn running_programs() -> Vec<String> {
    let mut names = BTreeSet::new();
    Search::enumerate(|_, _, _, image| {
        if let Some(name) = image.rsplit(|&c| c == b'\\' as u16).next()
            && !name.is_empty()
            && let Ok(name) = String::from_utf16(name)
        {
            names.insert(name.to_lowercase());
        }
        true
    });
    names.into_iter().collect()
}

/// Take a snapshot only when the launcher editor requests it. Retain the
/// original spelling and distinguish matching names in different folders.
pub(crate) fn running_program_paths() -> Vec<String> {
    let mut programs = BTreeMap::new();
    Search::enumerate(|_, _, _, image| {
        collect_program(&mut programs, image);
        true
    });
    programs.into_values().collect()
}

fn collect_program(programs: &mut BTreeMap<(String, String), String>, image: &[u16]) {
    let Ok(value) = String::from_utf16(image) else {
        return;
    };
    // Replaying this path in the editor must open the same image. In
    // particular, a literal %NAME% may expand to a different directory.
    if absolute(&value)
        && let Ok(Target::Path(path)) = parse(&value)
        && path.as_os_str() == OsStr::new(&value)
        && options::executable(&path)
        && let Some(name) = path.file_name().and_then(OsStr::to_str)
        && value.ends_with(name)
        && !value.split('\\').any(|part| matches!(part, "." | ".."))
    {
        programs
            .entry((name.to_lowercase(), value.to_lowercase()))
            .or_insert(value);
    }
}

/// One pass over visible windows, preserving input order and duplicates.
/// Run on a worker: looking up a local shortcut requires a COM apartment.
pub(crate) fn running_targets(paths: &[String]) -> Vec<Option<OpenMode>> {
    let _com = Apartment::enter().ok();
    let targets: Vec<_> = paths
        .iter()
        .map(|path| {
            let (exe, mode) = executable_path(&parse(path).ok()?)?;
            Some((image_path(exe), mode))
        })
        .collect();
    let mut status = vec![None; paths.len()];
    if targets.iter().any(Option::is_some) {
        Search::enumerate(|_, _, _, actual| {
            for (target, running) in targets.iter().zip(&mut status) {
                if let Some((expected, mode)) = target
                    && running.is_none()
                    && same_image(actual, expected)
                {
                    *running = Some(*mode);
                }
            }
            true
        });
    }
    status
}

pub(super) fn activate(target: &Target) -> Result<bool, String> {
    let Some((path, OpenMode::PreferExisting)) = executable_path(target) else {
        return Ok(false);
    };
    let expected = image_path(path);
    let mut found = None;
    Search::enumerate(|hwnd, owner, process, actual| {
        if same_image(actual, &expected) {
            // Retain the matching process handle until activation to keep
            // its PID from being recycled between enumeration and restore.
            found = Some((hwnd, owner, process));
            return false;
        }
        true
    });
    // SAFETY: recheck identity immediately
    // before acting. Only the selected application's own popup may replace
    // its main window. Respect Windows foreground restrictions.
    unsafe {
        let Some((main, owner, _process)) = found else {
            return Ok(false);
        };
        if pid(main) != owner || !visible(main) {
            return Ok(false);
        }
        if wm::IsIconic(main) != 0 && wm::ShowWindowAsync(main, wm::SW_RESTORE) == 0 {
            return Err("程序正在运行，无法还原窗口".into());
        }
        let popup = wm::GetLastActivePopup(main);
        let active = if pid(popup) == owner && visible(popup) {
            popup
        } else {
            main
        };
        if wm::SetForegroundWindow(active) == 0 && wm::GetForegroundWindow() != active {
            return Err("程序正在运行，系统未允许切换窗口".into());
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_orders_by_name_then_path_and_keeps_distinct_installations() {
        let mut programs = BTreeMap::new();
        for image in [
            r"D:\bin\Tool.exe",
            r"C:\工具\tool.EXE",
            r"c:\工具\Tool.exe",
            r"D:\Program Files\Editor.com",
            r"C:\脚本.cmd",
            r"C:\快捷方式.lnk",
            r"tool.exe",
            r"C:tool.exe",
            r"C:\App.exe\",
            r"C:\foo\..\App.exe",
            r"C:/foo/App.exe",
            r"C:\App?.exe",
            "https://example.invalid/App.exe",
        ] {
            collect_program(&mut programs, &image.encode_utf16().collect::<Vec<_>>());
        }
        collect_program(&mut programs, &[0xd800]);
        assert_eq!(
            programs.into_values().collect::<Vec<_>>(),
            [
                r"D:\Program Files\Editor.com",
                r"C:\工具\tool.EXE",
                r"D:\bin\Tool.exe",
            ]
        );
    }

    #[test]
    fn only_plain_programs_with_the_same_full_path_are_candidates() {
        let path = |value: &str| value.encode_utf16().collect::<Vec<_>>();
        let expected = path(r"C:\工具\App.exe");
        assert!(same_image(&path(r"c:\工具\app.EXE"), &expected));
        assert!(!same_image(&path(r"C:\其他\App.exe"), &expected));
        assert!(!same_image(&path(r"D:\工具\App.exe"), &expected));
        assert_eq!(
            executable_path(&parse(r"C:\A.exe").unwrap()),
            Some((PathBuf::from(r"C:\A.exe"), OpenMode::PreferExisting))
        );
        for target in [r"D:\启动.cmd", r"D:\说明.txt", "vscode://file/a.exe"] {
            assert!(executable_path(&parse(target).unwrap()).is_none());
        }
        assert_eq!(
            running_targets(&["vscode://file/a.exe".into(), r"D:\a.cmd".into()]),
            [None, None]
        );
    }
}
