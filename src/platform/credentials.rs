//! Windows DPAPI owns returned buffers; wipe and free them after making the owned copy.
use crate::auth::Secret;
use std::io;

pub fn protect(data: &[u8], binding: &[u8]) -> io::Result<Vec<u8>> {
    transform(data, binding, true)
}
pub fn unprotect(data: &[u8], binding: &[u8]) -> io::Result<Secret> {
    transform(data, binding, false).map(Secret::from_bytes)
}

#[cfg(windows)]
fn transform(data: &[u8], binding: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes
                .len()
                .try_into()
                .map_err(|_| io::Error::other("Password data is too large"))?,
            // DPAPI treats the input buffers as read-only despite the mutable pointer type.
            pbData: bytes.as_ptr().cast_mut(),
        })
    }
    let input = blob(data)?;
    let entropy = blob(binding)?;
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // No machine-wide scope or UI prompts: protection belongs to the current Windows user.
    let result = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    // On success DPAPI transfers one LocalAlloc buffer, valid for cbData bytes, to us.
    // It never leaves this thread. Zero the plaintext allocation before releasing it.
    let bytes = if output.cbData == 0 {
        vec![]
    } else {
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec()
    };
    if !output.pbData.is_null() {
        unsafe {
            for index in 0..output.cbData as usize {
                std::ptr::write_volatile(output.pbData.add(index), 0);
            }
            std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
            LocalFree(output.pbData.cast());
        }
    }
    Ok(bytes)
}
#[cfg(not(windows))]
fn transform(_: &[u8], _: &[u8], _: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Saved passwords require Windows DPAPI",
    ))
}
