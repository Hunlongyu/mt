//! One explicitly authorized gesture session. The GUI owns the only pipe
//! instance. The elevated process never runs the GUI, hooks or configuration.
mod identity;
mod pipe;

use super::gesture_actions;
use crate::gestures::Action;
use identity::Identity;
use pipe::Pipe;
use std::{
    ffi::OsString,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::ExitCode,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_CANCELLED, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
        Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            SystemInformation::GetTickCount64,
            Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessId},
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::{GetWindowThreadProcessId, SW_SHOWNORMAL},
        },
    },
    core::w,
};

type Result<T> = std::result::Result<T, &'static str>;
const SWITCH: &str = "--mt-gesture-helper";
const INVALID: &str = "无法验证管理员手势会话，请重新授权";
const FAILED: &str = "管理员手势服务已断开，请重新授权";
const DENIED: &str = "管理员窗口不支持此手势";
const CHANGED: &str = "管理员窗口已改变或拒绝了手势操作";
const START_MS: u32 = 10_000;
const RESPONSE_MS: u32 = 1_000;

// Wire IDs are independent of the order or spelling of the public actions.
// Bump the handshake version before changing any assigned ID.
const ALLOWED: [Action; 13] = [
    Action::Minimize,
    Action::Maximize,
    Action::Restore,
    Action::ToggleMaximize,
    Action::CloseWindow,
    Action::Refresh,
    Action::Back,
    Action::Forward,
    Action::Top,
    Action::Bottom,
    Action::CloseTab,
    Action::NewTab,
    Action::Cancel,
];
const MENU: u32 = 0xff;

pub(super) fn permitted(action: Action) -> bool {
    ALLOWED.contains(&action)
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Command {
    Gesture(Action),
    ContextMenu,
}

impl Command {
    fn code(self) -> Result<u32> {
        match self {
            Self::Gesture(action) => ALLOWED
                .iter()
                .position(|&a| a == action)
                .map(|i| i as u32 + 1)
                .ok_or(DENIED),
            Self::ContextMenu => Ok(MENU),
        }
    }

    fn parse(code: u32) -> Result<Self> {
        match code {
            MENU => Ok(Self::ContextMenu),
            0 => Err(INVALID),
            i => ALLOWED
                .get((i - 1) as usize)
                .copied()
                .map(Self::Gesture)
                .ok_or(INVALID),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Request {
    hwnd: isize,
    pid: u32,
    command: Command,
}

impl Request {
    fn encode(&self, sequence: u32, now: u64) -> Result<[u8; 32]> {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(b"MTG1");
        bytes[4..8].copy_from_slice(&sequence.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.command.code()?.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.pid.to_le_bytes());
        bytes[16..24].copy_from_slice(&(self.hwnd as i64).to_le_bytes());
        bytes[24..].copy_from_slice(&now.to_le_bytes());
        Ok(bytes)
    }

    fn decode(bytes: [u8; 32], expected: u32, now: u64) -> Result<Self> {
        let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        if &bytes[..4] != b"MTG1" || expected == 0 || word(4) != expected {
            return Err(INVALID);
        }
        let issued = u64::from_le_bytes(bytes[24..].try_into().unwrap());
        let hwnd = i64::from_le_bytes(bytes[16..24].try_into().unwrap());
        let pid = word(12);
        if pid == 0 || hwnd == 0 || now.checked_sub(issued).is_none_or(|age| age > 250) {
            return Err(INVALID);
        }
        Ok(Self {
            hwnd: hwnd.try_into().map_err(|_| INVALID)?,
            pid,
            command: Command::parse(word(8))?,
        })
    }

    fn matches_window(&self) -> bool {
        let mut owner = 0;
        // SAFETY: query only, using a local output. The action executor
        // separately checks visibility, foreground and target integrity.
        unsafe { GetWindowThreadProcessId(self.hwnd as _, &mut owner) != 0 && owner == self.pid }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn owned(handle: HANDLE) -> Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(FAILED);
    }
    // SAFETY: only newly created, CloseHandle-compatible handles come here.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[derive(Debug, PartialEq, Eq)]
struct Session {
    parent: u32,
    id: u128,
}

impl Session {
    fn new() -> Result<Self> {
        let mut bytes = [0; 16];
        // SAFETY: system RNG writes into the fixed local buffer.
        unsafe {
            if BCryptGenRandom(
                null_mut(),
                bytes.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            ) < 0
            {
                return Err(INVALID);
            }
            Ok(Self {
                parent: GetCurrentProcessId(),
                id: u128::from_le_bytes(bytes),
            })
        }
    }

    fn parse(args: &[OsString]) -> Result<Self> {
        let [flag, pid, nonce] = args else {
            return Err(INVALID);
        };
        let pid = pid.to_str().ok_or(INVALID)?;
        let nonce = nonce.to_str().ok_or(INVALID)?;
        if flag != SWITCH
            || !pid.bytes().all(|b| b.is_ascii_digit())
            || nonce.len() != 32
            || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(INVALID);
        }
        let parent = pid.parse().map_err(|_| INVALID)?;
        if parent == 0 {
            return Err(INVALID);
        }
        Ok(Self {
            parent,
            id: u128::from_str_radix(nonce, 16).map_err(|_| INVALID)?,
        })
    }

    // The nonce prevents name collisions. Authorization comes from OS endpoint
    // identities, never from the command line or knowledge of this name.
    fn name(&self) -> Vec<u16> {
        wide(&format!(
            r"\\.\pipe\mt-gestures-{}-{:032x}",
            self.parent, self.id
        ))
    }

    fn hello(&self, child: u32) -> [u8; 32] {
        let mut frame = [0; 32];
        frame[..8].copy_from_slice(b"MT-GST01");
        frame[8..12].copy_from_slice(&self.parent.to_le_bytes());
        frame[12..16].copy_from_slice(&child.to_le_bytes());
        frame[16..].copy_from_slice(&self.id.to_le_bytes());
        frame
    }

    fn authorize(&self, image: &[u16]) -> Result<OwnedHandle> {
        let parameters = wide(&format!("{SWITCH} {} {:032x}", self.parent, self.id));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: image.as_ptr(),
            lpParameters: parameters.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: only this process's full image name and the fixed switch
        // with numeric arguments are used. Both live throughout the call.
        unsafe {
            let initialized = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) >= 0;
            let result = if ShellExecuteExW(&mut info) != 0 {
                owned(info.hProcess)
            } else if GetLastError() == ERROR_CANCELLED {
                Err("已取消授权，管理员窗口手势未开启")
            } else {
                Err("无法启动管理员手势服务")
            };
            if initialized {
                CoUninitialize();
            }
            result
        }
    }
}

pub struct AdminClient {
    pipe: Option<Pipe>,
    sequence: u32,
}

/// Only called when the user explicitly enables support. No automatic retries.
pub fn start() -> Result<AdminClient> {
    // SAFETY: the pseudo handle remains valid for this call.
    let host = Identity::read(unsafe { GetCurrentProcess() }, false)?;
    let session = Session::new()?;
    let server = pipe::listen(&session.name(), &host.user)?;
    let child = session.authorize(&host.image)?;
    // SAFETY: the process handle returned by runas is held by the channel.
    let pid = unsafe { GetProcessId(child.as_raw_handle()) };
    let pipe = Pipe::accept(server, child, pid)?;
    pipe.verify(&host, true)?;
    pipe.send(&session.hello(pid), START_MS)?;
    if &pipe.receive::<8>(START_MS)? != b"MT-READY" || !pipe.alive() {
        return Err(INVALID);
    }
    Ok(AdminClient {
        pipe: Some(pipe),
        sequence: 0,
    })
}

impl AdminClient {
    pub fn alive(&self) -> bool {
        self.pipe.as_ref().is_some_and(Pipe::alive)
    }

    pub fn execute(&mut self, hwnd: isize, pid: u32, action: Action) -> Result<()> {
        self.request(Request {
            hwnd,
            pid,
            command: Command::Gesture(action),
        })
    }

    pub fn context_menu(&mut self, hwnd: isize, pid: u32) -> Result<()> {
        self.request(Request {
            hwnd,
            pid,
            command: Command::ContextMenu,
        })
    }

    fn request(&mut self, request: Request) -> Result<()> {
        if !request.matches_window() {
            return Err(CHANGED);
        }
        let sequence = self.sequence.checked_add(1).ok_or(FAILED)?;
        // SAFETY: both processes use the same monotonic system tick count.
        let frame = request.encode(sequence, unsafe { GetTickCount64() })?;
        // Any transport error drops the pipe. Never resend a request that
        // might already have been executed, even if its reply was lost.
        let pipe = self.pipe.take().ok_or(FAILED)?;
        pipe.send(&frame, RESPONSE_MS)?;
        let reply = pipe.receive::<5>(RESPONSE_MS)?;
        if reply[..4] != sequence.to_le_bytes() || reply[4] > 1 {
            return Err(INVALID);
        }
        self.sequence = sequence;
        self.pipe = Some(pipe);
        if reply[4] == 1 { Ok(()) } else { Err(CHANGED) }
    }
}

fn serve(session: Session) -> Result<()> {
    // SAFETY: non-owning queries about this process only.
    let child = unsafe { GetCurrentProcessId() };
    let helper = Identity::read(unsafe { GetCurrentProcess() }, true)?;
    let pipe = Pipe::join(&session.name(), session.parent)?;
    pipe.verify(&helper, false)?;
    if pipe.receive::<32>(START_MS)? != session.hello(child) {
        return Err(INVALID);
    }
    pipe.send(b"MT-READY", START_MS)?;
    for sequence in 1..=u32::MAX {
        // Idle waits include the original parent process handle. Closing the
        // GUI's pipe on disable or retirement also wakes a pending read.
        let Ok(frame) = pipe.receive::<32>(u32::MAX) else {
            return Ok(());
        };
        // SAFETY: query only.
        let request = Request::decode(frame, sequence, unsafe { GetTickCount64() })?;
        let Request { hwnd, pid, command } = request;
        if pid == session.parent || pid == child {
            return Err(INVALID);
        }
        let target = helper.target(pid);
        let ok = target.is_ok()
            && request.matches_window()
            && pipe.alive()
            && match command {
                Command::Gesture(action) => {
                    gesture_actions::execute_elevated(hwnd, pid, action).is_ok()
                }
                Command::ContextMenu => gesture_actions::elevated_menu(hwnd, pid).is_ok(),
            };
        let mut reply = [0; 5];
        reply[..4].copy_from_slice(&sequence.to_le_bytes());
        reply[4] = u8::from(ok);
        pipe.send(&reply, RESPONSE_MS)?;
    }
    Ok(())
}

pub fn helper_main() -> Option<ExitCode> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.iter().any(|arg| arg == SWITCH) {
        return None;
    }
    Some(match Session::parse(&args).and_then(serve) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests;
