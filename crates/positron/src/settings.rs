//! Settings in a small text file that a person can read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::apps::{slug, WebApp};
use crate::browser::BrowserId;
use crate::weburl::WebUrl;

pub const DEFAULT_TARGET: u8 = 75;
pub const MIN_TARGET: u8 = 40;
pub const MAX_TARGET: u8 = 95;
const MAX_FILE: u64 = 64 * 1024;
pub const MAX_CUSTOM_APPS: usize = 32;
const MAX_SHORTCUTS: usize = 128;
pub const MAX_NEVER_COMPRESS: usize = 64;

/// A shortcut Positron created, with what it pointed to at the time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRecord {
    pub path: String,
    pub target: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub target: u8,
    pub browser: Option<BrowserId>,
    /// Compress apps that are out of sight. `None` until the user has been told
    /// about it or has chosen; it is on until they turn it off.
    pub compress: Option<bool>,
    /// Programs that are never compressed, as lower-case file names.
    pub never_compress: Vec<String>,
    pub custom_apps: Vec<WebApp>,
    pub shortcuts: Vec<ShortcutRecord>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            target: DEFAULT_TARGET,
            browser: None,
            compress: None,
            never_compress: Vec::new(),
            custom_apps: Vec::new(),
            shortcuts: Vec::new(),
        }
    }
}

impl Settings {
    pub fn compresses(&self) -> bool {
        self.compress != Some(false)
    }

    /// Adds a program to the ones that are never compressed, or removes it. The
    /// list has a limit and takes plain program names only.
    pub fn set_never_compress(&mut self, program: &str, never: bool) {
        let program = program.to_lowercase();
        self.never_compress.retain(|p| *p != program);
        let fits = self.never_compress.len() < MAX_NEVER_COMPRESS && is_program_name(&program);
        if never && fits {
            self.never_compress.push(program);
        }
    }

    /// Reads settings, skipping lines that are not valid. A damaged line must
    /// never stop the rest from working.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let fields: Vec<&str> = value.split('\t').collect();
            match (key.trim(), fields.as_slice()) {
                ("target", [value]) => {
                    if let Some(target) = value.trim().parse().ok().filter(valid_target) {
                        settings.target = target;
                    }
                }
                ("browser", [value]) => settings.browser = BrowserId::from_id(value.trim()),
                ("compress", [value]) => match value.trim() {
                    "on" => settings.compress = Some(true),
                    "off" => settings.compress = Some(false),
                    _ => {}
                },
                ("never-compress", [program]) => settings.set_never_compress(program.trim(), true),
                ("app", [name, url, exe]) if settings.custom_apps.len() < MAX_CUSTOM_APPS => {
                    if let Ok(app) = custom_app(name, url, exe) {
                        if settings.custom_apps.iter().all(|a| a.id != app.id) {
                            settings.custom_apps.push(app);
                        }
                    }
                }
                ("shortcut", [path, target, url]) if settings.shortcuts.len() < MAX_SHORTCUTS => {
                    settings.shortcuts.push(ShortcutRecord {
                        path: path.to_string(),
                        target: target.to_string(),
                        url: url.to_string(),
                    });
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("# Positron settings\ntarget={}\n", self.target);
        if let Some(browser) = self.browser {
            text += &format!("browser={}\n", browser.id());
        }
        if let Some(on) = self.compress {
            text += &format!("compress={}\n", if on { "on" } else { "off" });
        }
        for program in &self.never_compress {
            text += &format!("never-compress={program}\n");
        }
        for app in &self.custom_apps {
            let exe = app.exes.first().map_or("", String::as_str);
            text += &format!("app={}\t{}\t{exe}\n", app.name, app.url.as_str());
        }
        for s in &self.shortcuts {
            text += &format!("shortcut={}\t{}\t{}\n", s.path, s.target, s.url);
        }
        text
    }
}

fn valid_target(target: &u8) -> bool {
    (MIN_TARGET..=MAX_TARGET).contains(target)
}

/// A plain file name such as slack.exe, without a folder.
pub fn is_program_name(name: &str) -> bool {
    name.len() > 4
        && name.len() <= 100
        && name.to_ascii_lowercase().ends_with(".exe")
        && crate::win::sanitize(name) == name
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
}

/// Checks a user-supplied mapping. `exe` may be empty when there is no desktop app.
pub fn custom_app(name: &str, url: &str, exe: &str) -> Result<WebApp, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || crate::win::sanitize(name) != name {
        return Err("the name must have 1 to 40 ordinary characters".into());
    }
    let id = slug(name);
    if id.is_empty() {
        return Err("the name needs at least one letter or digit".into());
    }
    let url = WebUrl::parse(url).map_err(|e| e.to_string())?;
    let exe = exe.trim();
    if !exe.is_empty() && !is_program_name(exe) {
        return Err("the program must be a plain file name, such as slack.exe".into());
    }
    Ok(WebApp {
        id,
        name: name.to_string(),
        url,
        exes: if exe.is_empty() { Vec::new() } else { vec![exe.to_lowercase()] },
        product: None,
        caution: "Some desktop features may be missing in the browser.",
        custom: true,
    })
}

/// Folder for settings. `POSITRON_CONFIG_DIR` overrides it for tests.
pub fn dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("POSITRON_CONFIG_DIR") {
        return Ok(dir.into());
    }
    std::env::var_os("LOCALAPPDATA")
        .map(|base| Path::new(&base).join("Positron RAM"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))
}

pub fn file() -> io::Result<PathBuf> {
    Ok(dir()?.join("settings.txt"))
}

pub fn load() -> io::Result<Settings> {
    load_from(&file()?)
}

fn load_from(path: &Path) -> io::Result<Settings> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(e),
        Ok(info) if info.len() > MAX_FILE => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is larger than 64 KiB", path.display()),
            ))
        }
        Ok(_) => {}
    }
    Ok(Settings::parse(&String::from_utf8_lossy(&fs::read(path)?)))
}

/// Loads the current file, applies a change and replaces the file in one step.
/// A running tray app is told, so it does not need to watch the file.
pub fn update(change: impl FnOnce(&mut Settings)) -> io::Result<Settings> {
    let settings = update_at(&file()?, change)?;
    crate::tray::announce_settings();
    Ok(settings)
}

fn update_at(path: &Path, change: impl FnOnce(&mut Settings)) -> io::Result<Settings> {
    let mut settings = load_from(path)?;
    change(&mut settings);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, settings.to_text())?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let settings = Settings {
            target: 80,
            browser: Some(BrowserId::Edge),
            compress: Some(false),
            never_compress: vec!["signal.exe".into(), "ma app.exe".into()],
            custom_apps: vec![
                custom_app("VSCodium", "https://vscode.dev/", "VSCodium.exe").unwrap(),
                custom_app("Wiki", "https://wiki.example.com/", "").unwrap(),
            ],
            shortcuts: vec![ShortcutRecord {
                path: r"C:\Menu\Slack (browser).lnk".into(),
                target: r"C:\Chrome\chrome.exe".into(),
                url: "https://slack.com/signin".into(),
            }],
        };
        assert_eq!(Settings::parse(&settings.to_text()), settings);
    }

    #[test]
    fn damaged_lines_are_skipped() {
        let text = "target=500\ntarget=x\nnonsense\n=\nbrowser=netscape\n\
                    app=Bad\thttp://example.com\t\napp=Evil\thttps://e.com/\tC:\\x.exe\n\
                    app=Good\thttps://good.example.com/\t\n";
        let settings = Settings::parse(text);
        assert_eq!((settings.target, settings.browser), (DEFAULT_TARGET, None));
        assert_eq!(settings.custom_apps.len(), 1);
        assert_eq!(settings.custom_apps[0].name, "Good");
    }

    #[test]
    fn compressing_is_on_until_the_user_turns_it_off() {
        assert_eq!(Settings::default().compress, None);
        assert!(Settings::default().compresses());
        assert!(Settings::parse("compress=on\n").compresses());
        assert!(!Settings::parse("compress=off\n").compresses());
        // As a person might type it.
        let typed = Settings::parse("compress = off\nnever-compress = Slack.exe \n");
        assert!(!typed.compresses());
        assert_eq!(typed.never_compress, ["slack.exe"]);
        assert!(Settings::parse("compress=maybe\n").compresses());
        let mut settings = Settings::default();
        settings.set_never_compress("Slack.EXE", true);
        settings.set_never_compress("slack.exe", true);
        assert_eq!(settings.never_compress, ["slack.exe"]);
        settings.set_never_compress("a.exe\ncompress=on", true);
        assert_eq!(settings.never_compress, ["slack.exe"], "a name cannot add a line");
        settings.set_never_compress("SLACK.exe", false);
        assert!(settings.never_compress.is_empty());
        let damaged = "never-compress=C:\\x\\slack.exe\nnever-compress=x\nnever-compress=\n";
        assert!(Settings::parse(damaged).never_compress.is_empty());
    }

    #[test]
    fn storage_is_bounded() {
        let many: String =
            (0..500).map(|i| format!("app=App {i}\thttps://a{i}.example.com/\t\n")).collect();
        assert_eq!(Settings::parse(&many).custom_apps.len(), MAX_CUSTOM_APPS);
        let many: String = (0..500).map(|i| format!("never-compress=a{i}.exe\n")).collect();
        assert_eq!(Settings::parse(&many).never_compress.len(), MAX_NEVER_COMPRESS);
        let same = "app=One\thttps://a.example.com/\t\n".repeat(3);
        assert_eq!(Settings::parse(&same).custom_apps.len(), 1);
    }

    #[test]
    fn mappings_are_checked() {
        assert!(custom_app("", "https://a.example.com", "").is_err());
        assert!(custom_app("a\tb", "https://a.example.com", "").is_err());
        assert!(custom_app("!!!", "https://a.example.com", "").is_err());
        assert!(custom_app("A", "file:///c:/x", "").is_err());
        assert!(custom_app("A", "https://a.example.com", r"..\x.exe").is_err());
        assert!(custom_app("A", "https://a.example.com", "x.bat").is_err());
    }

    #[test]
    fn updates_are_saved_and_oversized_files_are_refused() {
        let dir = std::env::temp_dir().join(format!("positron-settings-{}", std::process::id()));
        let path = dir.join("settings.txt");
        update_at(&path, |s| s.target = 60).unwrap();
        update_at(&path, |s| s.browser = Some(BrowserId::Chrome)).unwrap();
        let saved = load_from(&path).unwrap();
        assert_eq!((saved.target, saved.browser), (60, Some(BrowserId::Chrome)));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");

        fs::write(&path, vec![b'#'; MAX_FILE as usize + 1]).unwrap();
        assert!(update_at(&path, |s| s.target = 61).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), MAX_FILE + 1, "the file is untouched");
        fs::remove_dir_all(&dir).unwrap();
    }
}
