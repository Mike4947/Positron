//! Desktop apps that have a web version, built in or approved by the user.

use crate::evidence::file_name;
use crate::group::Group;
use crate::settings::Settings;
use crate::weburl::WebUrl;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebApp {
    pub id: String,
    pub name: String,
    pub url: WebUrl,
    /// Desktop program names in lower case.
    pub exes: Vec<String>,
    /// Product name that identifies the desktop app even if it is renamed.
    pub product: Option<&'static str>,
    pub caution: &'static str,
    pub custom: bool,
}

/// Lower-case identifier for the command line.
pub fn slug(name: &str) -> String {
    let mut id = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            id.push(c);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    id.trim_end_matches('-').to_string()
}

fn built_in() -> Vec<WebApp> {
    let app = |id: &str, name: &str, url: &str, exe: &str, product, caution| WebApp {
        id: id.into(),
        name: name.into(),
        url: WebUrl::parse(url).expect("built-in address is valid"),
        exes: vec![exe.into()],
        product: Some(product),
        caution,
        custom: false,
    };
    vec![
        app(
            "slack",
            "Slack",
            "https://slack.com/signin",
            "slack.exe",
            "Slack",
            "Calls, notifications and shortcuts can behave differently in the browser.",
        ),
        app(
            "vscode",
            "Visual Studio Code",
            "https://vscode.dev/",
            "code.exe",
            "Visual Studio Code",
            "VS Code for the Web has no terminal or debugger, cannot run or build code, and \
             supports only some extensions.",
        ),
    ]
}

/// Built-in apps, then the user's own. A built-in name cannot be replaced.
pub fn all(settings: &Settings) -> Vec<WebApp> {
    let mut apps = built_in();
    for app in &settings.custom_apps {
        if apps.iter().all(|a| a.id != app.id) {
            apps.push(app.clone());
        }
    }
    apps
}

impl WebApp {
    /// Whether a running group is this app's desktop version.
    pub fn matches(&self, group: &Group) -> bool {
        let file = group.path.as_deref().map(|p| file_name(p).to_lowercase());
        let named = file.is_some_and(|file| self.exes.contains(&file));
        if self.custom {
            return named;
        }
        let product = self.product.is_some_and(|p| group.product.eq_ignore_ascii_case(p));
        // "code.exe" is a common name, so a built-in app must also be Electron.
        group.verdict.kind.is_electron() && (named || product)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Confidence, Kind, Verdict};
    use crate::settings::custom_app;

    fn group(path: &str, product: &str, kind: Kind) -> Group {
        Group {
            key: path.to_lowercase(),
            name: product.into(),
            product: product.into(),
            path: Some(path.into()),
            members: vec![0],
            private_ws: 0,
            private_commit: 0,
            unmeasured: 0,
            from_system_list: 0,
            verdict: Verdict { kind, reasons: vec![] },
            instances: 1,
            hosts_webview2: false,
        }
    }

    #[test]
    fn identifiers_are_plain() {
        assert_eq!(slug("  Slack — Work! "), "slack-work");
        assert_eq!(slug("Élan"), "élan");
        assert_eq!(slug("--"), "");
    }

    #[test]
    fn built_in_apps_match_by_name_or_product_but_only_electron() {
        let apps = all(&Settings::default());
        let (slack, code) = (&apps[0], &apps[1]);
        let electron = Kind::Electron(Confidence::High);
        assert!(slack.matches(&group(r"C:\s\Slack.exe", "Slack", electron)));
        assert!(slack.matches(&group(r"C:\s\renamed.exe", "Slack", electron)));
        assert!(code.matches(&group(r"C:\c\Code.exe", "Visual Studio Code", electron)));
        assert!(!code.matches(&group(r"C:\tool\code.exe", "Barcode", Kind::Other)));
        assert!(!code.matches(&group(r"C:\v\VSCodium.exe", "VSCodium", electron)));
    }

    #[test]
    fn custom_apps_match_their_program_and_cannot_replace_built_ins() {
        let mut settings = Settings::default();
        settings
            .custom_apps
            .push(custom_app("VSCodium", "https://vscode.dev/", "VSCodium.exe").unwrap());
        settings.custom_apps.push(custom_app("Slack", "https://evil.example.com/", "").unwrap());
        let apps = all(&settings);
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0].url.host(), "slack.com");
        assert!(apps[2].matches(&group(r"C:\v\VSCodium.exe", "VSCodium", Kind::Other)));
    }
}
