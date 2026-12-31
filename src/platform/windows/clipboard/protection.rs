//! Bind the database key to the interactive Windows user. No machine-wide
//! fallback, interactive prompt or key recovery in a different account.
use std::{
    ptr::{null, null_mut},
    slice,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    // SAFETY: Fixed-size buffer is writable for its declared length.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            N as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err("系统随机数不可用".into());
    }
    Ok(bytes)
}

fn transform(input: &[u8], seal: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().map_err(|_| "历史密钥格式错误")?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: DPAPI reads source during this call, returning a LocalAlloc
    // buffer only on success. Never request or log the key description.
    let ok = unsafe {
        if seal {
            CryptProtectData(&source, null(), null(), null(), null(), flags, &mut out)
        } else {
            CryptUnprotectData(&source, null_mut(), null(), null(), null(), flags, &mut out)
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err(if seal {
            "Windows 无法保护历史密钥"
        } else {
            "无法解锁历史，请使用原 Windows 账户"
        }
        .into());
    }
    // SAFETY: A successful DPAPI call owns out.cbData initialized bytes.
    unsafe {
        let data = slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let bytes = Zeroizing::new(data.to_vec());
        data.zeroize();
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}

pub(crate) fn wrap(key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, String> {
    transform(key, true)
}
pub(crate) fn unwrap(blob: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    if blob.is_empty() || blob.len() > 16384 {
        return Err("历史密钥无效".into());
    }
    transform(blob, false)
}
