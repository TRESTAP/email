//! A small RFC 5322 / MIME message builder.
//!
//! Not `lettre`: its builder pulls in random boundaries and message IDs
//! (`fastrand`, `uuid` with `getrandom`) and the system clock, which the
//! sandbox does not give; this one is deterministic (boundary and
//! `Message-ID` derive from the event) so a retry builds the same bytes.
//!
//! Header safety: every address is checked by [`crate::address`] (no
//! spaces, quotes, angle brackets, commas or line breaks), and free text
//! (subject, display name) is either plain printable ASCII or RFC 2047
//! encoded words, so nothing a sender writes can start a new header line.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use sha2::{Digest, Sha256};

/// What goes into one message.
#[derive(Debug, Clone)]
pub struct Message<'a> {
    pub from: &'a str,
    pub from_name: Option<&'a str>,
    pub to: &'a [String],
    pub cc: &'a [String],
    pub reply_to: Option<&'a str>,
    pub subject: &'a str,
    pub text: Option<&'a str>,
    pub html: Option<&'a str>,
    /// Without angle brackets: `<id>@trestap.email`.
    pub message_id: &'a str,
    /// Microseconds since the Unix epoch.
    pub date_micros: i64,
}

/// The `Message-ID` of an event's message, without angle brackets.
pub fn message_id(event_id: &str) -> String {
    format!("{event_id}@trestap.email")
}

/// RFC 5322 date-time in UTC: `Mon, 05 Jan 2026 10:00:00 +0000`.
pub fn rfc5322_date(micros: i64) -> String {
    let secs = micros.div_euclid(1_000_000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    const WD: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MO: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {d:02} {} {y:04} {:02}:{:02}:{:02} +0000",
        WD[days.rem_euclid(7) as usize],
        MO[(m - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// (year, month 1-12, day 1-31) of a day count since 1970-01-01
/// (Howard Hinnant's `civil_from_days`).
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Day count since 1970-01-01 of a civil date (inverse of
/// [`civil_from_days`]).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whether `s` can be written as is in an unstructured header.
fn plain_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b)) && !s.contains("=?")
}

/// RFC 2047 `B` encoded words of `s` (UTF-8), each at most 75
/// characters, joined by folding white space. Never splits a character.
pub fn encoded_words(s: &str) -> String {
    // 39 input bytes -> 52 base64 characters -> 64 with `=?UTF-8?B?` `?=`,
    // so `Subject: ` and the first word stay within 78 columns.
    const MAX_BYTES: usize = 39;
    let mut words = Vec::new();
    let mut chunk = String::new();
    for c in s.chars() {
        if chunk.len() + c.len_utf8() > MAX_BYTES {
            words.push(std::mem::take(&mut chunk));
        }
        chunk.push(c);
    }
    if !chunk.is_empty() || words.is_empty() {
        words.push(chunk);
    }
    words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", B64.encode(w.as_bytes())))
        .collect::<Vec<_>>()
        .join("\r\n ")
}

/// An unstructured header value (`Subject`): plain when short printable
/// ASCII, else encoded words.
fn unstructured(name: &str, s: &str) -> String {
    if plain_ascii(s) && name.len() + 2 + s.len() <= 78 {
        s.to_owned()
    } else {
        encoded_words(s)
    }
}

/// A mailbox: `addr`, or `"Name" <addr>` / `=?UTF-8?B?...?= <addr>`.
pub fn mailbox(addr: &str, name: Option<&str>) -> String {
    match name {
        None => addr.to_owned(),
        Some(n) if plain_ascii(n) && n.len() <= 60 => {
            let quoted = n.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{quoted}\" <{addr}>")
        }
        Some(n) => format!("{} <{addr}>", encoded_words(n)),
    }
}

/// An address list header value, one address per folded line.
fn address_list(addrs: &[String]) -> String {
    addrs.join(",\r\n ")
}

/// Lines ending in CRLF (lone CR or LF become CRLF).
pub fn crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 40);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

/// A body part's headers and encoded content.
fn part(content_type: &str, body: &str, boundary: &str) -> String {
    let body = crlf(body);
    let seven_bit =
        body.is_ascii() && body.split("\r\n").all(|l| l.len() <= 998) && !body.contains(boundary);
    if seven_bit {
        let mut b = body;
        if !b.ends_with("\r\n") {
            b.push_str("\r\n");
        }
        format!(
            "Content-Type: {content_type}; charset=utf-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\n{b}"
        )
    } else {
        let enc = B64.encode(body.as_bytes());
        let mut wrapped = String::with_capacity(enc.len() + enc.len() / 38 + 2);
        for line in enc.as_bytes().chunks(76) {
            wrapped.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
            wrapped.push_str("\r\n");
        }
        format!(
            "Content-Type: {content_type}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{wrapped}"
        )
    }
}

/// The whole message: headers, blank line, body. No `Bcc` header (blind
/// recipients are only in the envelope).
pub fn build(m: &Message<'_>) -> Vec<u8> {
    let boundary = {
        let mut h = Sha256::new();
        h.update(m.message_id.as_bytes());
        h.update([0]);
        h.update(m.text.unwrap_or_default().as_bytes());
        h.update([0]);
        h.update(m.html.unwrap_or_default().as_bytes());
        let d = h.finalize();
        // `=_` never occurs in base64 output; 7bit parts are checked.
        format!("=_trestap_{}", crate::sigv4::hex(&d[..12]))
    };
    let mut out = String::new();
    let mut header = |name: &str, value: &str| {
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    };
    header("Date", &rfc5322_date(m.date_micros));
    header("From", &mailbox(m.from, m.from_name));
    header("To", &address_list(m.to));
    if !m.cc.is_empty() {
        header("Cc", &address_list(m.cc));
    }
    if let Some(r) = m.reply_to {
        header("Reply-To", r);
    }
    header("Subject", &unstructured("Subject", m.subject));
    header("Message-ID", &format!("<{}>", m.message_id));
    header("MIME-Version", "1.0");
    match (m.text, m.html) {
        (Some(t), Some(h)) => {
            out.push_str(&format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
            ));
            out.push_str("This is a multi-part message in MIME format.\r\n");
            for (ct, body) in [("text/plain", t), ("text/html", h)] {
                out.push_str(&format!("\r\n--{boundary}\r\n"));
                out.push_str(&part(ct, body, &boundary));
            }
            out.push_str(&format!("\r\n--{boundary}--\r\n"));
        }
        (Some(t), None) => out.push_str(&part("text/plain", t, &boundary)),
        (None, Some(h)) => out.push_str(&part("text/html", h, &boundary)),
        (None, None) => out.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\n\r\n"),
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-05T10:00:00.5Z.
    const NOW: i64 = 1_767_607_200_500_000;

    fn msg<'a>(to: &'a [String], subject: &'a str) -> Message<'a> {
        Message {
            from: "noreply@example.com",
            from_name: None,
            to,
            cc: &[],
            reply_to: None,
            subject,
            text: Some("Hello"),
            html: None,
            message_id: "00000000-0000-7000-8000-0000000000ab@trestap.email",
            date_micros: NOW,
        }
    }

    fn text(m: &Message<'_>) -> String {
        String::from_utf8(build(m)).unwrap()
    }

    fn headers(s: &str) -> Vec<&str> {
        s.split("\r\n\r\n").next().unwrap().split("\r\n").collect()
    }

    fn b64_words(v: &str) -> String {
        v.split("\r\n ")
            .map(|w| {
                let inner = w
                    .trim()
                    .strip_prefix("=?UTF-8?B?")
                    .and_then(|x| x.strip_suffix("?="))
                    .expect("an encoded word");
                assert!(w.trim().len() <= 75, "{w}");
                String::from_utf8(B64.decode(inner).unwrap()).unwrap()
            })
            .collect()
    }

    #[test]
    fn dates() {
        assert_eq!(rfc5322_date(NOW), "Mon, 05 Jan 2026 10:00:00 +0000");
        assert_eq!(rfc5322_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(
            rfc5322_date(951_782_400_000_000),
            "Tue, 29 Feb 2000 00:00:00 +0000"
        );
        for d in [-1000, 0, 11_016, 20_000, 100_000] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }

    #[test]
    fn a_plain_text_message() {
        let to = vec!["ada@example.com".to_owned(), "grace@example.com".to_owned()];
        let m = msg(&to, "Your parcel");
        let s = text(&m);
        assert_eq!(
            s,
            "Date: Mon, 05 Jan 2026 10:00:00 +0000\r\n\
             From: noreply@example.com\r\n\
             To: ada@example.com,\r\n grace@example.com\r\n\
             Subject: Your parcel\r\n\
             Message-ID: <00000000-0000-7000-8000-0000000000ab@trestap.email>\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             Content-Transfer-Encoding: 7bit\r\n\
             \r\n\
             Hello\r\n"
        );
    }

    #[test]
    fn utf8_subject_and_name_are_encoded_words() {
        let to = vec!["ada@example.com".to_owned()];
        let subject = "Grüße aus Köln — ".repeat(6);
        let mut m = msg(&to, &subject);
        m.from_name = Some("Bäckerei Müller");
        let s = text(&m);
        let h = s.split("\r\n\r\n").next().unwrap();
        assert!(h.is_ascii());
        let subj = h
            .split("\r\nSubject: ")
            .nth(1)
            .unwrap()
            .split("\r\nMessage-ID")
            .next()
            .unwrap();
        assert_eq!(b64_words(subj), subject);
        assert!(h.contains("From: =?UTF-8?B?"));
        assert!(h.contains("?= <noreply@example.com>"));
        let from = h
            .split("From: ")
            .nth(1)
            .unwrap()
            .split(" <")
            .next()
            .unwrap();
        assert_eq!(b64_words(from), "Bäckerei Müller");
        for line in s.split("\r\n") {
            assert!(line.len() <= 998);
        }
    }

    #[test]
    fn long_ascii_subjects_fold_and_markers_are_encoded() {
        let to = vec!["ada@example.com".to_owned()];
        let long = "x".repeat(998);
        let s = text(&msg(&to, &long));
        for line in headers(&s) {
            assert!(line.len() <= 78, "{line}");
        }
        let s = text(&msg(&to, "=?UTF-8?B?ZXZl?="));
        assert!(!s.contains("Subject: =?UTF-8?B?ZXZl?=\r\n"));
    }

    #[test]
    fn names_with_quotes_are_escaped() {
        assert_eq!(
            mailbox("a@example.com", Some("Ada \"the\" \\ Countess")),
            "\"Ada \\\"the\\\" \\\\ Countess\" <a@example.com>"
        );
        assert_eq!(mailbox("a@example.com", None), "a@example.com");
    }

    /// Even text that slipped past the request checks cannot start a
    /// header: control characters force encoded words.
    #[test]
    fn injection_cannot_add_headers() {
        let to = vec!["ada@example.com".to_owned()];
        let mut m = msg(&to, "Hi\r\nBcc: eve@example.com");
        m.from_name = Some("Desk\r\nBcc: eve@example.com");
        let s = text(&m);
        for line in headers(&s) {
            assert!(!line.starts_with("Bcc"), "{line}");
        }
        assert!(!s.contains("\r\nBcc:"));
        // And nothing but the headers we wrote.
        let names: Vec<&str> = headers(&s)
            .iter()
            .filter(|l| !l.starts_with(' '))
            .map(|l| l.split(':').next().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Date",
                "From",
                "To",
                "Subject",
                "Message-ID",
                "MIME-Version",
                "Content-Type",
                "Content-Transfer-Encoding"
            ]
        );
    }

    #[test]
    fn text_and_html_are_multipart_alternative() {
        let to = vec!["ada@example.com".to_owned()];
        let cc = vec!["grace@example.com".to_owned()];
        let mut m = msg(&to, "Hi");
        m.cc = &cc;
        m.reply_to = Some("desk@example.com");
        m.text = Some("Line one\nLine two");
        m.html = Some("<p>Grüße</p>");
        let s = text(&m);
        let ct = headers(&s)
            .into_iter()
            .find(|l| l.starts_with("Content-Type"))
            .unwrap();
        let boundary = ct
            .split("boundary=\"")
            .nth(1)
            .unwrap()
            .trim_end_matches('"');
        assert!(boundary.starts_with("=_trestap_"));
        assert!(s.contains("Cc: grace@example.com\r\n"));
        assert!(s.contains("Reply-To: desk@example.com\r\n"));
        let parts: Vec<&str> = s.split(&format!("--{boundary}")).collect();
        assert_eq!(parts.len(), 4, "preamble, text, html, end");
        assert!(parts[1].contains("text/plain"));
        assert!(parts[1].contains("7bit\r\n\r\nLine one\r\nLine two\r\n"));
        assert!(parts[2].contains("text/html"));
        assert!(parts[2].contains("base64"));
        let b64: String = parts[2]
            .split("\r\n\r\n")
            .nth(1)
            .unwrap()
            .split("\r\n")
            .collect();
        assert_eq!(
            String::from_utf8(B64.decode(b64).unwrap()).unwrap(),
            "<p>Grüße</p>"
        );
        assert_eq!(parts[3], "--\r\n");
        // Deterministic: a retry builds the same bytes.
        assert_eq!(build(&m), build(&m));
    }

    #[test]
    fn long_lines_go_base64_and_line_endings_become_crlf() {
        let to = vec!["ada@example.com".to_owned()];
        let long = "y".repeat(2000);
        let mut m = msg(&to, "Hi");
        m.text = Some(&long);
        let s = text(&m);
        assert!(s.contains("Content-Transfer-Encoding: base64"));
        for line in s.split("\r\n") {
            assert!(line.len() <= 998);
            assert!(!line.contains('\n') && !line.contains('\r'));
        }
        assert_eq!(crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
    }
}
