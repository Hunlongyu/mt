//! Password work for the privacy curtain. Call from a worker thread.
use std::ptr::{null, null_mut};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_ALG_HANDLE_HMAC_FLAG, BCRYPT_SHA256_ALGORITHM,
    BCryptCloseAlgorithmProvider, BCryptDeriveKeyPBKDF2, BCryptOpenAlgorithmProvider,
};
use zeroize::Zeroizing;

const ERROR: &str = "Windows 无法处理锁屏密码";

pub(crate) fn salt() -> Result<[u8; 16], &'static str> {
    super::clipboard::protection::random().map_err(|_| "系统随机数不可用，无法设置锁屏密码")
}

struct Provider(BCRYPT_ALG_HANDLE);

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: Only a successful BCryptOpenAlgorithmProvider creates a Provider.
        unsafe { BCryptCloseAlgorithmProvider(self.0, 0) };
    }
}

pub(crate) fn derive(password: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    // The work factor belongs to screen-lock-rust.json version 1. Do not accept
    // potentially unbounded iteration counts from a local file.
    const ITERATIONS: u64 = 600_000;
    let len = u32::try_from(password.len()).map_err(|_| ERROR)?;
    let mut handle = null_mut();
    // SAFETY: The system provider writes one owned handle on success.
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut handle,
            BCRYPT_SHA256_ALGORITHM,
            null(),
            BCRYPT_ALG_HANDLE_HMAC_FLAG,
        )
    } < 0
    {
        return Err(ERROR);
    }
    let provider = Provider(handle);
    let mut key = Zeroizing::new([0; 32]);
    // SAFETY: The HMAC provider and both borrowed buffers live through the
    // synchronous call. CNG writes only to the fixed-size output buffer.
    if unsafe {
        BCryptDeriveKeyPBKDF2(
            provider.0,
            password.as_ptr(),
            len,
            salt.as_ptr(),
            salt.len() as u32,
            ITERATIONS,
            key.as_mut_ptr(),
            key.len() as u32,
            0,
        )
    } < 0
    {
        return Err(ERROR);
    }
    Ok(key)
}
