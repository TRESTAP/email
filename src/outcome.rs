//! How answers become outcomes: `ack`, `retry` (with `Retry-After`) or
//! `fail`, with the provider's error text and never a secret.

use std::time::Duration;

use serde_json::Value;
use trestap::ext::{ExtError, http};

use crate::mime::days_from_civil;

/// Longest wait taken from a `Retry-After` (the delivery policy caps it
/// further).
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);
/// Longest provider text kept in a reason.
const MAX_TEXT: usize = 300;

/// `text` without control characters, cut to [`MAX_TEXT`] characters,
/// with every secret replaced.
pub fn clean(text: &str, secrets: &[&str]) -> String {
    let mut t: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        t = t.replace(s, "[redacted]");
    }
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > MAX_TEXT {
        let mut cut: String = t.chars().take(MAX_TEXT).collect();
        cut.push('…');
        cut
    } else {
        t
    }
}

/// The error text of a provider's answer: the JSON message fields the
/// providers use, else the body as text.
pub fn error_text(body: &[u8]) -> String {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        let mut parts = Vec::new();
        // Postmark `Message`, Mailgun/Resend/SES `message`, SES `Message`.
        for k in ["Message", "message", "error", "name"] {
            if let Some(s) = v.get(k).and_then(Value::as_str) {
                parts.push(s.to_owned());
                break;
            }
        }
        // SendGrid `errors: [{message, field}]`.
        if let Some(errs) = v.get("errors").and_then(Value::as_array) {
            for e in errs.iter().take(3) {
                match (
                    e.get("message").and_then(Value::as_str),
                    e.get("field").and_then(Value::as_str),
                ) {
                    (Some(m), Some(f)) => parts.push(format!("{f}: {m}")),
                    (Some(m), None) => parts.push(m.to_owned()),
                    _ => {}
                }
            }
        }
        if let Some(code) = v.get("ErrorCode").and_then(Value::as_i64) {
            parts.push(format!("(Postmark error {code})"));
        }
        if !parts.is_empty() {
            return parts.join("; ");
        }
    }
    String::from_utf8_lossy(body).into_owned()
}

/// Seconds since the epoch of an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`).
fn imf_fixdate(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let d: i64 = parts[1].parse().ok()?;
    const MO: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let m = MO.iter().position(|x| *x == parts[2])? as i64 + 1;
    let y: i64 = parts[3].parse().ok()?;
    let hms: Vec<i64> = parts[4]
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    if hms.len() != 3 || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2])
}

/// A `Retry-After` value (seconds or an HTTP date), relative to `now`
/// (microseconds), capped at [`MAX_RETRY_AFTER`].
pub fn retry_after(value: &str, now_micros: i64) -> Option<Duration> {
    let v = value.trim();
    let secs = match v.parse::<u64>() {
        Ok(s) => s,
        Err(_) => {
            let at = imf_fixdate(v)?;
            u64::try_from(at - now_micros.div_euclid(1_000_000)).unwrap_or(0)
        }
    };
    Some(Duration::from_secs(secs).min(MAX_RETRY_AFTER))
}

/// The outcome of a provider's HTTP answer: 2xx `ack`; 408, 429 and 5xx
/// retry (after `Retry-After` when given); other statuses fail.
pub fn http_answer(
    provider: &str,
    resp: &http::Response,
    secrets: &[&str],
    now_micros: i64,
) -> Result<(), ExtError> {
    if resp.is_success() {
        return Ok(());
    }
    let text = clean(&error_text(&resp.body), secrets);
    let msg = if text.is_empty() {
        format!("{provider} answered HTTP {}", resp.status)
    } else {
        format!("{provider} answered HTTP {}: {text}", resp.status)
    };
    let s = resp.status;
    if s == 408 || s == 429 || (500..600).contains(&s) {
        let e = ExtError::new(msg);
        Err(
            match resp
                .header_value("retry-after")
                .and_then(|v| retry_after(v, now_micros))
            {
                Some(d) => e.retry_after(d),
                None => e,
            },
        )
    } else {
        Err(ExtError::never(msg))
    }
}

/// An HTTP failure before any answer: refusals by the host never retry,
/// network failures and timeouts do.
pub fn http_failure(provider: &str, e: http::Error, secrets: &[&str]) -> ExtError {
    match e {
        http::Error::NotAllowed(m) => ExtError::never(format!(
            "{provider}: the request was not allowed ({}); the provider's host must be in the \
             installation's allowed hosts",
            clean(&m, secrets)
        )),
        other => {
            let mut e = http::to_ext_error(other);
            e.message = format!("{provider}: {}", clean(&e.message, secrets));
            e
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trestap::ext::Retry;

    const NOW: i64 = 1_767_607_200_000_000; // 2026-01-05T10:00:00Z

    #[test]
    fn retry_after_values() {
        assert_eq!(retry_after("120", NOW), Some(Duration::from_secs(120)));
        assert_eq!(retry_after("999999", NOW), Some(MAX_RETRY_AFTER));
        assert_eq!(
            retry_after("Mon, 05 Jan 2026 10:01:30 GMT", NOW),
            Some(Duration::from_secs(90))
        );
        assert_eq!(
            retry_after("Mon, 05 Jan 2026 09:00:00 GMT", NOW),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_after("soon", NOW), None);
    }

    #[test]
    fn statuses_map_to_outcomes() {
        let r = |s: u16, body: &str| http::Response::new(s, body.as_bytes().to_vec());
        assert!(http_answer("p", &r(202, ""), &[], NOW).is_ok());
        let e = http_answer("p", &r(500, "boom"), &[], NOW).unwrap_err();
        assert_eq!(e.retry, Retry::Policy);
        assert_eq!(e.message, "p answered HTTP 500: boom");
        let e = http_answer(
            "p",
            &r(429, "{\"message\":\"slow down\"}").with_header("Retry-After", "30"),
            &[],
            NOW,
        )
        .unwrap_err();
        assert_eq!(e.retry, Retry::After(Duration::from_secs(30)));
        assert_eq!(e.message, "p answered HTTP 429: slow down");
        let e = http_answer(
            "p",
            &r(422, "{\"ErrorCode\":300,\"Message\":\"Invalid email\"}"),
            &[],
            NOW,
        )
        .unwrap_err();
        assert_eq!(e.retry, Retry::Never);
        assert_eq!(
            e.message,
            "p answered HTTP 422: Invalid email; (Postmark error 300)"
        );
        let e =
            http_answer("p", &r(401, "bad key KEY-1234 given"), &["KEY-1234"], NOW).unwrap_err();
        assert_eq!(e.retry, Retry::Never);
        assert!(!e.message.contains("KEY-1234"), "{}", e.message);
        let e = http_answer(
            "sendgrid",
            &r(400, r#"{"errors":[{"message":"Does not contain a valid address.","field":"personalizations.0.to.0.email"}]}"#),
            &[],
            NOW,
        )
        .unwrap_err();
        assert_eq!(
            e.message,
            "sendgrid answered HTTP 400: personalizations.0.to.0.email: Does not contain a valid address."
        );
    }

    #[test]
    fn clean_strips_controls_and_cuts() {
        assert_eq!(clean("a\r\nb\tc", &[]), "a b c");
        assert_eq!(clean(&"x".repeat(400), &[]).chars().count(), MAX_TEXT + 1);
    }
}
