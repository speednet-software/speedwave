#![expect(
    unsafe_code,
    reason = "Registry FFI boundary; every block has a SAFETY comment"
)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegGetValueW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};

const NATIVE_HOSTS_KEY: &str = r"Software\Google\Chrome\NativeMessagingHosts";

pub(super) fn set_native_host_manifest(name: &str, manifest: &Path) -> Result<(), String> {
    let subkey = host_key(name);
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

pub(super) fn remove_native_host_manifest(name: &str, manifest: &Path) -> Result<(), String> {
    let subkey = host_key(name);
    let Some(registered) = registered_manifest(&subkey)? else {
        return Ok(());
    };
    if !same_path(&registered, manifest) {
        return Ok(());
    }
    // SAFETY: `subkey` is a NUL-terminated UTF-16 buffer that outlives the call and names a key
    // below HKEY_CURRENT_USER, which is always open.
    let deleted = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey.as_ptr()) };
    match deleted {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        other => Err(format!("RegDeleteKeyW failed with {other}")),
    }
}

fn registered_manifest(subkey: &[u16]) -> Result<Option<String>, String> {
    let mut bytes: u32 = 0;
    // SAFETY: `subkey` is NUL-terminated and outlives the call; a null value name reads the
    // default value; a null data pointer with a valid size pointer asks only for the size.
    let sized = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            std::ptr::null(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    if sized == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if sized != ERROR_SUCCESS {
        return Err(format!("RegGetValueW failed with {sized}"));
    }
    let mut value = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: `value` holds at least `bytes` bytes and outlives the call; the other arguments
    // are as above.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            std::ptr::null(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match read {
        ERROR_SUCCESS => {
            let len = value.iter().position(|&c| c == 0).unwrap_or(value.len());
            Ok(Some(String::from_utf16_lossy(&value[..len])))
        }
        ERROR_FILE_NOT_FOUND => Ok(None),
        other => Err(format!("RegGetValueW failed with {other}")),
    }
}

fn same_path(registered: &str, manifest: &Path) -> bool {
    registered.to_lowercase() == manifest.to_string_lossy().to_lowercase()
}

fn host_key(name: &str) -> Vec<u16> {
    wide(&format!(r"{NATIVE_HOSTS_KEY}\{name}"))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn test_name() -> String {
        format!("dev.speedwave.browser.test-{}", std::process::id())
    }

    fn registered(name: &str) -> Option<String> {
        registered_manifest(&host_key(name)).unwrap()
    }

    #[test]
    fn the_key_is_removed_only_while_it_names_this_manifest() {
        let name = test_name();
        let ours = Path::new(r"C:\Users\a\.speedwave\browser\host\dev.speedwave.browser.json");
        let theirs =
            Path::new(r"C:\Users\a\.speedwave-dev\browser\host\dev.speedwave.browser.json");
        set_native_host_manifest(&name, ours).unwrap();
        assert_eq!(registered(&name).as_deref(), ours.to_str());

        remove_native_host_manifest(&name, theirs).unwrap();
        assert_eq!(
            registered(&name).as_deref(),
            ours.to_str(),
            "another data dir's key stays"
        );

        remove_native_host_manifest(&name, Path::new(&ours.to_string_lossy().to_uppercase()))
            .unwrap();
        assert_eq!(registered(&name), None);
        remove_native_host_manifest(&name, ours).unwrap();
    }
}
