//! The helper and the first launch both require an actual parent-child
//! relationship and a private inherited pipe from that same parent process.
use super::Result;
use std::{
    ffi::OsString,
    fs, io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, SECURITY_MAX_SID_SIZE,
        SID_AND_ATTRIBUTES, TOKEN_QUERY, TOKEN_STATISTICS, TokenElevation, TokenIntegrityLevel,
        TokenSessionId, TokenStatistics, TokenUIAccess,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Pipes::GetNamedPipeServerProcessId,
        SystemServices::SECURITY_MANDATORY_MEDIUM_RID,
        Threading::{
            GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG,
        SendMessageTimeoutW, WM_NULL,
    },
};

const INVALID: &str = "无法确认更新进程身份";
const RIGHTS: &str = "请以普通用户身份启动 MT 后再更新";

fn owned(handle: HANDLE) -> Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(INVALID.into());
    }
    // SAFETY: each caller passes a newly opened, non-pseudo handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[derive(PartialEq, Eq)]
pub(super) struct Logon(u32, i32, u32);

impl Logon {
    pub(super) fn current() -> Result<Self> {
        // SAFETY: the current-process pseudo handle is borrowed.
        Self::read(unsafe { GetCurrentProcess() })
    }

    fn read(process: HANDLE) -> Result<Self> {
        let mut token = null_mut();
        // SAFETY: the output is local and the token only grants query rights.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(INVALID.into());
        }
        let token = owned(token)?;
        let mut used = 0;
        let mut word = |class| -> Result<u32> {
            let mut value = 0u32;
            // SAFETY: all three queried information classes return one DWORD.
            if unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    class,
                    (&raw mut value).cast(),
                    4,
                    &mut used,
                )
            } == 0
                || used != 4
            {
                return Err(INVALID.into());
            }
            Ok(value)
        };
        let session = word(TokenSessionId)?;
        if session == 0 || word(TokenElevation)? != 0 || word(TokenUIAccess)? != 0 {
            return Err(RIGHTS.into());
        }
        #[repr(C)]
        struct Label {
            entry: SID_AND_ATTRIBUTES,
            storage: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let mut label = Label {
            entry: SID_AND_ATTRIBUTES::default(),
            storage: [0; SECURITY_MAX_SID_SIZE as usize],
        };
        let mut stats = TOKEN_STATISTICS::default();
        // SAFETY: the integrity SID points inside the aligned local buffer.
        // The authentication LUID identifies one logon session, even for
        // accounts sharing an interactive desktop.
        unsafe {
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenIntegrityLevel,
                (&raw mut label).cast(),
                size_of::<Label>() as u32,
                &mut used,
            ) == 0
                || label.entry.Sid.is_null()
                || GetTokenInformation(
                    token.as_raw_handle(),
                    TokenStatistics,
                    (&raw mut stats).cast(),
                    size_of::<TOKEN_STATISTICS>() as u32,
                    &mut used,
                ) == 0
            {
                return Err(INVALID.into());
            }
            let sid = label.entry.Sid;
            let last = (*GetSidSubAuthorityCount(sid))
                .checked_sub(1)
                .ok_or(INVALID)?;
            if *GetSidSubAuthority(sid, u32::from(last)) != SECURITY_MANDATORY_MEDIUM_RID as u32 {
                return Err(RIGHTS.into());
            }
        }
        Ok(Self(
            session,
            stats.AuthenticationId.HighPart,
            stats.AuthenticationId.LowPart,
        ))
    }
}

fn parent_id() -> Result<u32> {
    let mut item = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: one read-only process snapshot, no process memory access.
    unsafe {
        let snapshot = owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))?;
        let mut ok = Process32FirstW(snapshot.as_raw_handle(), &mut item);
        while ok != 0 {
            if item.th32ProcessID == std::process::id() {
                return Ok(item.th32ParentProcessID);
            }
            ok = Process32NextW(snapshot.as_raw_handle(), &mut item);
        }
    }
    Err(INVALID.into())
}

pub(super) struct Parent {
    pub image: PathBuf,
    handle: OwnedHandle,
}

impl Parent {
    pub(super) fn identify() -> Result<Self> {
        let pid = parent_id()?;
        let mut server = 0;
        let mut image = vec![0u16; 32768];
        let mut n = image.len() as u32;
        // SAFETY: both processes must be alive and connected. Keep the
        // original process handle throughout the handoff to avoid PID reuse.
        let handle = unsafe {
            if pid == 0
                || GetNamedPipeServerProcessId(io::stdin().as_raw_handle(), &mut server) == 0
                || server != pid
            {
                return Err(INVALID.into());
            }
            let handle = owned(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            ))?;
            let raw = handle.as_raw_handle();
            if Logon::current()? != Logon::read(raw)?
                || QueryFullProcessImageNameW(raw, 0, image.as_mut_ptr(), &mut n) == 0
                || n == 0
                || n as usize >= image.len()
                || WaitForSingleObject(raw, 0) != WAIT_TIMEOUT
            {
                return Err(INVALID.into());
            }
            handle
        };
        let image =
            fs::canonicalize(OsString::from_wide(&image[..n as usize])).map_err(|_| INVALID)?;
        Ok(Self { image, handle })
    }

    pub(super) fn wait(&self) -> Result<u32> {
        let mut exit = 0;
        let raw = self.handle.as_raw_handle();
        // SAFETY: the process is the same one authenticated above.
        unsafe {
            if WaitForSingleObject(raw, 60_000) != WAIT_OBJECT_0 {
                return Err("等待原进程退出超时".into());
            }
            if GetExitCodeProcess(raw, &mut exit) == 0 {
                return Err("原进程未正常退出".into());
            }
        }
        Ok(exit)
    }
}

/// Verify the two actual, normally hidden NSH windows. No input is posted
/// and no application is activated. Only windows of our own child qualify.
pub(super) fn responsive(pid: u32) -> bool {
    struct Check {
        pid: u32,
        found: u8,
    }
    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> i32 {
        // SAFETY: EnumWindows visits synchronously with our stack context.
        unsafe {
            let state = &mut *(context as *mut Check);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == state.pid {
                let mut name = [0u16; 32];
                let len = GetWindowTextW(hwnd, name.as_mut_ptr(), name.len() as i32);
                let title = name.iter().copied().take(len as usize);
                let bit = if title.clone().eq("启动面板 - MT".encode_utf16()) {
                    1
                } else if title.eq("剪贴板 - MT".encode_utf16()) {
                    2
                } else {
                    return 1;
                };
                if SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 500, null_mut()) != 0
                {
                    state.found |= bit;
                }
            }
        }
        1
    }
    let mut state = Check { pid, found: 0 };
    // SAFETY: the callback and its stack context remain valid for enumeration.
    unsafe { EnumWindows(Some(visit), (&raw mut state) as LPARAM) };
    state.found == 3
}
