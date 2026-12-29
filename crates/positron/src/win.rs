//! Small helpers over raw Win32: strings, handles and the registry.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ,
    KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_ACCESS_RIGHTS};

pub use windows_sys::Win32::System::Registry::REG_EXPAND_SZ;

/// The two registry trees Positron reads. It writes only to the user's.
#[derive(Clone, Copy)]
pub enum Root {
    User,
    Machine,
}

impl Root {
    fn key(self) -> HKEY {
        match self {
            Self::User => HKEY_CURRENT_USER,
            Self::Machine => HKEY_LOCAL_MACHINE,
        }
    }
}

/// Encodes a string as null-terminated UTF-16.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Decodes UTF-16 up to the first null.
pub fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Removes control and text-direction characters. Names come from other
/// programs' files and windows, so they must not be able to drive a terminal
/// or disguise themselves in a dialog.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Loads later DLLs only from System32, never from the program's own folder.
pub fn harden_dll_search() {
    // SAFETY: takes a flag only and affects this process alone.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Opens a process, returning `None` when it is gone or access is denied.
pub fn open_process(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    // SAFETY: OpenProcess takes no pointers; a non-null result is a handle we own.
    unsafe {
        let handle = OpenProcess(access, 0, pid);
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

pub fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle()
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by this module and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

/// Reads a string value. `REG_EXPAND_SZ` data is expanded.
pub fn reg_string(root: Root, path: &str, name: &str) -> Option<String> {
    let (path, name) = (wide(path), wide(name));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: every pointer refers to a live buffer and `size` is its length in bytes.
    let status = unsafe {
        RegGetValueW(
            root.key(),
            path.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then(|| from_wide(&buffer))
}

/// Reads a string value exactly as stored, with its type. A missing value is `None`.
pub fn reg_string_unexpanded(
    root: Root,
    path: &str,
    name: &str,
) -> io::Result<Option<(String, u32)>> {
    let mut key = null_mut();
    let (path, name) = (wide(path), wide(name));
    // SAFETY: the pointers are live; on success the key is owned by `Key`.
    unsafe {
        check(RegOpenKeyExW(root.key(), path.as_ptr(), 0, KEY_READ, &mut key))?;
        let key = Key(key);
        let (mut kind, mut size) = (0u32, 0u32);
        let status =
            RegQueryValueExW(key.0, name.as_ptr(), null(), &mut kind, null_mut(), &mut size);
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut size = (buffer.len() * 2) as u32;
        check(RegQueryValueExW(
            key.0,
            name.as_ptr(),
            null(),
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut size,
        ))?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the registry value is not text",
            ));
        }
        Ok(Some((from_wide(&buffer), kind)))
    }
}

fn create(root: Root, path: &str) -> io::Result<Key> {
    let path = wide(path);
    let mut key = null_mut();
    // SAFETY: the pointers are live; on success the key is owned by `Key`.
    unsafe {
        check(RegCreateKeyExW(
            root.key(),
            path.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        ))?;
    }
    Ok(Key(key))
}

fn set(root: Root, path: &str, name: &str, kind: u32, data: &[u8]) -> io::Result<()> {
    let key = create(root, path)?;
    let name = wide(name);
    // SAFETY: `data` is live and its exact length is passed.
    check(unsafe {
        RegSetValueExW(key.0, name.as_ptr(), 0, kind, data.as_ptr(), data.len() as u32)
    })
}

pub fn reg_set_text(root: Root, path: &str, name: &str, value: &str, kind: u32) -> io::Result<()> {
    let bytes: Vec<u8> = wide(value).iter().flat_map(|c| c.to_le_bytes()).collect();
    set(root, path, name, kind, &bytes)
}

pub fn reg_set_string(root: Root, path: &str, name: &str, value: &str) -> io::Result<()> {
    reg_set_text(root, path, name, value, REG_SZ)
}

pub fn reg_set_dword(root: Root, path: &str, name: &str, value: u32) -> io::Result<()> {
    set(root, path, name, REG_DWORD, &value.to_le_bytes())
}

/// Deletes a value. A value that is already missing counts as success.
pub fn reg_delete_value(root: Root, path: &str, name: &str) -> io::Result<()> {
    let (path, name) = (wide(path), wide(name));
    let mut key = null_mut();
    // SAFETY: the pointers are live; on success the key is owned by `Key`.
    unsafe {
        let status = RegOpenKeyExW(root.key(), path.as_ptr(), 0, KEY_SET_VALUE, &mut key);
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        check(status)?;
        let key = Key(key);
        match RegDeleteValueW(key.0, name.as_ptr()) {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        }
    }
}

/// Deletes a key that has no subkeys. A key that is already missing counts as success.
pub fn reg_delete_key(root: Root, path: &str) -> io::Result<()> {
    let path = wide(path);
    // SAFETY: `path` is a live null-terminated string.
    match unsafe { RegDeleteKeyExW(root.key(), path.as_ptr(), 0, 0) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => check(status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_and_stops_at_null() {
        assert_eq!(from_wide(&wide("Café ☕")), "Café ☕");
        assert_eq!(from_wide(&[65, 0, 66]), "A");
    }

    #[test]
    fn names_from_other_programs_cannot_carry_control_characters() {
        assert_eq!(sanitize("  Sl\u{1b}[31mack\r\n"), "Sl[31mack");
        assert_eq!(sanitize("exe.\u{202e}gpj"), "exe.gpj");
        assert_eq!(sanitize(&"x".repeat(500)).len(), 120);
    }
}
