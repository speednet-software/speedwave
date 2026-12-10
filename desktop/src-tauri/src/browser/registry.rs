#![expect(
    unsafe_code,
    reason = "Registry FFI boundary; every block has a SAFETY comment"
)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ,
};

const NATIVE_HOSTS_KEY: &str = r"Software\Google\Chrome\NativeMessagingHosts";

pub(super) fn set_native_host_manifest(name: &str, manifest: &Path) -> Result<(), String> {
    let subkey = wide(&format!(r"{NATIVE_HOSTS_KEY}\{name}"));
    let value: Vec<u16> = manifest
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let bytes = u32::try_from(value.len() * 2).map_err(|_| "manifest path too long".to_string())?;
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is a NUL-terminated UTF-16 buffer that outlives the call, the class and
    // security attributes are null as the API allows, and `key` is a valid out pointer.
    let created = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if created != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyExW failed with {created}"));
    }
    // SAFETY: `key` was opened above with KEY_SET_VALUE; a null value name sets the default
    // value; `value` is a NUL-terminated UTF-16 buffer of `bytes` bytes that outlives the call.
    let set = unsafe {
        RegSetValueExW(
            key,
            std::ptr::null(),
            0,
            REG_SZ,
            value.as_ptr().cast::<u8>(),
            bytes,
        )
    };
    // SAFETY: `key` is the valid handle opened above and is closed exactly once, here.
    unsafe { RegCloseKey(key) };
    if set != ERROR_SUCCESS {
        return Err(format!("RegSetValueExW failed with {set}"));
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
