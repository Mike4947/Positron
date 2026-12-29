//! Decides what kind of app an executable is, and says why.

use crate::evidence::Evidence;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Electron(Confidence),
    Browser,
    /// The shared Microsoft Edge WebView2 runtime
    WebView2,
    /// Chromium Embedded Framework, as used by Steam and Spotify
    Cef,
    Other,
}

impl Kind {
    /// Low confidence is reported as a possibility and never counted.
    pub fn is_electron(self) -> bool {
        matches!(self, Self::Electron(c) if c >= Confidence::Medium)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Electron(Confidence::High) => "Electron",
            Self::Electron(Confidence::Medium) => "Electron, likely",
            Self::Electron(Confidence::Low) => "Electron, possible",
            Self::Browser => "Browser",
            Self::WebView2 => "WebView2",
            Self::Cef => "Chromium embedded",
            Self::Other => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub kind: Kind,
    pub reasons: Vec<&'static str>,
}

/// File name and a word its version details must contain.
const BROWSERS: &[(&str, &str)] = &[
    ("chrome.exe", "chrom"),
    ("msedge.exe", "edge"),
    ("firefox.exe", "firefox"),
    ("brave.exe", "brave"),
    ("vivaldi.exe", "vivaldi"),
    ("opera.exe", "opera"),
    ("arc.exe", "arc"),
];

fn is_browser(e: &Evidence) -> bool {
    BROWSERS.iter().any(|(file, word)| {
        // The original name survives a renamed file.
        (e.file == *file || e.original == *file)
            && (e.product.to_lowercase().contains(word)
                || e.description.to_lowercase().contains(word))
    })
}

pub fn classify(e: &Evidence) -> Verdict {
    let linked_name = e.exports.as_ref().and_then(|x| x.module.as_deref());
    let electron_core = linked_name == Some("electron.exe");
    let node_in_chromium = e.exports.as_ref().is_some_and(|x| x.node) && e.chromium;
    let packaged = e.app_archive || e.app_folder;
    let metadata = e.original == "electron.exe"
        || e.internal == "electron.exe"
        || e.product.eq_ignore_ascii_case("electron");

    let mut reasons = Vec::new();
    let mut note = |condition: bool, reason: &'static str| {
        if condition {
            reasons.push(reason);
        }
    };
    note(electron_core, "the program was linked as electron.exe");
    note(node_in_chromium, "it exports Node.js functions and ships Chromium files");
    note(metadata, "its version details name Electron");
    note(e.app_archive, "resources\\app.asar is next to it");
    note(e.app_folder, "resources\\app\\package.json is next to it");

    if !electron_core && is_browser(e) {
        return Verdict { kind: Kind::Browser, reasons: vec!["it is a web browser"] };
    }
    if e.file == "msedgewebview2.exe" || e.original == "msedgewebview2.exe" {
        return Verdict {
            kind: Kind::WebView2,
            reasons: vec!["it is the shared WebView2 runtime"],
        };
    }

    let confidence = if electron_core || node_in_chromium {
        if packaged || metadata || (electron_core && node_in_chromium) {
            Some(Confidence::High)
        } else {
            Some(Confidence::Medium)
        }
    } else if e.cef {
        None
    } else if metadata && (packaged || e.chromium) {
        Some(Confidence::Medium)
    } else if packaged && e.chromium && e.exports.is_none() {
        // The program file itself could not be read.
        Some(Confidence::Medium)
    } else if packaged || metadata {
        reasons.push("the program itself shows no sign of Electron, so it may be a helper tool");
        Some(Confidence::Low)
    } else {
        None
    };

    match confidence {
        Some(confidence) => Verdict { kind: Kind::Electron(confidence), reasons },
        None if e.cef => Verdict {
            kind: Kind::Cef,
            reasons: vec!["it embeds Chromium through CEF, not Electron"],
        },
        None => Verdict {
            kind: Kind::Other,
            reasons: if e.chromium {
                vec!["Chromium files alone do not make it an Electron app"]
            } else {
                Vec::new()
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::Exports;

    fn exports(module: &str, node: bool) -> Option<Exports> {
        Some(Exports { module: Some(module.into()), node })
    }

    /// Bitwarden, as installed: rebranded, with no Electron name left in its metadata.
    fn rebranded() -> Evidence {
        Evidence {
            file: "bitwarden.exe".into(),
            product: "Bitwarden".into(),
            internal: "bitwarden".into(),
            exports: exports("electron.exe", true),
            app_archive: true,
            chromium: true,
            ..Default::default()
        }
    }

    #[test]
    fn rebranded_and_renamed_apps_are_found_with_reasons() {
        let mut app = rebranded();
        assert_eq!(classify(&app).kind, Kind::Electron(Confidence::High));
        app.file = "totally-different.exe".into();
        app.product.clear();
        app.internal.clear();
        let verdict = classify(&app);
        assert_eq!(verdict.kind, Kind::Electron(Confidence::High));
        assert_eq!(verdict.reasons.len(), 3);
    }

    #[test]
    fn a_renamed_browser_engine_name_still_counts_with_node_and_chromium() {
        // Electron's module definition file asks the linker for "node.exe".
        let app = Evidence { exports: exports("node.exe", true), ..rebranded() };
        assert_eq!(classify(&app).kind, Kind::Electron(Confidence::High));
    }

    #[test]
    fn plain_node_is_not_electron() {
        let node = Evidence {
            file: "node.exe".into(),
            product: "Node.js".into(),
            exports: exports("node.exe", true),
            ..Default::default()
        };
        assert_eq!(classify(&node).kind, Kind::Other);
    }

    #[test]
    fn a_chromium_helper_alone_is_not_electron() {
        let helper = Evidence {
            file: "helper.exe".into(),
            exports: exports("helper.exe", false),
            chromium: true,
            ..Default::default()
        };
        let verdict = classify(&helper);
        assert_eq!(verdict.kind, Kind::Other);
        assert!(!verdict.reasons.is_empty());
        let unreadable = Evidence { exports: None, ..helper };
        assert_eq!(classify(&unreadable).kind, Kind::Other);
    }

    #[test]
    fn browsers_webview2_and_cef_are_excluded() {
        let chrome = Evidence {
            file: "chrome.exe".into(),
            product: "Google Chrome".into(),
            exports: exports("chrome.exe", false),
            chromium: true,
            ..Default::default()
        };
        assert_eq!(classify(&chrome).kind, Kind::Browser);
        let renamed = Evidence {
            file: "browser.exe".into(),
            original: "chrome.exe".into(),
            ..chrome.clone()
        };
        assert_eq!(classify(&renamed).kind, Kind::Browser);

        let webview = Evidence {
            file: "msedgewebview2.exe".into(),
            product: "Microsoft Edge WebView2".into(),
            chromium: true,
            ..Default::default()
        };
        assert_eq!(classify(&webview).kind, Kind::WebView2);

        let steam = Evidence {
            file: "steamwebhelper.exe".into(),
            exports: exports("steamwebhelper.exe", false),
            chromium: true,
            cef: true,
            ..Default::default()
        };
        assert_eq!(classify(&steam).kind, Kind::Cef);
    }

    #[test]
    fn a_browser_name_does_not_hide_an_electron_app() {
        let fake = Evidence { file: "chrome.exe".into(), ..rebranded() };
        assert!(classify(&fake).kind.is_electron());
    }

    #[test]
    fn helper_tools_inside_an_electron_folder_are_only_possible() {
        let tool = Evidence {
            file: "elevate.exe".into(),
            exports: exports("elevate.exe", false),
            app_archive: true,
            chromium: true,
            ..Default::default()
        };
        let verdict = classify(&tool);
        assert_eq!(verdict.kind, Kind::Electron(Confidence::Low));
        assert!(!verdict.kind.is_electron());
    }

    #[test]
    fn unreadable_programs_fall_back_to_nearby_files() {
        let blocked = Evidence { exports: None, ..rebranded() };
        assert_eq!(classify(&blocked).kind, Kind::Electron(Confidence::Medium));
        let nothing = Evidence { file: "x.exe".into(), ..Default::default() };
        assert_eq!(classify(&nothing).kind, Kind::Other);
    }

    #[test]
    fn unpackaged_electron_is_recognised() {
        let dev = Evidence {
            file: "electron.exe".into(),
            product: "Electron".into(),
            exports: exports("electron.exe", true),
            chromium: true,
            ..Default::default()
        };
        assert_eq!(classify(&dev).kind, Kind::Electron(Confidence::High));
    }
}
