//! A strict check for the web addresses Positron will hand to a browser.
//!
//! The accepted text contains no spaces, quotes or control characters, so it is
//! always exactly one command-line argument and can never be read as a switch.

use std::fmt;

/// Shortcut arguments have a practical limit of about 1,024 characters.
const MAX_LENGTH: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebUrl {
    text: String,
    host_end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlError {
    NotHttps,
    TooLong,
    BadCharacter,
    BadPercent,
    Credentials,
    BadHost,
    BadPort,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotHttps => "the address must start with https://",
            Self::TooLong => "the address is longer than 1,000 characters",
            Self::BadCharacter => {
                "the address contains a space, a quote or another character that must be encoded"
            }
            Self::BadPercent => "every % must be followed by two hexadecimal digits",
            Self::Credentials => "the address must not contain a user name or password",
            Self::BadHost => "the address needs a normal domain name, such as app.example.com",
            Self::BadPort => "the port must be a number from 1 to 65535",
        })
    }
}

impl std::error::Error for UrlError {}

const SCHEME: &str = "https://";

impl WebUrl {
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let input = input.trim_matches(' ');
        if input.len() > MAX_LENGTH {
            return Err(UrlError::TooLong);
        }
        let scheme = input.get(..SCHEME.len()).unwrap_or("");
        if !scheme.eq_ignore_ascii_case(SCHEME) {
            return Err(UrlError::NotHttps);
        }
        let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b);
        if !input.bytes().all(allowed) {
            return Err(UrlError::BadCharacter);
        }
        let bytes = input.as_bytes();
        for (at, _) in input.match_indices('%') {
            let digits = bytes.get(at + 1..at + 3).unwrap_or(b"");
            if digits.len() != 2 || !digits.iter().all(u8::is_ascii_hexdigit) {
                return Err(UrlError::BadPercent);
            }
        }

        let rest = &input[SCHEME.len()..];
        let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return Err(UrlError::Credentials);
        }
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if !valid_host(host) {
            return Err(UrlError::BadHost);
        }
        if let Some(port) = port {
            let digits = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
            if !digits || !matches!(port.parse::<u16>(), Ok(1..)) {
                return Err(UrlError::BadPort);
            }
        }
        let authority = authority.to_ascii_lowercase();
        let tail = if tail.is_empty() { "/" } else { tail };
        Ok(Self { text: format!("{SCHEME}{authority}{tail}"), host_end: SCHEME.len() + host.len() })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn host(&self) -> &str {
        &self.text[SCHEME.len()..self.host_end]
    }

    /// True for internationalised names, which can imitate a familiar domain.
    pub fn is_punycode(&self) -> bool {
        self.host().split('.').any(|label| label.starts_with("xn--"))
    }
}

fn valid_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            (1..=63).contains(&label.len())
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
        // An all-numeric last label means an IP address, not a site.
        && !labels[labels.len() - 1].bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_addresses() {
        for (input, text, host) in [
            ("https://slack.com/signin", "https://slack.com/signin", "slack.com"),
            ("https://vscode.dev/", "https://vscode.dev/", "vscode.dev"),
            ("HTTPS://VSCode.dev", "https://vscode.dev/", "vscode.dev"),
            (
                "https://a.example.com:8443/x?y=%20z#k",
                "https://a.example.com:8443/x?y=%20z#k",
                "a.example.com",
            ),
            (" https://a.example.com?q=1 ", "https://a.example.com?q=1", "a.example.com"),
        ] {
            let url = WebUrl::parse(input).unwrap();
            assert_eq!((url.as_str(), url.host()), (text, host));
        }
    }

    #[test]
    fn rejects_other_schemes_and_switches() {
        for input in [
            "",
            "http://example.com",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "ms-settings:startupapps",
            "--user-data-dir=C:\\x",
            "--app=https://example.com",
            "example.com",
            "https:/example.com",
            "https:\\\\example.com",
            "é",
        ] {
            assert_eq!(WebUrl::parse(input), Err(UrlError::NotHttps), "{input}");
        }
    }

    #[test]
    fn rejects_text_that_could_become_a_second_argument() {
        for input in [
            "https://example.com/ --no-sandbox",
            "https://example.com/\" --no-sandbox",
            "https://example.com/\r\ncalc",
            "https://example.com/\0",
            "https://example.com/a|b",
            "https://example.com/a^b",
            "https://example.com\\@evil.com",
            "https://exämple.com/",
        ] {
            assert_eq!(WebUrl::parse(input), Err(UrlError::BadCharacter), "{input:?}");
        }
    }

    #[test]
    fn rejects_misleading_or_malformed_hosts() {
        assert_eq!(WebUrl::parse("https://slack.com@evil.com/"), Err(UrlError::Credentials));
        for input in [
            "https://",
            "https:///path",
            "https://localhost/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://a..com/",
            "https://-a.com/",
            "https://a.com./",
        ] {
            assert_eq!(WebUrl::parse(input), Err(UrlError::BadHost), "{input}");
        }
        for port in ["", "0", "65536", "+80", "8a"] {
            let input = format!("https://example.com:{port}/");
            assert_eq!(WebUrl::parse(&input), Err(UrlError::BadPort), "{input}");
        }
    }

    #[test]
    fn rejects_broken_escapes_and_long_text() {
        for tail in ["%", "%2", "%zz", "%PATH%"] {
            let input = format!("https://example.com/{tail}");
            assert_eq!(WebUrl::parse(&input), Err(UrlError::BadPercent), "{input}");
        }
        let long = format!("https://example.com/{}", "a".repeat(1000));
        assert_eq!(WebUrl::parse(&long), Err(UrlError::TooLong));
    }

    #[test]
    fn flags_internationalised_names() {
        assert!(WebUrl::parse("https://xn--slck-5na.com/").unwrap().is_punycode());
        assert!(!WebUrl::parse("https://slack.com/").unwrap().is_punycode());
    }
}
