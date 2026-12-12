//! Harness tests: the extension against send requests, with stand-in
//! providers, no server.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use trestap::ext::http::{Error as HttpError, Response};
use trestap::ext::testing::{Harness, HarnessError, Sample};
use trestap_ext_email::sigv4;
use trestap_ext_email::{__TrestapComponent, send};

/// 2026-01-05T10:00:00.5Z.
const NOW: i64 = 1_767_607_200_500_000;
const EVENT_ID: &str = "00000000-0000-7000-8000-0000000000ab";

fn manifest() -> String {
    include_str!("../trestap-extension.toml").to_owned()
}

fn bare() -> Harness {
    Harness::new(
        &manifest(),
        &[(
            "schemas/email.trestap",
            include_str!("../schemas/email.trestap"),
        )],
    )
    .unwrap()
}

fn harness(settings: Value) -> Harness {
    let h = bare();
    h.set_settings(settings);
    h.set_now(NOW);
    h
}

fn event(payload: Value) -> Value {
    json!({
        "type": "email.send_requested",
        "id": EVENT_ID,
        "payload": payload,
    })
}

fn full() -> Value {
    event(json!({
        "to": ["ada@example.com", "grace@example.com"],
        "cc": ["linus@example.com"],
        "bcc": ["ken@example.com"],
        "reply_to": "desk@example.com",
        "subject": "Grüße",
        "text": "Hello",
        "html": "<p>Hello</p>",
        "from_name": "Fleet desk",
    }))
}

fn json_body(req: &trestap::ext::http::Request) -> Value {
    serde_json::from_slice(&req.body).unwrap()
}

#[test]
fn samples_pass() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/samples");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    let mut failed = Vec::new();
    for p in paths {
        let sample: Sample = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let h = bare();
        match h.run_sample::<__TrestapComponent>(&sample) {
            Ok(o) if o.passed() => {}
            Ok(o) => failed.push(format!("{}: {}", p.display(), o.mismatches.join("; "))),
            Err(e) => failed.push(format!("{}: {e}", p.display())),
        }
    }
    assert!(failed.is_empty(), "samples failed:\n{}", failed.join("\n"));
}

#[test]
fn postmark() {
    let h = harness(
        json!({"provider": "postmark", "from": "noreply@example.com", "api_key": "pm-token"}),
    );
    h.deliver(send, full()).unwrap();
    let reqs = h.http_requests();
    assert_eq!(reqs.len(), 1);
    let r = &reqs[0];
    assert_eq!(
        (r.method.as_str(), r.url.as_str()),
        ("POST", "https://api.postmarkapp.com/email")
    );
    assert_eq!(r.header_value("x-postmark-server-token"), Some("pm-token"));
    assert_eq!(r.header_value("content-type"), Some("application/json"));
    assert_eq!(
        json_body(r),
        json!({
            "From": "\"Fleet desk\" <noreply@example.com>",
            "To": "ada@example.com, grace@example.com",
            "Cc": "linus@example.com",
            "Bcc": "ken@example.com",
            "ReplyTo": "desk@example.com",
            "Subject": "Grüße",
            "TextBody": "Hello",
            "HtmlBody": "<p>Hello</p>",
            "MessageStream": "outbound",
            "Headers": [{"Name": "Message-ID", "Value": format!("<{EVENT_ID}@trestap.email>")}],
            "Metadata": {"trestap_event_id": EVENT_ID},
        })
    );
}

#[test]
fn sendgrid() {
    let h = harness(
        json!({"provider": "sendgrid", "from": "noreply@example.com", "api_key": "SG.key"}),
    );
    h.deliver(send, full()).unwrap();
    let r = &h.http_requests()[0];
    assert_eq!(r.url, "https://api.sendgrid.com/v3/mail/send");
    assert_eq!(r.header_value("authorization"), Some("Bearer SG.key"));
    let b = json_body(r);
    assert_eq!(
        b["personalizations"],
        json!([{
            "to": [{"email": "ada@example.com"}, {"email": "grace@example.com"}],
            "cc": [{"email": "linus@example.com"}],
            "bcc": [{"email": "ken@example.com"}],
        }])
    );
    assert_eq!(
        b["from"],
        json!({"email": "noreply@example.com", "name": "Fleet desk"})
    );
    assert_eq!(b["reply_to"], json!({"email": "desk@example.com"}));
    assert_eq!(
        b["content"],
        json!([{"type": "text/plain", "value": "Hello"}, {"type": "text/html", "value": "<p>Hello</p>"}])
    );
    assert_eq!(b["custom_args"]["trestap_event_id"], EVENT_ID);
}

#[test]
fn mailgun_us_and_eu() {
    for (region, host) in [("us", "api.mailgun.net"), ("eu", "api.eu.mailgun.net")] {
        let h = harness(json!({
            "provider": "mailgun", "from": "noreply@mg.example.com", "api_key": "key-1",
            "domain": "mg.example.com", "region": region,
        }));
        h.deliver(send, full()).unwrap();
        let r = &h.http_requests()[0];
        assert_eq!(r.url, format!("https://{host}/v3/mg.example.com/messages"));
        assert_eq!(
            r.header_value("authorization"),
            Some(format!("Basic {}", B64.encode("api:key-1")).as_str())
        );
        assert_eq!(
            r.header_value("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        let body = String::from_utf8(r.body.clone()).unwrap();
        let fields: Vec<&str> = body.split('&').collect();
        for f in [
            "from=%22Fleet+desk%22+%3Cnoreply%40mg.example.com%3E",
            "to=ada%40example.com",
            "to=grace%40example.com",
            "cc=linus%40example.com",
            "bcc=ken%40example.com",
            "subject=Gr%C3%BC%C3%9Fe",
            "text=Hello",
            "html=%3Cp%3EHello%3C%2Fp%3E",
            "h%3AReply-To=desk%40example.com",
        ] {
            assert!(fields.contains(&f), "{f} in {body}");
        }
        assert!(body.contains(&format!("h%3AMessage-Id=%3C{EVENT_ID}%40trestap.email%3E")));
    }
}

#[test]
fn resend_is_idempotent_by_event_id() {
    let h =
        harness(json!({"provider": "resend", "from": "noreply@example.com", "api_key": "re_key"}));
    h.deliver(send, full()).unwrap();
    let r = &h.http_requests()[0];
    assert_eq!(r.url, "https://api.resend.com/emails");
    assert_eq!(r.header_value("authorization"), Some("Bearer re_key"));
    assert_eq!(r.header_value("idempotency-key"), Some(EVENT_ID));
    assert_eq!(
        json_body(r),
        json!({
            "from": "\"Fleet desk\" <noreply@example.com>",
            "to": ["ada@example.com", "grace@example.com"],
            "cc": ["linus@example.com"],
            "bcc": ["ken@example.com"],
            "reply_to": "desk@example.com",
            "subject": "Grüße",
            "text": "Hello",
            "html": "<p>Hello</p>",
        })
    );
}

#[test]
fn ses_sends_the_raw_message_signed_with_sigv4() {
    let h = harness(json!({
        "provider": "ses", "from": "noreply@example.com", "region": "eu-west-1",
        "access_key_id": "AKIDEXAMPLE", "secret_access_key": "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
    }));
    h.deliver(send, full()).unwrap();
    let r = &h.http_requests()[0];
    assert_eq!(
        r.url,
        "https://email.eu-west-1.amazonaws.com/v2/email/outbound-emails"
    );
    assert_eq!(r.header_value("x-amz-date"), Some("20260105T100000Z"));
    let expected = sigv4::authorization(&sigv4::Signing {
        method: "POST",
        path: "/v2/email/outbound-emails",
        query: "",
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("host".into(), "email.eu-west-1.amazonaws.com".into()),
            ("x-amz-date".into(), "20260105T100000Z".into()),
        ],
        payload_sha256: &sigv4::sha256_hex(&r.body),
        region: "eu-west-1",
        service: "ses",
        amz_date: "20260105T100000Z",
        access_key: "AKIDEXAMPLE",
        secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
    });
    assert_eq!(r.header_value("authorization"), Some(expected.as_str()));
    assert!(expected.starts_with(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260105/eu-west-1/ses/aws4_request, \
         SignedHeaders=content-type;host;x-amz-date, Signature="
    ));
    let b = json_body(r);
    assert_eq!(b["FromEmailAddress"], "noreply@example.com");
    assert_eq!(
        b["Destination"],
        json!({
            "ToAddresses": ["ada@example.com", "grace@example.com"],
            "CcAddresses": ["linus@example.com"],
            "BccAddresses": ["ken@example.com"],
        })
    );
    assert_eq!(b["ReplyToAddresses"], json!(["desk@example.com"]));
    let raw = String::from_utf8(
        B64.decode(b["Content"]["Raw"]["Data"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(raw.starts_with("Date: Mon, 05 Jan 2026 10:00:00 +0000\r\n"));
    assert!(raw.contains("From: \"Fleet desk\" <noreply@example.com>\r\n"));
    assert!(raw.contains(&format!("Message-ID: <{EVENT_ID}@trestap.email>\r\n")));
    assert!(raw.contains("Subject: =?UTF-8?B?"));
    assert!(raw.contains("multipart/alternative"));
    assert!(!raw.contains("ken@example.com"), "no Bcc header");
}

#[test]
fn a_retry_is_signed_with_its_own_time() {
    let h = harness(json!({
        "provider": "ses", "from": "noreply@example.com", "region": "eu-west-1",
        "access_key_id": "AK", "secret_access_key": "SK",
    }));
    h.respond(Response::new(503, "{\"message\":\"throttled\"}"));
    let e = h.deliver(send, full()).unwrap_err();
    assert!(matches!(e, HarnessError::Retry { after: None, .. }), "{e}");
    assert_eq!(e.reason(), "ses answered HTTP 503: throttled");
    h.advance(Duration::from_secs(600));
    h.deliver(send, full()).unwrap();
    let reqs = h.http_requests();
    assert_eq!(reqs[0].header_value("x-amz-date"), Some("20260105T100000Z"));
    assert_eq!(reqs[1].header_value("x-amz-date"), Some("20260105T101000Z"));
}

#[test]
fn http_statuses_map_to_retry_and_fail() {
    let h = harness(
        json!({"provider": "postmark", "from": "noreply@example.com", "api_key": "pm-token"}),
    );
    h.respond(Response::new(429, "{\"Message\":\"Rate limit\"}").with_header("Retry-After", "45"));
    let e = h.deliver(send, full()).unwrap_err();
    assert_eq!(
        e,
        HarnessError::Retry {
            after: Some(Duration::from_secs(45)),
            reason: "postmark answered HTTP 429: Rate limit".into()
        }
    );
    h.respond(Response::new(422, "{\"ErrorCode\":406,\"Message\":\"You tried to send to recipient(s) that have been marked as inactive.\"}"));
    let e = h.deliver(send, full()).unwrap_err();
    assert!(
        matches!(&e, HarnessError::Fail(m) if m.contains("HTTP 422") && m.contains("inactive")),
        "{e}"
    );
    h.respond(Response::new(401, "token pm-token is wrong"));
    let e = h.deliver(send, full()).unwrap_err();
    assert!(
        matches!(&e, HarnessError::Fail(m) if !m.contains("pm-token")),
        "{e}"
    );
    h.respond(Response::new(502, ""));
    let e = h.deliver(send, full()).unwrap_err();
    assert_eq!(
        e,
        HarnessError::Retry {
            after: None,
            reason: "postmark answered HTTP 502".into()
        }
    );
    h.on_http(|_| Err(HttpError::Timeout));
    let e = h.deliver(send, full()).unwrap_err();
    assert!(matches!(&e, HarnessError::Retry { .. }), "{e}");
}

#[test]
fn bad_settings_and_events_fail_without_a_request() {
    let h = harness(json!({"provider": "postmark", "from": "noreply@example.com"}));
    let e = h.deliver(send, full()).unwrap_err();
    assert_eq!(
        e,
        HarnessError::Fail("secrets.api_key is required for provider `postmark`".into())
    );
    let h = harness(json!({"provider": "postmark", "from": "noreply@example.com", "api_key": "k"}));
    let e = h
        .deliver(
            send,
            event(json!({"to": ["a@example.com"], "subject": "Hi\r\nBcc: eve@example.com", "text": "t"})),
        )
        .unwrap_err();
    assert!(
        matches!(&e, HarnessError::Fail(m) if m.contains("line breaks")),
        "{e}"
    );
    let e = h
        .deliver(
            send,
            event(json!({"to": ["a@example.com"], "subject": "Hi"})),
        )
        .unwrap_err();
    assert!(
        matches!(&e, HarnessError::Fail(m) if m.contains("`text`, `html`")),
        "{e}"
    );
    assert!(h.http_requests().is_empty());
}

/// The schema refuses what it can describe before the extension sees it.
#[test]
fn the_schema_checks_lists_and_lengths() {
    let h = harness(json!({"provider": "resend", "from": "noreply@example.com", "api_key": "k"}));
    let fifty_one: Vec<String> = (0..51).map(|i| format!("u{i}@example.com")).collect();
    assert!(matches!(
        h.deliver(
            send,
            event(json!({"to": fifty_one, "subject": "s", "text": "t"}))
        ),
        Err(HarnessError::Host(_))
    ));
    assert!(matches!(
        h.deliver(send, event(json!({"to": [], "subject": "s", "text": "t"}))),
        Err(HarnessError::Host(_))
    ));
    assert!(matches!(
        h.deliver(
            send,
            event(json!({"to": ["a@example.com"], "subject": "x".repeat(999), "text": "t"}))
        ),
        Err(HarnessError::Host(_))
    ));
}

#[test]
fn max_per_minute_asks_to_retry_next_minute() {
    let h = harness(
        json!({"provider": "resend", "from": "noreply@example.com", "api_key": "k", "max_per_minute": 1}),
    );
    h.deliver(send, full()).unwrap();
    let e = h.deliver(send, full()).unwrap_err();
    assert!(
        matches!(e, HarnessError::Retry { after: Some(d), .. } if d == Duration::from_secs(60)),
        "{e}"
    );
    assert_eq!(h.http_requests().len(), 1);
}

mod smtp {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use trestap::ext::smtp::{ErrorKind, Sent, SmtpError, Tls};

    fn smtp_settings() -> Value {
        json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com"})
    }

    #[test]
    fn the_harness_records_the_message_the_host_would_send() {
        let h = harness(smtp_settings());
        // A host pattern without a port allows 587 (STARTTLS) and 465.
        h.allow_hosts(&["smtp.example.com"]);
        h.deliver(send, full()).unwrap();
        let mails = h.smtp_messages();
        assert_eq!(mails.len(), 1, "one message per event");
        let (server, envelope, message) = &mails[0];
        assert_eq!(
            (server.host.as_str(), server.port),
            ("smtp.example.com", 587)
        );
        assert!(matches!(server.tls, Tls::Starttls));
        assert_eq!(server.username, None);
        assert_eq!(envelope.to.len(), 4);
        let m = String::from_utf8(message.clone()).unwrap();
        // The host's rules: CRLF only, no line over 998 bytes.
        assert!(!m.replace("\r\n", "").contains(['\r', '\n']), "{m}");
        assert!(m.split("\r\n").all(|l| l.len() <= 998));
        assert!(h.http_requests().is_empty());
    }

    #[test]
    fn the_host_refuses_servers_the_installation_does_not_allow() {
        let h = harness(smtp_settings());
        h.on_smtp(|_, _, _| panic!("a refused server is never handed on"));
        let e = h.deliver(send, full()).unwrap_err();
        assert!(
            matches!(&e, HarnessError::Fail(m) if m.contains("allowed hosts")),
            "{e}"
        );
        // Allowed on 587 only: another port is still refused.
        let h = harness(json!({
            "provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com",
            "port": 2525,
        }));
        h.allow_hosts(&["smtp.example.com"]);
        assert!(matches!(
            h.deliver(send, full()),
            Err(HarnessError::Fail(_))
        ));
        assert!(h.smtp_messages().is_empty());
        h.allow_hosts(&["smtp.example.com:2525"]);
        h.deliver(send, full()).unwrap();
        assert_eq!(h.smtp_messages().len(), 1);
    }

    #[test]
    fn a_long_body_line_is_sent_base64() {
        let h = harness(smtp_settings());
        h.allow_hosts(&["smtp.example.com"]);
        h.deliver(
            send,
            event(json!({"to": ["ada@example.com"], "subject": "x", "text": "a".repeat(5000)})),
        )
        .unwrap();
        let (_, _, message) = &h.smtp_messages()[0];
        let m = String::from_utf8(message.clone()).unwrap();
        assert!(m.contains("Content-Transfer-Encoding: base64"));
        assert!(m.split("\r\n").all(|l| l.len() <= 998));
    }

    #[test]
    fn sends_one_message_to_every_recipient() {
        let h = harness(json!({
            "provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com",
            "port": 465, "tls": "implicit", "username": "mailer", "password": "hunter2",
        }));
        h.allow_hosts(&["smtp.example.com:465"]);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        h.on_smtp(move |server, envelope, message| {
            s.borrow_mut()
                .push((server.clone(), envelope.clone(), message.to_vec()));
            Ok(Sent {
                code: 250,
                text: "2.0.0 queued".into(),
            })
        });
        h.deliver(send, full()).unwrap();
        let seen = seen.borrow();
        let (server, envelope, message) = &seen[0];
        assert_eq!(server.host, "smtp.example.com");
        assert_eq!(server.port, 465);
        assert!(matches!(server.tls, Tls::Implicit));
        assert_eq!(server.username.as_deref(), Some("mailer"));
        assert_eq!(server.password.as_deref(), Some("hunter2"));
        assert_eq!(envelope.from, "noreply@example.com");
        assert_eq!(
            envelope.to,
            [
                "ada@example.com",
                "grace@example.com",
                "linus@example.com",
                "ken@example.com"
            ]
        );
        let m = String::from_utf8(message.clone()).unwrap();
        assert!(m.contains(&format!("Message-ID: <{EVENT_ID}@trestap.email>\r\n")));
        assert!(!m.contains("ken@example.com"));
    }

    #[test]
    fn refusals_map_to_retry_and_fail() {
        let h = harness(
            json!({"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com"}),
        );
        h.allow_hosts(&["smtp.example.com:587"]);
        let answers = Rc::new(RefCell::new(vec![
            SmtpError {
                kind: ErrorKind::Rejected,
                code: Some(550),
                permanent: true,
                text: "no such user".into(),
            },
            SmtpError {
                kind: ErrorKind::Rejected,
                code: Some(451),
                permanent: false,
                text: "try later".into(),
            },
            SmtpError {
                kind: ErrorKind::Timeout,
                code: None,
                permanent: false,
                text: "deadline".into(),
            },
            SmtpError {
                kind: ErrorKind::ConnectionFailed,
                code: None,
                permanent: false,
                text: "refused".into(),
            },
        ]));
        let a = answers.clone();
        h.on_smtp(move |_, _, _| Err(a.borrow_mut().remove(0)));
        assert!(matches!(h.deliver(send, full()), Err(HarnessError::Fail(m)) if m.contains("550")));
        for _ in 0..3 {
            assert!(matches!(
                h.deliver(send, full()),
                Err(HarnessError::Retry { .. })
            ));
        }
    }
}
