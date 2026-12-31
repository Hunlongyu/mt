//! One user-approved paste into an elevated foreground window. The GUI
//! owns the clipboard throughout. The helper receives only a window identity,
//! sequence and deadline; no text, path, arbitrary command or key travels over IPC.
use super::{Foreground, Owner, check_paste, modifiers_held, native, paste, sequence};
use std::{
    env,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    process::ExitCode,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CANCELLED, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, GetLastError, HANDLE,
            INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{
            EqualSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_ELEVATION, TOKEN_QUERY,
            TOKEN_USER, TokenElevation, TokenUser,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND, SECURITY_ANONYMOUS,
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            DataExchange::GetClipboardOwner,
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_MESSAGE, PeekNamedPipe,
            },
            SystemInformation::GetTickCount64,
            Threading::{
                GetCurrentProcess, GetExitCodeProcess, GetProcessId, OpenProcess, OpenProcessToken,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::{GetWindowThreadProcessId, SW_SHOWNOACTIVATE},
        },
    },
    core::w,
};

const SWITCH: &str = "--mt-admin-paste";
const REJECTED: &str = "管理员粘贴助手校验失败";
const TIMED_OUT: &str = "管理员粘贴已超时，请重试";
const START_FAILED: &str = "无法启动管理员粘贴助手";
const CANCELLED: &str = "已取消管理员粘贴";
const TICK: Duration = Duration::from_millis(10);
const MAX_UAC: Duration = Duration::from_secs(30);
const MAX_CONNECT: Duration = Duration::from_secs(3);
const MAX_SEND_MS: u64 = 700;
const OK: u8 = 10;
const STALE: u8 = 11;
const FAILED: u8 = 12;

fn process(pid: u32) -> Option<OwnedHandle> {
    query_process(pid, 0)
}
fn query_process(pid: u32, extra: u32) -> Option<OwnedHandle> {
    // SAFETY: only query access, never inherit the process handle.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | extra, 0, pid) };
    (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn token(handle: HANDLE) -> Option<OwnedHandle> {
    let mut access = null_mut();
    // SAFETY: the process handle is borrowed, the new token belongs to us.
    (unsafe { OpenProcessToken(handle, TOKEN_QUERY, &mut access) } != 0)
        .then(|| unsafe { OwnedHandle::from_raw_handle(access) })
}

fn elevated(handle: HANDLE) -> Option<bool> {
    let access = token(handle)?;
    let mut info = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: TokenElevation returns one fixed-size TOKEN_ELEVATION.
    let ok = unsafe {
        GetTokenInformation(
            access.as_raw_handle(),
            TokenElevation,
            (&raw mut info).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    (ok != 0 && len == size_of::<TOKEN_ELEVATION>() as u32).then_some(info.TokenIsElevated != 0)
}

// Refuse a different Windows account, including an over-the-shoulder
// administrator login. Keep both SID buffers stationary until EqualSid.
fn same_user(other: HANDLE) -> bool {
    #[repr(C)]
    struct User {
        info: TOKEN_USER,
        storage: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    fn read(process: HANDLE, user: &mut User) -> bool {
        let Some(access) = token(process) else {
            return false;
        };
        let mut len = 0;
        // SAFETY: the aligned output holds TOKEN_USER plus the largest SID.
        unsafe {
            GetTokenInformation(
                access.as_raw_handle(),
                TokenUser,
                (user as *mut User).cast(),
                size_of::<User>() as u32,
                &mut len,
            ) != 0
        }
    }
    let empty = || User {
        info: TOKEN_USER::default(),
        storage: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let (mut our_user, mut their_user) = (empty(), empty());
    // SAFETY: read validates both buffers, which remain in scope and unmoved.
    unsafe {
        read(GetCurrentProcess(), &mut our_user)
            && read(other, &mut their_user)
            && EqualSid(our_user.info.User.Sid, their_user.info.User.Sid) != 0
    }
}

fn same_program(handle: HANDLE) -> bool {
    fn image(h: HANDLE) -> Option<Vec<u16>> {
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        // SAFETY: length is in UTF-16 units, buffer remains allocated.
        if unsafe { QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut len) } == 0 || len == 0
        {
            return None;
        }
        path.truncate(len as usize);
        Some(path)
    }
    // SAFETY: GetCurrentProcess returns a borrowed pseudohandle.
    image(handle).is_some_and(|path| Some(path) == image(unsafe { GetCurrentProcess() }))
}

pub(super) fn needed(target: Foreground) -> bool {
    // Never infer elevation by retrying a failed SendInput. A partial
    // insertion must not result in a second paste or an unexpected UAC.
    let Some(process) = process(target.identity().2) else {
        return false;
    };
    // SAFETY: GetCurrentProcess returns a borrowed pseudohandle.
    elevated(process.as_raw_handle()) == Some(true)
        && elevated(unsafe { GetCurrentProcess() }) == Some(false)
        && same_user(process.as_raw_handle())
}

fn pipe_name(nonce: u128) -> String {
    format!(r"\\.\pipe\mt-paste-{nonce:032x}")
}

fn server(nonce: u128) -> Result<File, String> {
    let name: Vec<_> = pipe_name(nonce).encode_utf16().chain([0]).collect();
    // SAFETY: local, non-inheritable, one outbound message, default process
    // security descriptor. Never open another process's existing pipe.
    let raw = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_TYPE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            128,
            0,
            0,
            null(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(START_FAILED.into());
    }
    // SAFETY: a successful CreateNamedPipeW transfers ownership of one handle.
    Ok(unsafe { File::from_raw_handle(raw) })
}

fn launch(nonce: u128) -> Result<OwnedHandle, String> {
    let path = env::current_exe().map_err(|_| START_FAILED)?;
    let exe: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<_> = format!("{SWITCH} {nonce:032x}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: exe.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_SHOWNOACTIVATE,
        ..Default::default()
    };
    // SAFETY: this dedicated thread owns its COM initialization. All strings
    // survive the call. Only this executable can be selected for elevation.
    unsafe {
        if CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        ) < 0
        {
            return Err(START_FAILED.into());
        }
        let ok = ShellExecuteExW(&mut request);
        let code = GetLastError();
        CoUninitialize();
        if ok == 0 || request.hProcess.is_null() {
            return Err(if code == ERROR_CANCELLED {
                CANCELLED
            } else {
                START_FAILED
            }
            .into());
        }
        Ok(OwnedHandle::from_raw_handle(request.hProcess))
    }
}

fn connected(pipe: &File, expected_pid: u32) -> Result<bool, String> {
    let handle = pipe.as_raw_handle();
    // SAFETY: PIPE_NOWAIT was set when the synchronous pipe was created.
    // In this mode only ERROR_PIPE_CONNECTED establishes a connection.
    unsafe {
        if ConnectNamedPipe(handle, null_mut()) != 0 {
            return Ok(false);
        }
        match GetLastError() {
            ERROR_PIPE_LISTENING => Ok(false),
            ERROR_PIPE_CONNECTED => {
                let mut pid = 0;
                if GetNamedPipeClientProcessId(handle, &mut pid) != 0
                    && pid != 0
                    && pid == expected_pid
                {
                    Ok(true)
                } else {
                    Err(REJECTED.into())
                }
            }
            _ => Err(REJECTED.into()),
        }
    }
}

fn check_wait(owner: &Owner, shutdown: &AtomicBool, deadline: Instant) -> Result<(), String> {
    owner.pump();
    if shutdown.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    if Instant::now() >= deadline {
        return Err(TIMED_OUT.into());
    }
    Ok(())
}

pub(super) struct Permit {
    pipe: File,
    child: OwnedHandle,
}

impl Permit {
    pub(super) fn request(owner: &Owner, shutdown: &AtomicBool) -> Result<Self, String> {
        let nonce = u128::from_le_bytes(native::session_marker()?);
        let pipe = server(nonce)?;
        // ShellExecuteEx may stay in UAC. If MT exits or the deadline passes,
        // drop the listening pipe. A late helper has no way to obtain a job.
        let (tx, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + MAX_UAC;
        check_wait(owner, shutdown, deadline)?;
        thread::Builder::new()
            .name("mt-paste-consent".into())
            .spawn(move || {
                let _ = tx.send(launch(nonce));
            })
            .map_err(|_| START_FAILED)?;
        let child = loop {
            check_wait(owner, shutdown, deadline)?;
            match rx.recv_timeout(TICK) {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(START_FAILED.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        // SAFETY: the handle from SEE_MASK_NOCLOSEPROCESS stays live until
        // completion, keeping its PID pinned for the identity check.
        let pid = unsafe { GetProcessId(child.as_raw_handle()) };
        if pid == 0 {
            return Err(REJECTED.into());
        }
        let deadline = Instant::now() + MAX_CONNECT;
        loop {
            check_wait(owner, shutdown, deadline)?;
            // SAFETY: non-blocking query on the owned process handle.
            if unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } != WAIT_TIMEOUT {
                return Err(REJECTED.into());
            }
            if connected(&pipe, pid)? {
                return Ok(Self { pipe, child });
            }
            thread::sleep(TICK);
        }
    }

    pub(super) fn confirm(
        mut self,
        target: Foreground,
        written: u32,
        owner: &Owner,
        shutdown: &AtomicBool,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        check_wait(owner, shutdown, deadline)?;
        check_paste(
            target.can_paste(),
            modifiers_held(),
            owner.owns_clipboard() && sequence() == written,
        )?;
        let request = Request {
            identity: target.identity(),
            seq: written,
            sent: now_ms(),
        };
        let bytes = request.encode();
        if written == 0 || self.pipe.write(&bytes).ok() != Some(bytes.len()) {
            return Err(REJECTED.into());
        }
        let process = self.child.as_raw_handle();
        loop {
            check_wait(owner, shutdown, deadline)?;
            // SAFETY: bounded wait; read process status only upon exit.
            unsafe {
                match WaitForSingleObject(process, 10) {
                    WAIT_TIMEOUT => continue,
                    WAIT_OBJECT_0 => {
                        let mut code = 0;
                        if GetExitCodeProcess(process, &mut code) == 0 {
                            return Err(REJECTED.into());
                        }
                        return match u8::try_from(code) {
                            Ok(OK) => Ok(()),
                            Ok(STALE) => Err("窗口或剪贴板已更改，已取消管理员粘贴".into()),
                            Ok(FAILED) => Err("未能自动粘贴，内容已复制".into()),
                            _ => Err(REJECTED.into()),
                        };
                    }
                    _ => return Err(REJECTED.into()),
                }
            }
        }
    }
}

fn now_ms() -> u64 {
    // SAFETY: the same monotonic system tick counter is visible to both processes.
    unsafe { GetTickCount64() }
}

type Identity = (usize, u32, u32);
#[derive(Debug, PartialEq, Eq)]
struct Request {
    identity: Identity,
    seq: u32,
    sent: u64,
}

impl Request {
    // Fixed wire representation, independent of Rust padding and pointer width.
    fn encode(&self) -> [u8; 28] {
        let (hwnd, tid, pid) = self.identity;
        let mut buf = [0; 28];
        buf[..8].copy_from_slice(&(hwnd as u64).to_le_bytes());
        buf[8..12].copy_from_slice(&tid.to_le_bytes());
        buf[12..16].copy_from_slice(&pid.to_le_bytes());
        buf[16..20].copy_from_slice(&self.seq.to_le_bytes());
        buf[20..].copy_from_slice(&self.sent.to_le_bytes());
        buf
    }

    fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != 28 {
            return None;
        }
        let hwnd = usize::try_from(u64::from_le_bytes(buf[..8].try_into().ok()?)).ok()?;
        let tid = u32::from_le_bytes(buf[8..12].try_into().ok()?);
        let pid = u32::from_le_bytes(buf[12..16].try_into().ok()?);
        let seq = u32::from_le_bytes(buf[16..20].try_into().ok()?);
        let sent = u64::from_le_bytes(buf[20..].try_into().ok()?);
        (hwnd != 0 && tid != 0 && pid != 0 && seq != 0).then_some(Self {
            identity: (hwnd, tid, pid),
            seq,
            sent,
        })
    }

    fn matches(&self, identity: Identity, seq: u32, now: u64) -> bool {
        identity == self.identity
            && seq == self.seq
            && now
                .checked_sub(self.sent)
                .is_some_and(|elapsed| elapsed < MAX_SEND_MS)
    }
}

fn client(nonce: u128) -> Option<(File, u32)> {
    // A local server must never be able to impersonate the elevated client.
    let pipe = OpenOptions::new()
        .read(true)
        .security_qos_flags(SECURITY_ANONYMOUS)
        .open(pipe_name(nonce))
        .ok()?;
    let mut pid = 0;
    // SAFETY: the output PID lives for the call and the client owns its handle.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return None;
    }
    Some((pipe, pid))
}

fn read_request(pipe: &mut File) -> Option<Request> {
    let mut buf = [0; 28];
    let deadline = Instant::now() + MAX_CONNECT;
    while Instant::now() < deadline {
        let mut available = 0;
        // SAFETY: one client thread, no pending IO, no data buffer requested.
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return None;
        }
        if available == 0 {
            thread::sleep(TICK);
            continue;
        }
        if available != buf.len() as u32 {
            return None;
        }
        pipe.read_exact(&mut buf).ok()?;
        return Request::decode(&buf);
    }
    None
}

fn run_once(nonce: u128) -> Option<u8> {
    // SAFETY: the process pseudohandle is borrowed.
    if elevated(unsafe { GetCurrentProcess() }) != Some(true) {
        return None;
    }
    let (mut pipe, pid) = client(nonce)?;
    let parent = query_process(
        pid,
        windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE,
    )?;
    let host = parent.as_raw_handle();
    if !same_program(host) || !same_user(host) || elevated(host) != Some(false) {
        return None;
    }
    let request = read_request(&mut pipe)?;
    let Some(target) = Foreground::capture() else {
        return Some(STALE);
    };
    if !request.matches(target.identity(), sequence(), now_ms()) {
        return Some(STALE);
    }
    let destination = process(target.identity().2)?;
    if elevated(destination.as_raw_handle()) != Some(true)
        || !same_user(destination.as_raw_handle())
    {
        return None;
    }
    let mut writer = 0;
    // SAFETY: verify that the clipboard still belongs to the live GUI process.
    // No clipboard content is read by the elevated process.
    unsafe {
        let owner = GetClipboardOwner();
        if owner.is_null()
            || GetWindowThreadProcessId(owner, &mut writer) == 0
            || writer != pid
            || WaitForSingleObject(host, 0) != WAIT_TIMEOUT
        {
            return Some(STALE);
        }
    }
    if modifiers_held()
        || !target.can_paste()
        || !request.matches(target.identity(), sequence(), now_ms())
    {
        return Some(STALE);
    }
    Some(if paste().is_ok() { OK } else { FAILED })
}

fn parse_nonce(value: &str) -> Option<u128> {
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u128::from_str_radix(value, 16).ok().filter(|n| *n != 0)
}

pub(crate) fn helper_main() -> Option<ExitCode> {
    let mut args = env::args_os().skip(1);
    if args.next()? != SWITCH {
        return None;
    }
    let result = args
        .next()
        .filter(|_| args.next().is_none())
        .and_then(|s| parse_nonce(s.to_str()?))
        .and_then(run_once);
    Some(result.map_or(ExitCode::FAILURE, ExitCode::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_accepts_only_a_local_random_nonce() {
        for input in [
            "",
            "0123",
            "00000000000000000000000000000000",
            r"\\server\pipe\mt",
            "-00112233445566778899aabbccddeef",
            "+00112233445566778899aabbccddeef",
        ] {
            assert_eq!(parse_nonce(input), None);
        }
        assert_eq!(
            parse_nonce("0123456789abcdef0123456789abcdef"),
            Some(0x0123456789abcdef0123456789abcdef)
        );
    }

    #[test]
    fn paste_is_bound_to_the_exact_target_sequence_and_deadline() {
        let req = Request {
            identity: (7142, 10, 8),
            seq: 1234,
            sent: 2000,
        };
        assert_eq!(Request::decode(&req.encode()).as_ref(), Some(&req));
        assert!(req.matches(req.identity, 1234, 2001));
        for identity in [(56, 10, 8), (7142, 9, 8), (7142, 10, 12)] {
            assert!(!req.matches(identity, 1234, 2012));
        }
        assert!(!req.matches(req.identity, 1235, 2012));
        assert!(!req.matches(req.identity, 1234, 1999));
        assert!(!req.matches(req.identity, 1234, 2000 + MAX_SEND_MS));
        assert!(Request::decode(&[0; 28]).is_none());
        assert!(Request::decode(&req.encode()[..27]).is_none());
        assert!(Request::decode(&[1; 29]).is_none());
    }

    #[test]
    fn one_way_transport_checks_both_peer_ids_without_elevation_or_input() {
        let nonce = u128::from_le_bytes(native::session_marker().unwrap());
        let mut tx = server(nonce).unwrap();
        let (mut rx, peer) = client(nonce).unwrap();
        assert_eq!(peer, std::process::id());
        assert!(connected(&tx, std::process::id()).unwrap());
        assert!(connected(&tx, 0).is_err());
        let query = process(peer).unwrap();
        assert!(same_program(query.as_raw_handle()));
        assert!(same_user(query.as_raw_handle()));
        assert!(elevated(query.as_raw_handle()).is_some());
        let sample = Request {
            identity: (1, 2, 3),
            seq: 123,
            sent: now_ms(),
        };
        tx.write_all(&sample.encode()).unwrap();
        assert_eq!(read_request(&mut rx), Some(sample));
    }
}
