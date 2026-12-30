//! Facts about an executable that help decide what kind of app it is.

use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW, FILE_VER_GET_NEUTRAL,
};

use crate::pe;
use crate::win::{from_wide, sanitize, wide};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    /// File name in lower case.
    pub file: String,
    pub product: String,
    pub description: String,
    pub company: String,
    pub original: String,
    pub internal: String,
    /// `None` when the file could not be read.
    pub exports: Option<pe::Exports>,
    /// `resources/app.asar` or an `app-<arch>.asar` next to it
    pub app_archive: bool,
    /// `resources/app/package.json`
    pub app_folder: bool,
    /// Chromium's ICU data together with its scale-specific resources
    pub chromium: bool,
    /// The Chromium Embedded Framework
    pub cef: bool,
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

pub fn folder(path: &str) -> &str {
    path.rfind(['\\', '/']).map_or("", |at| &path[..at])
}

/// Looks at the files next to the executable, then at the executable itself.
/// Runs only during a scan the user asked for or that a threshold triggered.
pub fn gather(path: &str) -> Evidence {
    let dir = Path::new(folder(path));
    let has = |name: &str| dir.join(name).is_file();
    let version = version_details(path).unwrap_or_default();
    let [product, description, company, original, internal] = version;
    Evidence {
        file: file_name(path).to_lowercase(),
        product,
        description,
        company,
        original: original.to_lowercase(),
        internal: internal.to_lowercase(),
        exports: pe::exports(path).ok(),
        app_archive: has("resources\\app.asar")
            || has("resources\\app-x64.asar")
            || has("resources\\app-arm64.asar"),
        app_folder: has("resources\\app\\package.json"),
        chromium: has("icudtl.dat") && has("chrome_100_percent.pak"),
        cef: has("libcef.dll"),
    }
}

/// Product, description, company, original file name and internal name.
fn version_details(path: &str) -> Option<[String; 5]> {
    let path = wide(path);
    // SAFETY: `path` is null-terminated; the buffer has the size Windows asked
    // for; pointers returned by VerQueryValueW point into that live buffer.
    unsafe {
        let mut unused = 0;
        let size = GetFileVersionInfoSizeExW(FILE_VER_GET_NEUTRAL, path.as_ptr(), &mut unused);
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        let block = data.as_mut_ptr().cast();
        if GetFileVersionInfoExW(FILE_VER_GET_NEUTRAL, path.as_ptr(), 0, size, block) == 0 {
            return None;
        }
        let query = |name: &str| {
            let name = wide(name);
            let (mut value, mut length) = (std::ptr::null_mut(), 0u32);
            let ok = VerQueryValueW(block, name.as_ptr(), &mut value, &mut length);
            // The lengths come from the file, which may be damaged or hostile.
            let start = (value as usize).checked_sub(block as usize)?;
            let room = (size as usize).checked_sub(start)?;
            (ok != 0 && length > 0).then_some((value, length as usize, room))
        };
        let mut languages = Vec::new();
        if let Some((value, bytes, room)) = query("\\VarFileInfo\\Translation") {
            let pairs = std::slice::from_raw_parts(value.cast::<[u16; 2]>(), bytes.min(room) / 4);
            languages.extend(pairs.iter().take(4).copied());
        }
        // Some files name the wrong language; these two cover nearly all of them.
        languages.extend([[0x0409, 0x04b0], [0x0409, 0x04e4]]);

        let names =
            ["ProductName", "FileDescription", "CompanyName", "OriginalFilename", "InternalName"];
        Some(names.map(|name| {
            languages
                .iter()
                .find_map(|[language, page]| {
                    let (value, length, room) =
                        query(&format!("\\StringFileInfo\\{language:04x}{page:04x}\\{name}"))?;
                    let text =
                        std::slice::from_raw_parts(value.cast::<u16>(), length.min(room / 2));
                    Some(sanitize(&from_wide(text))).filter(|t| !t.is_empty())
                })
                .unwrap_or_default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_paths() {
        assert_eq!(file_name(r"C:\Apps\Slack\slack.exe"), "slack.exe");
        assert_eq!(folder(r"C:\Apps\Slack\slack.exe"), r"C:\Apps\Slack");
        assert_eq!((file_name("System"), folder("System")), ("System", ""));
    }

    #[test]
    fn reads_version_details_of_a_windows_file() {
        let root = std::env::var("SystemRoot").unwrap();
        let facts = gather(&format!(r"{root}\explorer.exe"));
        assert_eq!(facts.file, "explorer.exe");
        assert!(facts.company.contains("Microsoft"));
        assert!(!facts.app_archive && !facts.chromium && !facts.cef);
    }

    #[test]
    fn a_missing_file_yields_empty_evidence() {
        let facts = gather(r"C:\does\not\exist.exe");
        assert_eq!(facts, Evidence { file: "exist.exe".into(), ..Default::default() });
    }
}
