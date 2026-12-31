use super::{INVALID, Result, owned};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree, WAIT_TIMEOUT},
    Security::{
        Authorization::ConvertSidToStringSidW, GetSidSubAuthority, GetSidSubAuthorityCount,
        GetTokenInformation, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, TOKEN_QUERY,
        TokenElevation, TokenIntegrityLevel, TokenSessionId, TokenUser,
    },
    System::{
        SystemServices::{
            SECURITY_MANDATORY_HIGH_RID, SECURITY_MANDATORY_MEDIUM_RID,
            SECURITY_MANDATORY_SYSTEM_RID,
        },
        Threading::{
            OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            QueryFullProcessImageNameW, WaitForSingleObject,
        },
    },
};

/// Compare the caller and peer using process handles, never command-line
/// claims. A UAC credential prompt for a different account is not supported.
#[derive(PartialEq, Eq)]
pub(super) struct Identity {
    pub image: Vec<u16>,
    pub user: String,
    session: u32,
}

impl Identity {
    /// Retain a handle for the entire dispatch. A high-integrity application
    /// can belong to another account on the same interactive desktop.
    pub(super) fn target(&self, pid: u32) -> Result<OwnedHandle> {
        // SAFETY: limited query and wait rights only.
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        })?;
        let target = Self::read(process.as_raw_handle(), true)?;
        if target.user != self.user
            || target.session != self.session
            || unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_TIMEOUT
        {
            return Err(INVALID);
        }
        Ok(process)
    }

    pub(super) fn read(process: HANDLE, elevated: bool) -> Result<Self> {
        let mut image = vec![0; 32768];
        let mut size = image.len() as u32;
        let mut token = null_mut();
        // SAFETY: all output buffers are local. A successful token open
        // transfers one query-only handle to the owned wrapper.
        unsafe {
            if QueryFullProcessImageNameW(process, 0, image.as_mut_ptr(), &mut size) == 0
                || size == 0
                || size as usize >= image.len()
                || OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0
            {
                return Err(INVALID);
            }
        }
        image.truncate(size as usize + 1);
        let token = owned(token)?;
        let handle = token.as_raw_handle();
        let mut used = 0;
        let mut word = |class| {
            let mut data = 0u32;
            // SAFETY: TokenSessionId and TOKEN_ELEVATION are single DWORDs.
            let ok =
                unsafe { GetTokenInformation(handle, class, (&raw mut data).cast(), 4, &mut used) };
            (ok != 0 && used == 4).then_some(data).ok_or(INVALID)
        };
        let session = word(TokenSessionId)?;
        if session == 0 || (word(TokenElevation)? != 0) != elevated {
            return Err(INVALID);
        }

        // TOKEN_USER and TOKEN_MANDATORY_LABEL both have one
        // SID_AND_ATTRIBUTES followed by the variable-sized SID. Do not move
        // the storage while the embedded pointer references it.
        #[repr(C)]
        struct SidBuffer {
            entry: SID_AND_ATTRIBUTES,
            storage: [u8; SECURITY_MAX_SID_SIZE as usize],
        }
        let sid = |class, buffer: &mut SidBuffer| {
            let mut bytes = 0;
            // SAFETY: the caller owns a properly aligned buffer with space
            // for the largest possible SID for each of these token classes.
            let ok = unsafe {
                GetTokenInformation(
                    handle,
                    class,
                    (buffer as *mut SidBuffer).cast(),
                    size_of::<SidBuffer>() as u32,
                    &mut bytes,
                )
            };
            let sid = buffer.entry.Sid;
            (ok != 0 && !sid.is_null()).then_some(sid).ok_or(INVALID)
        };
        let mut buffer = SidBuffer {
            entry: SID_AND_ATTRIBUTES::default(),
            storage: [0; SECURITY_MAX_SID_SIZE as usize],
        };
        // SAFETY: each queried SID is consumed before the next call reuses
        // its storage. The converted SID is allocated and freed by Windows.
        let user = unsafe {
            let label = sid(TokenIntegrityLevel, &mut buffer)?;
            let last = (*GetSidSubAuthorityCount(label))
                .checked_sub(1)
                .ok_or(INVALID)?;
            let level = *GetSidSubAuthority(label, u32::from(last)) as i32;
            let levels = if elevated {
                SECURITY_MANDATORY_HIGH_RID..SECURITY_MANDATORY_SYSTEM_RID
            } else {
                SECURITY_MANDATORY_MEDIUM_RID..SECURITY_MANDATORY_HIGH_RID
            };
            if !levels.contains(&level) {
                return Err(INVALID);
            }
            let mut text = null_mut();
            if ConvertSidToStringSidW(sid(TokenUser, &mut buffer)?, &mut text) == 0 {
                return Err(INVALID);
            }
            let name = windows_core::PWSTR(text).to_string();
            LocalFree(text.cast());
            name.map_err(|_| INVALID)?
        };
        Ok(Self {
            image,
            user,
            session,
        })
    }
}
