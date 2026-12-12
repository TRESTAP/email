//! The HTTP providers: one request per message.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Map, Value, json};
use trestap::ext::http;

use crate::mime;
use crate::request::SendRequest;
use crate::settings::MailgunRegion;
use crate::sigv4;

/// What every provider request is built from.
pub struct Outgoing<'a> {
    pub from: &'a str,
    pub req: &'a SendRequest,
    pub event_id: &'a str,
    /// The RFC 5322 message (SES sends it raw).
    pub message: &'a [u8],
}

impl Outgoing<'_> {
    /// `"Name" <addr>` or `addr`, for APIs that take a mailbox string.
    /// JSON and form values carry UTF-8, so a name is only quoted.
    fn sender(&self) -> String {
        match self.req.from_name.as_deref() {
            None => self.from.to_owned(),
            Some(n) => {
                let quoted = n.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{quoted}\" <{}>", self.from)
            }
        }
    }

    fn message_id(&self) -> String {
        format!("<{}>", mime::message_id(self.event_id))
    }
}

pub const POSTMARK_URL: &str = "https://api.postmarkapp.com/email";
pub const SENDGRID_URL: &str = "https://api.sendgrid.com/v3/mail/send";
pub const RESEND_URL: &str = "https://api.resend.com/emails";

fn insert_opt(m: &mut Map<String, Value>, key: &str, v: Option<&String>) {
    if let Some(v) = v {
        m.insert(key.into(), Value::String(v.clone()));
    }
}

/// Postmark: `POST /email` with the server token.
pub fn postmark(o: &Outgoing<'_>, api_key: &str) -> http::Request {
    let r = o.req;
    let mut b = Map::new();
    b.insert("From".into(), o.sender().into());
    b.insert("To".into(), r.to.join(", ").into());
    if !r.cc.is_empty() {
        b.insert("Cc".into(), r.cc.join(", ").into());
    }
    if !r.bcc.is_empty() {
        b.insert("Bcc".into(), r.bcc.join(", ").into());
    }
    insert_opt(&mut b, "ReplyTo", r.reply_to.as_ref());
    b.insert("Subject".into(), r.subject.clone().into());
    insert_opt(&mut b, "TextBody", r.text.as_ref());
    insert_opt(&mut b, "HtmlBody", r.html.as_ref());
    b.insert("MessageStream".into(), "outbound".into());
    b.insert(
        "Headers".into(),
        json!([{"Name": "Message-ID", "Value": o.message_id()}]),
    );
    b.insert("Metadata".into(), json!({"trestap_event_id": o.event_id}));
    http::Request::post(POSTMARK_URL)
        .header("Accept", "application/json")
        .header("X-Postmark-Server-Token", api_key)
        .json(&Value::Object(b))
}

fn emails(list: &[String]) -> Value {
    Value::Array(list.iter().map(|a| json!({"email": a})).collect())
}

/// SendGrid v3: `POST /v3/mail/send` with a bearer key.
pub fn sendgrid(o: &Outgoing<'_>, api_key: &str) -> http::Request {
    let r = o.req;
    let mut pers = Map::new();
    pers.insert("to".into(), emails(&r.to));
    if !r.cc.is_empty() {
        pers.insert("cc".into(), emails(&r.cc));
    }
    if !r.bcc.is_empty() {
        pers.insert("bcc".into(), emails(&r.bcc));
    }
    let mut from = Map::new();
    from.insert("email".into(), o.from.into());
    insert_opt(&mut from, "name", r.from_name.as_ref());
    let mut content = Vec::new();
    if let Some(t) = &r.text {
        content.push(json!({"type": "text/plain", "value": t}));
    }
    if let Some(h) = &r.html {
        content.push(json!({"type": "text/html", "value": h}));
    }
    let mut b = Map::new();
    b.insert("personalizations".into(), json!([Value::Object(pers)]));
    b.insert("from".into(), Value::Object(from));
    if let Some(rt) = &r.reply_to {
        b.insert("reply_to".into(), json!({"email": rt}));
    }
    b.insert("subject".into(), r.subject.clone().into());
    b.insert("content".into(), Value::Array(content));
    b.insert("headers".into(), json!({"Message-ID": o.message_id()}));
    b.insert(
        "custom_args".into(),
        json!({"trestap_event_id": o.event_id}),
    );
    http::Request::post(SENDGRID_URL)
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&Value::Object(b))
}

/// `application/x-www-form-urlencoded` encoding of one value.
pub fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The Mailgun messages URL of a domain.
pub fn mailgun_url(domain: &str, region: MailgunRegion) -> String {
    format!("https://{}/v3/{domain}/messages", region.api_host())
}

/// Mailgun: `POST /v3/<domain>/messages` as a form, basic auth `api:<key>`.
pub fn mailgun(
    o: &Outgoing<'_>,
    api_key: &str,
    domain: &str,
    region: MailgunRegion,
) -> http::Request {
    let r = o.req;
    let mut fields: Vec<(&str, String)> = vec![("from", o.sender())];
    fields.extend(r.to.iter().map(|a| ("to", a.clone())));
    fields.extend(r.cc.iter().map(|a| ("cc", a.clone())));
    fields.extend(r.bcc.iter().map(|a| ("bcc", a.clone())));
    fields.push(("subject", r.subject.clone()));
    if let Some(t) = &r.text {
        fields.push(("text", t.clone()));
    }
    if let Some(h) = &r.html {
        fields.push(("html", h.clone()));
    }
    if let Some(rt) = &r.reply_to {
        fields.push(("h:Reply-To", rt.clone()));
    }
    fields.push(("h:Message-Id", o.message_id()));
    fields.push(("v:trestap_event_id", o.event_id.to_owned()));
    let body = fields
        .iter()
        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let auth = B64.encode(format!("api:{api_key}"));
    http::Request::post(&mailgun_url(domain, region))
        .header("Authorization", format!("Basic {auth}"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
}

/// Resend: `POST /emails` with a bearer key and the event ID as the
/// `Idempotency-Key` (a redelivered event is not sent twice within
/// Resend's 24-hour idempotency window).
pub fn resend(o: &Outgoing<'_>, api_key: &str) -> http::Request {
    let r = o.req;
    let mut b = Map::new();
    b.insert("from".into(), o.sender().into());
    b.insert("to".into(), json!(r.to));
    if !r.cc.is_empty() {
        b.insert("cc".into(), json!(r.cc));
    }
    if !r.bcc.is_empty() {
        b.insert("bcc".into(), json!(r.bcc));
    }
    insert_opt(&mut b, "reply_to", r.reply_to.as_ref());
    b.insert("subject".into(), r.subject.clone().into());
    insert_opt(&mut b, "text", r.text.as_ref());
    insert_opt(&mut b, "html", r.html.as_ref());
    http::Request::post(RESEND_URL)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Idempotency-Key", o.event_id)
        .json(&Value::Object(b))
}

/// The SES v2 host of a region.
pub fn ses_host(region: &str) -> String {
    format!("email.{region}.amazonaws.com")
}

/// The SES v2 SendEmail path.
pub const SES_PATH: &str = "/v2/email/outbound-emails";

/// `YYYYMMDDTHHMMSSZ` of a time in microseconds.
pub fn amz_date(micros: i64) -> String {
    let secs = micros.div_euclid(1_000_000);
    let (y, m, d) = mime::civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The SES request body: the raw message, with every recipient (blind
/// ones too) in `Destination`.
pub fn ses_body(o: &Outgoing<'_>) -> Vec<u8> {
    let r = o.req;
    let mut dest = Map::new();
    dest.insert("ToAddresses".into(), json!(r.to));
    if !r.cc.is_empty() {
        dest.insert("CcAddresses".into(), json!(r.cc));
    }
    if !r.bcc.is_empty() {
        dest.insert("BccAddresses".into(), json!(r.bcc));
    }
    let mut b = Map::new();
    b.insert("FromEmailAddress".into(), o.from.into());
    b.insert("Destination".into(), Value::Object(dest));
    if let Some(rt) = &r.reply_to {
        b.insert("ReplyToAddresses".into(), json!([rt]));
    }
    b.insert(
        "Content".into(),
        json!({"Raw": {"Data": B64.encode(o.message)}}),
    );
    serde_json::to_vec(&Value::Object(b)).expect("JSON values serialise")
}

/// Amazon SES v2 `SendEmail`, signed with Signature Version 4 at `micros`.
pub fn ses(
    o: &Outgoing<'_>,
    region: &str,
    access_key_id: &str,
    secret_access_key: &str,
    micros: i64,
) -> http::Request {
    let host = ses_host(region);
    let body = ses_body(o);
    let date = amz_date(micros);
    let payload = sigv4::sha256_hex(&body);
    let auth = sigv4::authorization(&sigv4::Signing {
        method: "POST",
        path: SES_PATH,
        query: "",
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("host".into(), host.clone()),
            ("x-amz-date".into(), date.clone()),
        ],
        payload_sha256: &payload,
        region,
        service: "ses",
        amz_date: &date,
        access_key: access_key_id,
        secret_key: secret_access_key,
    });
    http::Request::post(&format!("https://{host}{SES_PATH}"))
        .header("Content-Type", "application/json")
        .header("x-amz-date", date)
        .header("Authorization", auth)
        .body(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        assert_eq!(form_encode("h:Reply-To"), "h%3AReply-To");
    }

    #[test]
    fn amz_dates() {
        assert_eq!(amz_date(1_767_607_200_500_000), "20260105T100000Z");
        assert_eq!(amz_date(0), "19700101T000000Z");
    }
}
