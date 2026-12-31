//! A single message-mode connection. Neither endpoint ever accepts a second
//! peer. Every pending operation is tied to the original process handle.
use super::{FAILED, INVALID, Identity, Result, START_MS, owned, wide};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, LocalFree, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
        ReadFile, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, SYNCHRONIZE, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_MESSAGE, PeekNamedPipe, SetNamedPipeHandleState,
        },
        Threading::{
            CreateEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

pub(super) fn listen(name: &[u16], user: &str) -> Result<OwnedHandle> {
    let sddl = wide(&format!("D:P(A;;GA;;;{user})"));
    let mut security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    // SAFETY: the DACL contains only the SID from our own process token.
    // Windows copies it before returning the non-inheritable pipe handle.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut security.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return Err(INVALID);
        }
        let handle = CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            256,
            256,
            0,
            &security,
        );
        LocalFree(security.lpSecurityDescriptor);
        owned(handle)
    }
}

pub(super) struct Pipe {
    endpoint: OwnedHandle,
    peer: OwnedHandle,
    server: bool,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if self.server {
            // SAFETY: this endpoint owns the only instance. Discard unread
            // messages rather than flushing actions during retirement.
            unsafe { DisconnectNamedPipe(self.endpoint.as_raw_handle()) };
        }
    }
}

enum Operation<'a> {
    Connect,
    Send(&'a [u8]),
    Receive(&'a mut [u8]),
}

impl Pipe {
    pub(super) fn accept(endpoint: OwnedHandle, peer: OwnedHandle, pid: u32) -> Result<Self> {
        let pipe = Self {
            endpoint,
            peer,
            server: true,
        };
        pipe.transfer(Operation::Connect, START_MS)?;
        let mut client = 0;
        // SAFETY: local output, known server endpoint.
        let ok = unsafe { GetNamedPipeClientProcessId(pipe.endpoint.as_raw_handle(), &mut client) };
        if ok == 0 || pid == 0 || pid != client {
            return Err(INVALID);
        }
        Ok(pipe)
    }

    pub(super) fn join(name: &[u16], pid: u32) -> Result<Self> {
        // SAFETY: local pipe name with a fixed prefix and numeric suffix.
        // Never grant the lower-integrity server permission to impersonate
        // the helper or grant the client FILE_CREATE_PIPE_INSTANCE.
        unsafe {
            let peer = owned(OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            ))?;
            let endpoint = owned(CreateFileW(
                name.as_ptr(),
                FILE_READ_DATA
                    | FILE_READ_ATTRIBUTES
                    | FILE_WRITE_DATA
                    | FILE_WRITE_ATTRIBUTES
                    | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                null_mut(),
            ))?;
            let raw = endpoint.as_raw_handle();
            let mut server = 0;
            if GetNamedPipeServerProcessId(raw, &mut server) == 0
                || server != pid
                || SetNamedPipeHandleState(raw, &PIPE_READMODE_MESSAGE, null(), null()) == 0
            {
                return Err(INVALID);
            }
            Ok(Self {
                endpoint,
                peer,
                server: false,
            })
        }
    }

    pub(super) fn verify(&self, local: &Identity, elevated_peer: bool) -> Result<()> {
        let remote = Identity::read(self.peer.as_raw_handle(), elevated_peer)?;
        if remote != *local || !self.alive() {
            return Err(INVALID);
        }
        Ok(())
    }

    pub(super) fn alive(&self) -> bool {
        // SAFETY: non-blocking queries. The endpoint is always overlapped.
        unsafe {
            WaitForSingleObject(self.peer.as_raw_handle(), 0) == WAIT_TIMEOUT
                && PeekNamedPipe(
                    self.endpoint.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                ) != 0
        }
    }

    pub(super) fn send(&self, frame: &[u8], wait_ms: u32) -> Result<()> {
        self.transfer(Operation::Send(frame), wait_ms)
    }

    pub(super) fn receive<const N: usize>(&self, wait_ms: u32) -> Result<[u8; N]> {
        let mut frame = [0; N];
        self.transfer(Operation::Receive(&mut frame), wait_ms)?;
        Ok(frame)
    }

    fn transfer(&self, operation: Operation<'_>, wait_ms: u32) -> Result<()> {
        let endpoint = self.endpoint.as_raw_handle();
        let peer = self.peer.as_raw_handle();
        // SAFETY: a dedicated manual-reset event, OVERLAPPED, and the
        // borrowed frame all outlive the operation, including cancellation.
        unsafe {
            let event = owned(CreateEventW(null(), 1, 0, null()))?;
            let handles = [peer, event.as_raw_handle()];
            let mut pending = OVERLAPPED {
                hEvent: handles[1],
                ..Default::default()
            };
            let (done, expected) = match operation {
                Operation::Connect => (ConnectNamedPipe(endpoint, &mut pending), None),
                Operation::Send(data) => (
                    WriteFile(
                        endpoint,
                        data.as_ptr(),
                        data.len() as u32,
                        null_mut(),
                        &mut pending,
                    ),
                    Some(data.len()),
                ),
                Operation::Receive(data) => (
                    ReadFile(
                        endpoint,
                        data.as_mut_ptr(),
                        data.len() as u32,
                        null_mut(),
                        &mut pending,
                    ),
                    Some(data.len()),
                ),
            };
            let mut count = 0;
            if done == 0 {
                match GetLastError() {
                    // The helper may open its end before ShellExecuteExW returns.
                    ERROR_PIPE_CONNECTED if expected.is_none() => return Ok(()),
                    ERROR_IO_PENDING => {}
                    _ => return Err(FAILED),
                }
                if WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) != WAIT_OBJECT_0 + 1 {
                    CancelIoEx(endpoint, &pending);
                    // Cancellation alone does not end the kernel's borrow.
                    GetOverlappedResult(endpoint, &pending, &mut count, 1);
                    return Err(FAILED);
                }
            }
            if GetOverlappedResult(endpoint, &pending, &mut count, 1) == 0
                || expected.is_some_and(|n| n != count as usize)
            {
                return Err(FAILED);
            }
        }
        Ok(())
    }
}
