//! The send request an event carries (`trestap:email.send_requested`),
//! checked before anything is sent.

use serde_json::Value;
use trestap::ext::ExtError;

use crate::address;
use crate::settings::Provider;

/// The event type this extension sends.
pub const EVENT_TYPE: &str = "trestap:email.send_requested";

/// Most addresses in one of `to`, `cc`, `bcc`.
pub const MAX_PER_FIELD: usize = 50;
/// Most recipients of one message (the host's SMTP limit).
pub const MAX_RECIPIENTS: usize = 100;
/// Amazon SES takes at most 50 recipients per message.
pub const MAX_RECIPIENTS_SES: usize = 50;
/// Longest subject, in characters (RFC 5322's line limit).
pub const MAX_SUBJECT: usize = 998;
/// Longest display name of the sender, in characters.
pub const MAX_FROM_NAME: usize = 200;
/// Most bytes of `text` and `html` together.
pub const MAX_BODY: usize = 1024 * 1024;

/// One message to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendRequest {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Option<String>,
    pub subject: String,
    pub text: Option<String>,
    pub html: Option<String>,
    pub from_name: Option<String>,
}

fn bad(msg: impl Into<String>) -> ExtError {
    ExtError::never(msg.into())
}

fn opt_string(p: &Value, key: &str) -> Result<Option<String>, ExtError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(bad(format!("payload.{key} must be a string"))),
    }
}

fn list(p: &Value, key: &str) -> Result<Vec<String>, ExtError> {
    let items = match p.get(key) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad(format!("payload.{key} must be a list of addresses"))),
    };
    if items.len() > MAX_PER_FIELD {
        return Err(bad(format!(
            "payload.{key} has more than {MAX_PER_FIELD} addresses"
        )));
    }
    items
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let s = v
                .as_str()
                .ok_or_else(|| bad(format!("payload.{key}[{i}] must be a string")))?;
            let s = s.trim();
            address::check(s).map_err(|why| {
                bad(format!(
                    "payload.{key}[{i}] is not an e-mail address: it {why}"
                ))
            })?;
            Ok(s.to_owned())
        })
        .collect()
}

/// A header text (subject, display name): no line breaks or other control
/// characters but tab.
fn header_text(key: &str, s: &str, max: usize) -> Result<(), ExtError> {
    if s.contains(['\r', '\n']) {
        return Err(bad(format!("payload.{key} must not contain line breaks")));
    }
    if s.chars().any(|c| c.is_control() && c != '\t') {
        return Err(bad(format!("payload.{key} contains control characters")));
    }
    if s.chars().count() > max {
        return Err(bad(format!(
            "payload.{key} is longer than {max} characters"
        )));
    }
    Ok(())
}

impl SendRequest {
    /// Read and check a payload (its JSON form).
    pub fn from_payload(p: &Value) -> Result<SendRequest, ExtError> {
        if !p.is_object() {
            return Err(bad("the payload must be an object"));
        }
        let mut to = list(p, "to")?;
        let mut cc = list(p, "cc")?;
        let mut bcc = list(p, "bcc")?;
        if to.is_empty() {
            return Err(bad("payload.to needs at least one address"));
        }
        // Each recipient once, in the most visible field it is named in
        // (providers refuse duplicates across fields).
        let mut seen = std::collections::BTreeSet::new();
        for field in [&mut to, &mut cc, &mut bcc] {
            field.retain(|a| seen.insert(a.to_ascii_lowercase()));
        }
        if seen.len() > MAX_RECIPIENTS {
            return Err(bad(format!(
                "a message has at most {MAX_RECIPIENTS} recipients (to, cc and bcc together)"
            )));
        }
        let reply_to = opt_string(p, "reply_to")?.map(|s| s.trim().to_owned());
        if let Some(r) = &reply_to {
            address::check(r).map_err(|why| {
                bad(format!(
                    "payload.reply_to is not an e-mail address: it {why}"
                ))
            })?;
        }
        let subject =
            opt_string(p, "subject")?.ok_or_else(|| bad("payload.subject is required"))?;
        header_text("subject", &subject, MAX_SUBJECT)?;
        let from_name = opt_string(p, "from_name")?.filter(|s| !s.trim().is_empty());
        if let Some(n) = &from_name {
            header_text("from_name", n, MAX_FROM_NAME)?;
        }
        let text = opt_string(p, "text")?.filter(|s| !s.is_empty());
        let html = opt_string(p, "html")?.filter(|s| !s.is_empty());
        if text.is_none() && html.is_none() {
            return Err(bad("payload needs `text`, `html` or both"));
        }
        let size = text.as_ref().map_or(0, String::len) + html.as_ref().map_or(0, String::len);
        if size > MAX_BODY {
            return Err(bad(
                "payload.text and payload.html together are larger than 1 MiB",
            ));
        }
        for (key, body) in [("text", &text), ("html", &html)] {
            if body.as_deref().is_some_and(|b| b.contains('\0')) {
                return Err(bad(format!("payload.{key} contains a NUL character")));
            }
        }
        Ok(SendRequest {
            to,
            cc,
            bcc,
            reply_to,
            subject,
            text,
            html,
            from_name,
        })
    }

    /// Every recipient (the SMTP envelope).
    pub fn recipients(&self) -> Vec<String> {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .cloned()
            .collect()
    }

    /// Limits of one provider beyond the general ones.
    pub fn check_for(&self, provider: &Provider) -> Result<(), ExtError> {
        if matches!(provider, Provider::Ses { .. }) && self.recipients().len() > MAX_RECIPIENTS_SES
        {
            return Err(bad(format!(
                "Amazon SES takes at most {MAX_RECIPIENTS_SES} recipients per message (to, cc and bcc together)"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn err(v: Value) -> String {
        SendRequest::from_payload(&v).unwrap_err().message
    }

    #[test]
    fn reads_a_full_request_and_deduplicates() {
        let r = SendRequest::from_payload(&json!({
            "to": ["ada@example.com", " grace@example.com "],
            "cc": ["Ada@Example.com", "linus@example.com"],
            "bcc": ["linus@example.com", "ken@example.com"],
            "reply_to": "desk@example.com",
            "subject": "Hello",
            "text": "Hi",
            "html": null,
            "from_name": "Fleet desk",
        }))
        .unwrap();
        assert_eq!(r.to, ["ada@example.com", "grace@example.com"]);
        assert_eq!(r.cc, ["linus@example.com"]);
        assert_eq!(r.bcc, ["ken@example.com"]);
        assert_eq!(r.recipients().len(), 4);
        assert_eq!(r.html, None);
    }

    #[test]
    fn refuses_bad_requests_without_echoing_them() {
        let ok = json!({"to": ["a@example.com"], "subject": "s", "text": "t"});
        let with = |k: &str, v: Value| {
            let mut b = ok.clone();
            b[k] = v;
            b
        };
        assert!(err(with("to", json!([]))).contains("at least one"));
        assert!(err(with("to", json!("a@example.com"))).contains("list"));
        let fifty_one: Vec<String> = (0..51).map(|i| format!("u{i}@example.com")).collect();
        assert!(err(with("to", json!(fifty_one))).contains("more than 50"));
        let m = err(with("to", json!(["x@example.com\r\nBcc: eve@example.com"])));
        assert!(m.contains("payload.to[0] is not an e-mail address"), "{m}");
        assert!(!m.contains("eve"), "{m}");
        assert!(err(with("subject", json!("Hi\r\nBcc: eve@example.com"))).contains("line breaks"));
        assert!(err(with("subject", json!("Hi\u{7}"))).contains("control"));
        assert!(err(with("subject", json!("x".repeat(999)))).contains("998"));
        assert_eq!(
            SendRequest::from_payload(&with("subject", json!("é".repeat(998))))
                .unwrap()
                .subject
                .chars()
                .count(),
            998
        );
        assert!(err(with("from_name", json!("Desk\nBcc: x"))).contains("line breaks"));
        assert!(err(with("reply_to", json!("not an address"))).contains("reply_to"));
        assert!(err(json!({"to": ["a@example.com"], "subject": "s"})).contains("`text`, `html`"));
        assert!(err(json!({"to": ["a@example.com"], "text": "t"})).contains("subject is required"));
        assert!(err(with("text", json!("x".repeat(MAX_BODY + 1)))).contains("1 MiB"));
        let many =
            |p: &str| -> Vec<String> { (0..50).map(|i| format!("{p}{i}@example.com")).collect() };
        assert!(
            err(json!({"to": many("a"), "cc": many("b"), "bcc": many("c"), "subject": "s", "text": "t"}))
                .contains("at most 100 recipients")
        );
    }

    #[test]
    fn ses_takes_fifty_recipients() {
        let many: Vec<String> = (0..30).map(|i| format!("a{i}@example.com")).collect();
        let more: Vec<String> = (0..30).map(|i| format!("b{i}@example.com")).collect();
        let r = SendRequest::from_payload(
            &json!({"to": many, "cc": more, "subject": "s", "text": "t"}),
        )
        .unwrap();
        let ses = Provider::Ses {
            region: "eu-west-1".into(),
            access_key_id: "a".into(),
            secret_access_key: "b".into(),
        };
        assert!(
            r.check_for(&ses)
                .unwrap_err()
                .message
                .contains("50 recipients")
        );
        assert!(
            r.check_for(&Provider::Resend {
                api_key: "k".into()
            })
            .is_ok()
        );
    }
}
