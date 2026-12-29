//! Start menu shortcuts that open a web app directly in the browser.
//!
//! The shortcut points at the browser itself, so it needs no Positron process
//! and keeps working if Positron is closed or removed.

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, STGM_READ,
};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::UI::Shell::{FOLDERID_Programs, SHGetKnownFolderPath};

use crate::apps::WebApp;
use crate::browser::Browser;
use crate::evidence::folder;
use crate::settings::{self, ShortcutRecord};
use crate::weburl::WebUrl;
use crate::win::{from_wide, wide};

fn check(status: HRESULT) -> io::Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status))
    }
}

/// Keeps COM initialised on this thread while alive.
pub struct Com(bool);

impl Com {
    pub fn new() -> Self {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: balanced by CoUninitialize in `drop` when it succeeds.
        Self(unsafe { CoInitializeEx(null(), flags) } >= 0)
    }
}

impl Default for Com {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful call in `new`.
            unsafe { CoUninitialize() };
        }
    }
}

type Method = *const c_void;

#[repr(C)]
struct UnknownVtbl {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// `IShellLinkW`, in the order of shobjidl_core.h. Unused methods are opaque.
#[repr(C)]
struct ShellLinkVtbl {
    base: UnknownVtbl,
    get_path: unsafe extern "system" fn(*mut c_void, PWSTR, i32, *mut c_void, u32) -> HRESULT,
    _id_list: [Method; 2],
    _get_description: Method,
    set_description: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    _get_working_directory: Method,
    set_working_directory: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_arguments: unsafe extern "system" fn(*mut c_void, PWSTR, i32) -> HRESULT,
    set_arguments: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    _hotkey_and_show: [Method; 4],
    _get_icon_location: Method,
    set_icon_location: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    _relative_path_and_resolve: [Method; 2],
    set_path: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
}

/// `IPersistFile`, in the order of objidl.h.
#[repr(C)]
struct PersistFileVtbl {
    base: UnknownVtbl,
    _class_and_dirty: [Method; 2],
    load: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
    save: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    _rest: [Method; 2],
}

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_SHELL_LINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

/// An owned COM interface pointer whose first field is a pointer to `V`.
struct Interface<V>(*mut c_void, std::marker::PhantomData<V>);

impl<V> Interface<V> {
    fn table(&self) -> &V {
        // SAFETY: a COM object starts with a pointer to its method table, which
        // outlives the reference we hold.
        unsafe { &**self.0.cast::<*const V>() }
    }
}

impl<V> Drop for Interface<V> {
    fn drop(&mut self) {
        // SAFETY: every interface starts with IUnknown, and we own one reference.
        unsafe { ((**self.0.cast::<*const UnknownVtbl>()).release)(self.0) };
    }
}

fn new_link() -> io::Result<(Interface<ShellLinkVtbl>, Interface<PersistFileVtbl>)> {
    let mut link = null_mut();
    let mut file = null_mut();
    // SAFETY: outputs are live; each pointer is owned by `Interface` on success.
    unsafe {
        check(CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_SHELL_LINK,
            &mut link,
        ))?;
        let link = Interface::<ShellLinkVtbl>(link, std::marker::PhantomData);
        check((link.table().base.query)(link.0, &IID_PERSIST_FILE, &mut file))?;
        Ok((link, Interface(file, std::marker::PhantomData)))
    }
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    path.to_str()
        .map(wide)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path is not valid text"))
}

/// Writes a shortcut that starts `target` with `arguments`.
pub fn write(path: &Path, target: &str, arguments: &str, description: &str) -> io::Result<()> {
    let _com = Com::new();
    let (link, file) = new_link()?;
    let table = link.table();
    let strings = [target, arguments, description, folder(target)].map(wide);
    let path = wide_path(path)?;
    // SAFETY: all strings are null-terminated and live across the calls.
    unsafe {
        check((table.set_path)(link.0, strings[0].as_ptr()))?;
        check((table.set_arguments)(link.0, strings[1].as_ptr()))?;
        check((table.set_description)(link.0, strings[2].as_ptr()))?;
        check((table.set_working_directory)(link.0, strings[3].as_ptr()))?;
        check((table.set_icon_location)(link.0, strings[0].as_ptr(), 0))?;
        check((file.table().save)(file.0, path.as_ptr(), 1))
    }
}

/// Reads a shortcut's target and arguments.
pub fn read(path: &Path) -> io::Result<(String, String)> {
    let _com = Com::new();
    let (link, file) = new_link()?;
    let path = wide_path(path)?;
    let mut target = vec![0u16; 1024];
    let mut arguments = vec![0u16; 2048];
    // SAFETY: buffers are live and their lengths are passed in characters.
    unsafe {
        check((file.table().load)(file.0, path.as_ptr(), STGM_READ))?;
        let table = link.table();
        check((table.get_path)(link.0, target.as_mut_ptr(), target.len() as i32, null_mut(), 0))?;
        let length = arguments.len() as i32;
        check((table.get_arguments)(link.0, arguments.as_mut_ptr(), length))?;
    }
    Ok((from_wide(&target), from_wide(&arguments)))
}

/// The user's Start menu programs folder.
pub fn programs_folder() -> io::Result<PathBuf> {
    let mut path: PWSTR = null_mut();
    // SAFETY: Windows allocates the string; it is copied, then freed once.
    unsafe {
        let status = SHGetKnownFolderPath(&FOLDERID_Programs, 0, null_mut(), &mut path);
        let result = check(status).map(|()| {
            let length = (0..).take_while(|&i| *path.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(path, length))
        });
        CoTaskMemFree(path.cast());
        result.map(PathBuf::from)
    }
}

/// Explorer expands `%NAME%` in shortcut arguments. An address such as
/// `/a%ADDR%20b` would silently change if a variable of that name existed.
fn survives_expansion(url: &WebUrl) -> bool {
    let source = wide(url.as_str());
    let mut buffer = vec![0u16; 4096];
    // SAFETY: the source is null-terminated and the buffer length is in characters.
    let length = unsafe {
        ExpandEnvironmentStringsW(source.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    };
    length > 0 && from_wide(&buffer) == url.as_str()
}

pub fn link_name(app: &WebApp) -> String {
    let name: String =
        app.name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c }).collect();
    format!("{} (browser).lnk", name.trim_matches(['.', ' ']))
}

fn exists_error(path: &Path) -> io::Error {
    let message = format!("{} already exists and was not created by Positron", path.display());
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

/// Creates the shortcut in `folder`. Never replaces a file that Positron did not
/// create or that someone changed since.
fn create_in(
    folder: &Path,
    app: &WebApp,
    browser: &Browser,
    records: &[ShortcutRecord],
) -> io::Result<ShortcutRecord> {
    if !survives_expansion(&app.url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows would change this address inside a shortcut",
        ));
    }
    let path = folder.join(link_name(app));
    if path.exists() {
        let ours = path.to_str().and_then(|p| records.iter().find(|r| r.path == p));
        if !ours.is_some_and(unchanged) {
            return Err(exists_error(&path));
        }
    }
    let description = format!("Opens {} in {}", app.url.host(), browser.id.name());
    write(&path, &browser.path, app.url.as_str(), &description)?;
    Ok(ShortcutRecord {
        path: path.to_string_lossy().into_owned(),
        target: browser.path.clone(),
        url: app.url.as_str().to_string(),
    })
}

fn unchanged(record: &ShortcutRecord) -> bool {
    read(Path::new(&record.path)).is_ok_and(|(target, arguments)| {
        target.eq_ignore_ascii_case(&record.target) && arguments == record.url
    })
}

/// Creates the Start menu shortcut and records it for later removal.
pub fn create(app: &WebApp, browser: &Browser) -> io::Result<PathBuf> {
    let records = settings::load()?.shortcuts;
    let record = create_in(&programs_folder()?, app, browser, &records)?;
    let path = PathBuf::from(&record.path);
    settings::update(|s| {
        s.shortcuts.retain(|r| r.path != record.path);
        s.shortcuts.push(record);
    })?;
    Ok(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removed {
    Deleted,
    AlreadyGone,
    /// Someone edited it, so it was left alone.
    KeptBecauseChanged,
}

/// Deletes a recorded shortcut if it still is what Positron created.
pub fn remove(record: &ShortcutRecord) -> io::Result<Removed> {
    let path = Path::new(&record.path);
    if !path.exists() {
        return Ok(Removed::AlreadyGone);
    }
    if !unchanged(record) {
        return Ok(Removed::KeptBecauseChanged);
    }
    std::fs::remove_file(path).map(|()| Removed::Deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::BrowserId;
    use crate::settings::custom_app;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let path = std::env::temp_dir().join(format!("positron-{name}-{id}"));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn edge() -> Browser {
        // Any existing program works; the test never starts it.
        let root = std::env::var("SystemRoot").unwrap();
        Browser { id: BrowserId::Edge, path: format!(r"{root}\explorer.exe") }
    }

    #[test]
    fn shortcut_starts_the_browser_with_only_the_address() {
        let folder = Folder::new("link");
        let app = custom_app("My: Wiki?", "https://wiki.example.com/a?b=1&c=%20", "").unwrap();
        let record = create_in(&folder.0, &app, &edge(), &[]).unwrap();
        assert!(record.path.ends_with("My- Wiki- (browser).lnk"));
        let (target, arguments) = read(Path::new(&record.path)).unwrap();
        assert!(target.eq_ignore_ascii_case(&edge().path));
        assert_eq!(arguments, "https://wiki.example.com/a?b=1&c=%20");
        assert_eq!(remove(&record).unwrap(), Removed::Deleted);
        assert_eq!(remove(&record).unwrap(), Removed::AlreadyGone);
    }

    #[test]
    fn foreign_and_edited_shortcuts_are_left_alone() {
        let folder = Folder::new("foreign");
        let app = custom_app("Wiki", "https://wiki.example.com/", "").unwrap();
        let path = folder.0.join("Wiki (browser).lnk");
        std::fs::write(&path, b"someone else's file").unwrap();
        assert!(create_in(&folder.0, &app, &edge(), &[]).is_err());
        std::fs::remove_file(&path).unwrap();

        let record = create_in(&folder.0, &app, &edge(), &[]).unwrap();
        // Our own unchanged shortcut can be refreshed.
        create_in(&folder.0, &app, &edge(), std::slice::from_ref(&record)).unwrap();
        write(&path, &edge().path, "https://edited.example.com/", "").unwrap();
        assert_eq!(remove(&record).unwrap(), Removed::KeptBecauseChanged);
        let again = create_in(&folder.0, &app, &edge(), std::slice::from_ref(&record));
        assert!(again.is_err());
        assert!(path.exists());
    }

    #[test]
    fn addresses_that_contain_a_variable_name_are_refused() {
        std::env::set_var("ADpositronTEST", "x");
        let url = WebUrl::parse("https://a.example.com/%ADpositronTEST%20").unwrap();
        assert!(!survives_expansion(&url));
        assert!(survives_expansion(&WebUrl::parse("https://a.example.com/%20b%20").unwrap()));
    }
}
