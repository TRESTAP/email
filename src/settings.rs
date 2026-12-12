//! The installation's settings and secrets (merged by the platform into
//! one JSON object), checked on every call. Every message names keys,
//! never values.

use serde_json::{Map, Value};
use trestap::ext::ExtError;

use crate::address;

/// How a connection to an SMTP server is secured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tls {
    /// Plain connect, then a required `STARTTLS` (usually port 587).
    Starttls,
    /// TLS from the first byte (usually port 465).
    Implicit,
}

/// An SMTP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpServer {
    pub host: String,
    pub port: u16,
    pub tls: Tls,
    pub username: Option<String>,
    pub password: Option<String>,
}

/// Mailgun's API region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailgunRegion {
    Us,
    Eu,
}

impl MailgunRegion {
    pub fn api_host(self) -> &'static str {
        match self {
            MailgunRegion::Us => "api.mailgun.net",
            MailgunRegion::Eu => "api.eu.mailgun.net",
        }
    }
}

/// Where the mail goes, with what that provider needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provider {
    Smtp(SmtpServer),
    Postmark {
        api_key: String,
    },
    Sendgrid {
        api_key: String,
    },
    Mailgun {
        api_key: String,
        domain: String,
        region: MailgunRegion,
    },
    Resend {
        api_key: String,
    },
    Ses {
        region: String,
        access_key_id: String,
        secret_access_key: String,
    },
}

impl Provider {
    pub fn name(&self) -> &'static str {
        match self {
            Provider::Smtp(_) => "smtp",
            Provider::Postmark { .. } => "postmark",
            Provider::Sendgrid { .. } => "sendgrid",
            Provider::Mailgun { .. } => "mailgun",
            Provider::Resend { .. } => "resend",
            Provider::Ses { .. } => "ses",
        }
    }

    /// The secret values, to scrub from any text shown back.
    pub fn secrets(&self) -> Vec<&str> {
        match self {
            Provider::Smtp(s) => s.password.as_deref().into_iter().collect(),
            Provider::Postmark { api_key }
            | Provider::Sendgrid { api_key }
            | Provider::Resend { api_key }
            | Provider::Mailgun { api_key, .. } => vec![api_key],
            Provider::Ses {
                access_key_id,
                secret_access_key,
                ..
            } => vec![access_key_id, secret_access_key],
        }
    }
}

/// The checked configuration of one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The sender address (`From`, and the SMTP envelope sender). Never
    /// taken from an event.
    pub from: String,
    pub provider: Provider,
    pub max_per_minute: Option<u32>,
}

/// Every key, and the providers that use it (empty: all).
const KEYS: &[(&str, &[&str])] = &[
    ("provider", &[]),
    ("from", &[]),
    ("max_per_minute", &[]),
    ("host", &["smtp"]),
    ("port", &["smtp"]),
    ("tls", &["smtp"]),
    ("username", &["smtp"]),
    ("password", &["smtp"]),
    ("api_key", &["postmark", "sendgrid", "mailgun", "resend"]),
    ("domain", &["mailgun"]),
    ("region", &["mailgun", "ses"]),
    ("access_key_id", &["ses"]),
    ("secret_access_key", &["ses"]),
];

/// Keys that are installation secrets (`secrets`, write-only), not
/// readable settings.
pub const SECRET_KEYS: &[&str] = &["password", "api_key", "access_key_id", "secret_access_key"];

fn bad(msg: impl Into<String>) -> ExtError {
    ExtError::never(msg.into())
}

fn where_(key: &str) -> String {
    if SECRET_KEYS.contains(&key) {
        format!("secrets.{key}")
    } else {
        format!("settings.{key}")
    }
}

struct Keys<'a>(&'a Map<String, Value>);

impl Keys<'_> {
    fn opt_str(&self, key: &str) -> Result<Option<String>, ExtError> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.trim().is_empty() => {
                Err(bad(format!("{} is empty", where_(key))))
            }
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(bad(format!("{} must be a string", where_(key)))),
        }
    }

    fn str(&self, key: &str, provider: &str) -> Result<String, ExtError> {
        self.opt_str(key)?.ok_or_else(|| {
            bad(format!(
                "{} is required for provider `{provider}`",
                where_(key)
            ))
        })
    }

    fn opt_u64(&self, key: &str) -> Result<Option<u64>, ExtError> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => n
                .as_u64()
                .map(Some)
                .ok_or_else(|| bad(format!("{} must be a positive whole number", where_(key)))),
            Some(_) => Err(bad(format!("{} must be a number", where_(key)))),
        }
    }
}

/// Values and secrets must not carry control characters (they end up in
/// headers and protocol lines).
fn no_controls(key: &str, v: &str) -> Result<(), ExtError> {
    if v.chars().any(char::is_control) {
        return Err(bad(format!("{} contains control characters", where_(key))));
    }
    Ok(())
}

fn aws_region(r: &str) -> bool {
    // `eu-west-1`, `us-gov-west-1`, `ap-southeast-3`: lower-case words
    // joined by `-`, ending in a number.
    let parts: Vec<&str> = r.split('-').collect();
    parts.len() >= 3
        && parts[..parts.len() - 1]
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_lowercase()))
        && parts[parts.len() - 1]
            .parse::<u8>()
            .is_ok_and(|n| n > 0 && !parts[parts.len() - 1].starts_with('0'))
}

impl Config {
    /// Check the merged settings and secrets.
    pub fn from_settings(v: &Value) -> Result<Config, ExtError> {
        let map = v
            .as_object()
            .ok_or_else(|| bad("settings must be a JSON object"))?;
        let k = Keys(map);
        let provider = k.opt_str("provider")?.ok_or_else(|| {
            bad("settings.provider is required: smtp, postmark, sendgrid, mailgun, resend or ses")
        })?;
        let known = ["smtp", "postmark", "sendgrid", "mailgun", "resend", "ses"];
        if !known.contains(&provider.as_str()) {
            return Err(bad(
                "settings.provider must be one of smtp, postmark, sendgrid, mailgun, resend, ses",
            ));
        }
        for key in map.keys() {
            match KEYS.iter().find(|(k, _)| k == key) {
                None => {
                    return Err(bad(format!("settings: unknown key `{key}`")));
                }
                Some((_, users)) if !users.is_empty() && !users.contains(&provider.as_str()) => {
                    if !map[key].is_null() {
                        return Err(bad(format!(
                            "{} is not used by provider `{provider}`",
                            where_(key)
                        )));
                    }
                }
                Some(_) => {}
            }
        }
        for (key, value) in map {
            if let Value::String(s) = value {
                no_controls(key, s)?;
            }
        }

        let from = k
            .opt_str("from")?
            .ok_or_else(|| bad("settings.from is required (the sender address)"))?;
        address::check(&from)
            .map_err(|why| bad(format!("settings.from is not an e-mail address: it {why}")))?;

        let max_per_minute = match k.opt_u64("max_per_minute")? {
            None => None,
            Some(n @ 1..=100_000) => Some(n as u32),
            Some(_) => return Err(bad("settings.max_per_minute must be 1 to 100000")),
        };

        let p = provider.as_str();
        let provider = match p {
            "smtp" => {
                let host = k.str("host", p)?;
                address::check_domain(&host).map_err(|why| {
                    bad(format!(
                        "settings.host must be a host name (no scheme or port): it {why}"
                    ))
                })?;
                let tls = match k.opt_str("tls")?.as_deref() {
                    None | Some("starttls") => Tls::Starttls,
                    Some("implicit") => Tls::Implicit,
                    Some(_) => return Err(bad("settings.tls must be `starttls` or `implicit`")),
                };
                let port = match k.opt_u64("port")? {
                    None => match tls {
                        Tls::Starttls => 587,
                        Tls::Implicit => 465,
                    },
                    Some(25) => {
                        return Err(bad(
                            "settings.port 25 is not allowed: use the submission port (587 with \
                             starttls, 465 with implicit)",
                        ));
                    }
                    Some(n @ 1..=65535) => n as u16,
                    Some(_) => return Err(bad("settings.port must be 1 to 65535")),
                };
                let username = k.opt_str("username")?;
                let password = k.opt_str("password")?;
                match (&username, &password) {
                    (Some(_), None) => {
                        return Err(bad("secrets.password is required with settings.username"));
                    }
                    (None, Some(_)) => {
                        return Err(bad("settings.username is required with secrets.password"));
                    }
                    _ => {}
                }
                Provider::Smtp(SmtpServer {
                    host,
                    port,
                    tls,
                    username,
                    password,
                })
            }
            "postmark" => Provider::Postmark {
                api_key: k.str("api_key", p)?,
            },
            "sendgrid" => Provider::Sendgrid {
                api_key: k.str("api_key", p)?,
            },
            "resend" => Provider::Resend {
                api_key: k.str("api_key", p)?,
            },
            "mailgun" => {
                let api_key = k.str("api_key", p)?;
                let domain = k.str("domain", p)?;
                address::check_domain(&domain).map_err(|why| {
                    bad(format!("settings.domain must be a domain name: it {why}"))
                })?;
                let region = match k.opt_str("region")?.as_deref() {
                    None | Some("us") => MailgunRegion::Us,
                    Some("eu") => MailgunRegion::Eu,
                    Some(_) => return Err(bad("settings.region must be `us` or `eu` for mailgun")),
                };
                Provider::Mailgun {
                    api_key,
                    domain,
                    region,
                }
            }
            "ses" => {
                let region = k.str("region", p)?;
                if !aws_region(&region) {
                    return Err(bad(
                        "settings.region must be an AWS region name such as `eu-west-1`",
                    ));
                }
                Provider::Ses {
                    region,
                    access_key_id: k.str("access_key_id", p)?,
                    secret_access_key: k.str("secret_access_key", p)?,
                }
            }
            _ => unreachable!("checked above"),
        };
        Ok(Config {
            from,
            provider,
            max_per_minute,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn err(v: Value) -> String {
        Config::from_settings(&v).unwrap_err().message
    }

    #[test]
    fn smtp_defaults_and_checks() {
        let c = Config::from_settings(&json!({
            "provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com",
        }))
        .unwrap();
        assert_eq!(
            c.provider,
            Provider::Smtp(SmtpServer {
                host: "smtp.example.com".into(),
                port: 587,
                tls: Tls::Starttls,
                username: None,
                password: None,
            })
        );
        let c = Config::from_settings(&json!({
            "provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com",
            "tls": "implicit", "username": "u", "password": "hunter2",
        }))
        .unwrap();
        let Provider::Smtp(s) = c.provider else {
            panic!()
        };
        assert_eq!((s.port, s.tls), (465, Tls::Implicit));

        let base =
            json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com"});
        let with = |k: &str, v: Value| {
            let mut b = base.clone();
            b[k] = v;
            b
        };
        assert!(err(with("port", json!(25))).contains("port 25"));
        assert!(err(with("port", json!(70000))).contains("settings.port"));
        assert!(err(with("tls", json!("none"))).contains("settings.tls"));
        assert!(err(with("host", json!("smtp://x.example"))).contains("settings.host"));
        assert!(err(with("username", json!("u"))).contains("secrets.password is required"));
        assert!(err(with("password", json!("p"))).contains("settings.username is required"));
        assert!(err(with("api_key", json!("k"))).contains("secrets.api_key is not used"));
    }

    #[test]
    fn messages_name_keys_never_values() {
        let secret = "s3cr3t-value-XYZ";
        for v in [
            json!({"provider": "postmark", "from": "a@example.com", "api_key": format!("{secret}\n")}),
            json!({"provider": "postmark", "from": secret, "api_key": secret}),
            json!({"provider": "ses", "from": "a@example.com", "region": secret}),
            json!({"provider": "smtp", "from": "a@example.com", "host": "h.example", "port": 25, "password": secret, "username": "u"}),
            json!({"provider": secret}),
        ] {
            let m = err(v);
            assert!(!m.contains(secret), "{m}");
        }
    }

    #[test]
    fn each_provider_needs_its_keys() {
        assert!(err(json!({})).contains("settings.provider is required"));
        assert!(err(json!({"provider": "pigeon"})).contains("settings.provider must be"));
        assert!(err(json!({"provider": "resend"})).contains("settings.from is required"));
        assert!(
            err(json!({"provider": "resend", "from": "nope"}))
                .contains("settings.from is not an e-mail address")
        );
        assert!(
            err(json!({"provider": "resend", "from": "a@example.com"}))
                .contains("secrets.api_key is required for provider `resend`")
        );
        assert!(
            err(json!({"provider": "mailgun", "from": "a@example.com", "api_key": "k"}))
                .contains("settings.domain is required")
        );
        assert!(
            err(json!({"provider": "mailgun", "from": "a@example.com", "api_key": "k", "domain": "mg.example.com", "region": "ap"}))
                .contains("settings.region must be `us` or `eu`")
        );
        assert!(
            err(json!({"provider": "ses", "from": "a@example.com", "region": "eu-west-1", "access_key_id": "a"}))
                .contains("secrets.secret_access_key is required")
        );
        assert!(
            err(json!({"provider": "ses", "from": "a@example.com", "region": "Europe", "access_key_id": "a", "secret_access_key": "b"}))
                .contains("settings.region must be an AWS region")
        );
        assert!(
            err(json!({"provider": "resend", "from": "a@example.com", "api_key": "k", "colour": "red"}))
                .contains("unknown key `colour`")
        );
        assert!(
            err(json!({"provider": "resend", "from": "a@example.com", "api_key": "k", "max_per_minute": 0}))
                .contains("max_per_minute")
        );
        assert!(
            err(json!({"provider": "resend", "from": "a@example.com", "api_key": ""}))
                .contains("secrets.api_key is empty")
        );
        let c = Config::from_settings(&json!({"provider": "mailgun", "from": "a@example.com", "api_key": "k", "domain": "mg.example.com", "region": "eu", "max_per_minute": 30})).unwrap();
        assert_eq!(c.max_per_minute, Some(30));
        assert_eq!(
            c.provider,
            Provider::Mailgun {
                api_key: "k".into(),
                domain: "mg.example.com".into(),
                region: MailgunRegion::Eu
            }
        );
        for r in [
            "eu-west-1",
            "us-gov-west-1",
            "ap-southeast-3",
            "il-central-1",
        ] {
            assert!(aws_region(r), "{r}");
        }
        for r in ["eu-west", "eu-west-0", "EU-west-1", "eu--1", "eu-west-1a"] {
            assert!(!aws_region(r), "{r}");
        }
    }
}
