//! Shell file and folder dialogs for the launcher and settings. NSH's generic
//! file picker resolves shortcuts, which would discard their stored options.
use super::launcher::Apartment;
use std::{path::Path, thread};
use tokio::sync::oneshot;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, LPARAM},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            Threading::{GetCurrentProcessId, GetCurrentThreadId},
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST,
                FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NODEREFERENCELINKS, FOS_OVERWRITEPROMPT,
                FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
                IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                EnumThreadWindows, GetWindowTextW, GetWindowThreadProcessId, IDYES,
                IsWindowVisible, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
            },
        },
    },
    core::{BOOL, HRESULT, HSTRING, w},
};

pub(crate) const EDITOR: &str = "启动项编辑 - MT";

#[derive(Copy, Clone, PartialEq)]
pub(crate) enum Kind {
    Target,
    Folder,
    WorkDir,
    Icon,
}

impl Kind {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Target => "选择程序或文件",
            Self::Folder => "选择文件夹",
            Self::WorkDir => "选择工作目录",
            Self::Icon => "选择图标来源",
        }
    }

    fn folder(self) -> bool {
        matches!(self, Self::Folder | Self::WorkDir)
    }
}

fn owner(title: &'static str) -> Option<(usize, u32)> {
    unsafe extern "system" fn find(hwnd: HWND, arg: LPARAM) -> BOOL {
        // SAFETY: called synchronously for a window on this same UI thread.
        unsafe {
            let capture = &mut *(arg.0 as *mut (&str, usize));
            let mut text = [0u16; 40];
            let n = GetWindowTextW(hwnd, &mut text) as usize;
            if IsWindowVisible(hwnd).as_bool()
                && text
                    .get(..n)
                    .is_some_and(|s| s.iter().copied().eq(capture.0.encode_utf16()))
            {
                capture.1 = hwnd.0 as usize;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut capture = (title, 0usize);
    // SAFETY: the callback pointer refers to this stack value until enumeration ends.
    let thread = unsafe { GetCurrentThreadId() };
    unsafe {
        let _ = EnumThreadWindows(thread, Some(find), LPARAM((&raw mut capture) as isize));
    }
    (capture.1 != 0).then_some((capture.1, thread))
}

pub(crate) async fn pick(kind: Kind, initial: String) -> Result<Option<String>, String> {
    let token = nsh_core::element::run_on_main_thread(|| owner(EDITOR))
        .await
        .ok()
        .flatten()
        .ok_or("未找到启动项编辑窗口")?;
    pick_owned(token, kind, initial, false).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GesturePick {
    Program,
    File,
    Folder,
}

pub(crate) async fn pick_for_gesture(
    source: GesturePick,
    initial: String,
) -> Result<Option<String>, &'static str> {
    let owner = ConfigDialog::current()
        .await
        .map_err(|_| "未找到设置窗口")?;
    let kind = match source {
        GesturePick::Program | GesturePick::File => Kind::Target,
        GesturePick::Folder => Kind::Folder,
    };
    let picked = pick_owned(owner.0, kind, initial, source == GesturePick::Program)
        .await
        .map_err(|_| "无法打开选择窗口，请手动填写")?;
    if source == GesturePick::Program
        && let Some(path) = &picked
    {
        let path = Path::new(path);
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err("请选择 .exe 程序");
        }
        return path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| Some(s.to_lowercase()))
            .ok_or("无法读取程序名");
    }
    Ok(picked)
}

async fn pick_owned(
    token: (usize, u32),
    kind: Kind,
    initial: String,
    executable_only: bool,
) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    thread::Builder::new()
        .name("mt-launcher-picker".into())
        .spawn(move || {
            if tx.is_closed() {
                return;
            }
            let result = Apartment::enter().and_then(|_com| {
                choose(token, kind, &initial, executable_only)
                    .map_err(|_| "无法打开选择窗口，请手动填写路径".into())
            });
            let _ = tx.send(result);
        })
        .map_err(|_| "无法启动文件选择器")?;
    rx.await.map_err(|_| "文件选择器已关闭")?
}

fn choose(
    owner: (usize, u32),
    kind: Kind,
    initial: &str,
    executable_only: bool,
) -> windows::core::Result<Option<String>> {
    // SAFETY: all COM interfaces are created, used and dropped on this STA.
    // The HWND is borrowed solely as the dialog owner and rechecked before Show.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dialog.GetOptions()?
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_NOCHANGEDIR
            | FOS_NODEREFERENCELINKS
            | FOS_DONTADDTORECENT;
        dialog.SetOptions(
            opts | if kind.folder() {
                FOS_PICKFOLDERS
            } else {
                FOS_FILEMUSTEXIST
            },
        )?;
        dialog.SetTitle(&HSTRING::from(if executable_only {
            "选择程序"
        } else {
            kind.title()
        }))?;
        dialog.SetOkButtonLabel(w!("选择"))?;
        if executable_only {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("程序"),
                pszSpec: w!("*.exe"),
            }])?;
        } else if kind == Kind::Icon {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("图标、程序和图片"),
                pszSpec: w!("*.ico;*.exe;*.dll;*.lnk;*.png;*.jpg;*.jpeg;*.bmp;*.webp"),
            }])?;
        }
        // Do not try to navigate to a web URL or network share merely to
        // initialize the picker. A missing previous location is harmless.
        let path = Path::new(initial.trim().trim_matches('"'));
        let folder = if kind == Kind::WorkDir {
            Some(path)
        } else {
            path.parent()
        };
        if let Some(folder) = folder
            && folder.is_absolute()
            && matches!(folder.components().next(), Some(std::path::Component::Prefix(p))
                if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            let item: windows::core::Result<IShellItem> =
                SHCreateItemFromParsingName(&HSTRING::from(folder.as_os_str()), None);
            if let Ok(item) = item {
                let _ = dialog.SetFolder(&item);
            }
        }
        let hwnd = HWND(owner.0 as _);
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) != owner.1
            || pid != GetCurrentProcessId()
            || !IsWindowVisible(hwnd).as_bool()
        {
            return Ok(None);
        }
        match dialog.Show(Some(hwnd)) {
            Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
            other => other?,
        }
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(Some(result?))
    }
}

fn settings(token: (usize, u32)) -> Option<HWND> {
    let hwnd = HWND(token.0 as _);
    let mut pid = 0;
    // SAFETY: borrowed window handle, rechecked just before every modal operation.
    unsafe {
        (GetWindowThreadProcessId(hwnd, Some(&mut pid)) == token.1
            && pid == GetCurrentProcessId()
            && IsWindowVisible(hwnd).as_bool())
        .then_some(hwnd)
    }
}

pub(crate) struct ConfigDialog((usize, u32));

impl ConfigDialog {
    pub(crate) async fn current() -> Result<Self, String> {
        nsh_core::element::run_on_main_thread(|| owner("设置 - MT"))
            .await
            .ok()
            .flatten()
            .map(Self)
            .ok_or_else(|| "未找到设置窗口".into())
    }

    pub(crate) fn select(&self, export: bool) -> Result<Option<String>, String> {
        let _com = Apartment::enter()?;
        self.choose_config(export)
            .map_err(|_| "无法打开配置文件选择窗口".into())
    }

    fn choose_config(&self, export: bool) -> windows::core::Result<Option<String>> {
        // SAFETY: all COM interfaces and input strings are scoped to this STA.
        unsafe {
            let cls = if export {
                FileSaveDialog
            } else {
                FileOpenDialog
            };
            let dialog: IFileDialog = CoCreateInstance(&cls, None, CLSCTX_INPROC_SERVER)?;
            let mut opts = dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_NODEREFERENCELINKS
                | FOS_DONTADDTORECENT;
            opts |= if export {
                FOS_OVERWRITEPROMPT
            } else {
                FOS_FILEMUSTEXIST
            };
            dialog.SetOptions(opts)?;
            if export {
                dialog.SetTitle(w!("导出启动面板配置"))?;
                dialog.SetFileName(w!("MT 启动面板.json"))?;
            } else {
                dialog.SetTitle(w!("导入启动面板配置"))?;
            }
            dialog.SetDefaultExtension(w!("json"))?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("启动面板配置"),
                pszSpec: if export {
                    w!("*.json")
                } else {
                    w!("*.json;*.json.bak")
                },
            }])?;
            let Some(hwnd) = settings(self.0) else {
                return Ok(None);
            };
            match dialog.Show(Some(hwnd)) {
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                other => other?,
            }
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let result = name.to_string();
            CoTaskMemFree(Some(name.0.cast()));
            Ok(Some(result?))
        }
    }

    pub(crate) fn confirm(&self, summary: &str) -> bool {
        let Some(hwnd) = settings(self.0) else {
            return false;
        };
        // SAFETY: the dialog copies its strings and borrows this verified owner.
        unsafe {
            MessageBoxW(
                Some(hwnd),
                &HSTRING::from(summary),
                w!("导入启动面板配置"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        }
    }
}
