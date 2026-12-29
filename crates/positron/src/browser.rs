//! Finds the installed browser and opens approved addresses in it.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
use windows_sys::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};

use crate::evidence::{file_name, folder};
use crate::process::Process;
use crate::settings::Settings;
use crate::weburl::WebUrl;
use crate::win::{from_wide, reg_string, wide, Root};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserId {
    Chrome,
    Edge,
}

impl BrowserId {
    pub const ALL: [Self; 2] = [Self::Chrome, Self::Edge];

    pub fn id(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id().eq_ignore_ascii_case(id))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Edge => "Microsoft Edge",
        }
    }

    pub fn exe(self) -> &'static str {
        match self {
            Self::Chrome => "chrome.exe",
            Self::Edge => "msedge.exe",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    pub id: BrowserId,
    pub path: String,
}

/// Accepts a registered path only if it is an absolute path to the expected program.
fn usable(id: BrowserId, registered: &str) -> Option<Browser> {
    let path = registered.trim().trim_matches('"');
    let valid = Path::new(path).is_absolute()
        && file_name(path).eq_ignore_ascii_case(id.exe())
        && Path::new(path).is_file();
    valid.then(|| Browser { id, path: path.to_string() })
}

pub fn installed() -> Vec<Browser> {
    BrowserId::ALL
        .into_iter()
        .filter_map(|id| {
            let key = format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{}", id.exe());
            [Root::User, Root::Machine]
                .into_iter()
                .filter_map(|root| reg_string(root, &key, ""))
                .find_map(|path| usable(id, &path))
        })
        .collect()
}

/// The program Windows opens https links with.
fn default_program() -> Option<String> {
    let (scheme, verb) = (wide("https"), wide("open"));
    let mut buffer = vec![0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: strings are null-terminated and `length` is the buffer size in characters.
    let status = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            scheme.as_ptr(),
            verb.as_ptr(),
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    (status >= 0).then(|| from_wide(&buffer))
}

/// The user's choice; otherwise the default browser; otherwise the first one found.
pub fn choose(settings: &Settings) -> Option<Browser> {
    pick(&installed(), settings.browser, default_program().as_deref())
}

fn pick(
    installed: &[Browser],
    chosen: Option<BrowserId>,
    default: Option<&str>,
) -> Option<Browser> {
    let default = default.map(file_name);
    installed
        .iter()
        .find(|b| Some(b.id) == chosen)
        .or_else(|| {
            installed.iter().find(|b| default.is_some_and(|d| d.eq_ignore_ascii_case(b.id.exe())))
        })
        .or_else(|| installed.first())
        .cloned()
}

pub fn is_running(processes: &[Process], id: BrowserId) -> bool {
    processes.iter().any(|p| p.name.eq_ignore_ascii_case(id.exe()))
}

/// Opening a second browser costs memory that reusing the first would not.
pub fn second_browser_warning(processes: &[Process], chosen: BrowserId) -> Option<String> {
    let other = BrowserId::ALL.into_iter().find(|&b| b != chosen && is_running(processes, b))?;
    (!is_running(processes, chosen)).then(|| {
        format!(
            "{} is not running but {} is. Starting a second browser uses extra RAM.",
            chosen.name(),
            other.name()
        )
    })
}

/// Starts the browser with one argument and no shell. The browser hands the
/// address to its running copy and uses the profile the user already has.
pub fn open(browser: &Browser, url: &WebUrl) -> io::Result<()> {
    Command::new(&browser.path)
        .arg(url.as_str())
        .current_dir(folder(&browser.path))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(id: BrowserId) -> Browser {
        Browser { id, path: format!(r"C:\x\{}", id.exe()) }
    }

    #[test]
    fn choice_beats_default_beats_first() {
        let both = [browser(BrowserId::Chrome), browser(BrowserId::Edge)];
        let picked = |chosen, default| pick(&both, chosen, default).unwrap().id;
        assert_eq!(picked(Some(BrowserId::Edge), Some(r"C:\x\chrome.exe")), BrowserId::Edge);
        assert_eq!(picked(None, Some(r"C:\x\MSEDGE.exe")), BrowserId::Edge);
        assert_eq!(picked(None, Some(r"C:\x\firefox.exe")), BrowserId::Chrome);
        assert_eq!(pick(&both[..1], Some(BrowserId::Edge), None).unwrap().id, BrowserId::Chrome);
        assert_eq!(pick(&[], None, None), None);
    }

    #[test]
    fn registered_paths_must_name_the_real_program() {
        assert_eq!(usable(BrowserId::Chrome, "chrome.exe"), None);
        assert_eq!(usable(BrowserId::Chrome, r"C:\Windows\explorer.exe"), None);
        assert_eq!(usable(BrowserId::Chrome, r"C:\missing\chrome.exe"), None);
    }
}
