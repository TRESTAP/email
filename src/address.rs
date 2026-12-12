//! E-mail address checks (RFC 5321/5322 `addr-spec`, dot-atom form only).
//!
//! Deliberately strict: ASCII only (no SMTPUTF8), no quoted local parts,
//! no comments, no IP literals, a domain with at least two labels. That
//! keeps every accepted address safe to put verbatim into a header, an
//! SMTP command and a provider API, and refuses anything that could carry
//! a line break, a second address or a header.

/// Characters of an RFC 5322 `atext`.
fn is_atext(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&c)
}

/// Why `s` is not an address we send to (never repeats the value).
pub fn check(s: &str) -> Result<(), &'static str> {
    if s.is_empty() {
        return Err("is empty");
    }
    if !s.is_ascii() {
        return Err("has non-ASCII characters (internationalised addresses are not supported)");
    }
    if s.len() > 254 {
        return Err("is longer than 254 characters");
    }
    let (local, domain) = s.rsplit_once('@').ok_or("has no `@`")?;
    if local.is_empty() || local.len() > 64 {
        return Err("has a local part that is empty or longer than 64 characters");
    }
    if local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return Err("has a local part with a misplaced `.`");
    }
    if !local.bytes().all(|c| c == b'.' || is_atext(c)) {
        return Err("has a character not allowed in a local part");
    }
    check_domain(domain).map_err(|_| "has an invalid domain")
}

/// A DNS host name with at least two labels (`example.com`).
pub fn check_domain(d: &str) -> Result<(), &'static str> {
    if d.is_empty() || d.len() > 253 {
        return Err("is empty or longer than 253 characters");
    }
    let labels: Vec<&str> = d.split('.').collect();
    if labels.len() < 2 {
        return Err("needs at least two labels");
    }
    for l in labels {
        if l.is_empty() || l.len() > 63 {
            return Err("has an empty label or one longer than 63 characters");
        }
        if l.starts_with('-') || l.ends_with('-') {
            return Err("has a label starting or ending with `-`");
        }
        if !l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err("has a character not allowed in a host name");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_addresses() {
        for a in [
            "ada@example.com",
            "a.b+tag@mail.example.co.uk",
            "x_y-z@sub-domain.example",
            "o'brien@example.ie",
        ] {
            assert_eq!(check(a), Ok(()), "{a}");
        }
    }

    #[test]
    fn refuses_anything_that_could_inject() {
        for a in [
            "",
            "ada",
            "ada@localhost",
            "ada@example.com\r\nBcc: eve@example.com",
            "ada@example.com\n",
            "ada@example.com, eve@example.com",
            "Ada <ada@example.com>",
            "\"ada\"@example.com",
            "ada@[127.0.0.1]",
            "ada@exa mple.com",
            ".ada@example.com",
            "a..da@example.com",
            "ada.@example.com",
            "adä@example.com",
            "ada@-example.com",
            "ada@example..com",
            "ada@example.com>",
            "ada@example.com;eve@example.com",
        ] {
            assert!(check(a).is_err(), "{a:?}");
        }
        assert!(check(&format!("{}@example.com", "a".repeat(65))).is_err());
    }
}
