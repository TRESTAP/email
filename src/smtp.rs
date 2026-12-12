//! The SMTP provider: one message through the host's
//! `trestap:extension/smtp` import (`trestap::ext::smtp::send`), which
//! connects only to allowed hosts, always over TLS.
//!
//! The SDK call sits behind the [`Transport`] trait and the cargo feature
//! `smtp`, so the outcome mapping is tested with any SDK and the import is
//! linked only when the SDK has it.

use trestap::ext::ExtError;

use crate::outcome::clean;
use crate::settings::{SmtpServer, Tls};

/// Why the host could not send a message (mirrors the SDK's
/// `smtp::ErrorKind`, plus [`ErrorKind::Unavailable`] for builds without
/// the import).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// No `smtp = true`, a host or port not allowed, a private address, or
    /// TLS turned off.
    NotAllowed,
    /// An address, the message or the recipient count is invalid.
    Invalid,
    /// No connection, or TLS or the protocol failed.
    ConnectionFailed,
    /// The server refused the message.
    Rejected,
    /// No answer before the call's deadline.
    Timeout,
    /// This build was made without the `smtp` feature.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: ErrorKind,
    /// The server's reply code, for `Rejected`.
    pub code: Option<u16>,
    /// For `Rejected`: a 5xx reply (do not retry as is).
    pub permanent: bool,
    pub text: String,
}

/// The server's answer after `DATA`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub code: u16,
    pub text: String,
}

/// Sends one message to every envelope recipient.
pub trait Transport {
    fn send(
        &self,
        server: &SmtpServer,
        from: &str,
        to: &[String],
        message: &[u8],
    ) -> Result<Sent, Failure>;
}

/// The host's SMTP import.
pub struct Host;

#[cfg(feature = "smtp")]
impl Transport for Host {
    fn send(
        &self,
        server: &SmtpServer,
        from: &str,
        to: &[String],
        message: &[u8],
    ) -> Result<Sent, Failure> {
        use trestap::ext::smtp as sdk;
        let s = sdk::Server {
            host: server.host.clone(),
            port: server.port,
            tls: match server.tls {
                Tls::Starttls => sdk::Tls::Starttls,
                Tls::Implicit => sdk::Tls::Implicit,
            },
            username: server.username.clone(),
            password: server.password.clone(),
        };
        let env = sdk::Envelope {
            from: from.to_owned(),
            to: to.to_vec(),
        };
        sdk::send(&s, &env, message)
            .map(|ok| Sent {
                code: ok.code,
                text: ok.text,
            })
            .map_err(|e| Failure {
                kind: match e.kind {
                    sdk::ErrorKind::NotAllowed => ErrorKind::NotAllowed,
                    sdk::ErrorKind::Invalid => ErrorKind::Invalid,
                    sdk::ErrorKind::ConnectionFailed => ErrorKind::ConnectionFailed,
                    sdk::ErrorKind::Rejected => ErrorKind::Rejected,
                    sdk::ErrorKind::Timeout => ErrorKind::Timeout,
                },
                code: e.code,
                permanent: e.permanent,
                text: e.text,
            })
    }
}

#[cfg(not(feature = "smtp"))]
impl Transport for Host {
    fn send(&self, server: &SmtpServer, _: &str, _: &[String], _: &[u8]) -> Result<Sent, Failure> {
        let _ = (
            &server.host,
            server.port,
            matches!(server.tls, Tls::Implicit),
        );
        Err(Failure {
            kind: ErrorKind::Unavailable,
            code: None,
            permanent: true,
            text: "this build of trestap:email has no SMTP support".into(),
        })
    }
}

/// The outcome of a send: `Ok` once the server took the message; a
/// temporary refusal (4xx), a timeout or a failed connection retries; a
/// permanent refusal (5xx), an invalid message or a refused host fails.
pub fn outcome(r: Result<Sent, Failure>, secrets: &[&str]) -> Result<Sent, ExtError> {
    let f = match r {
        Ok(s) => return Ok(s),
        Err(f) => f,
    };
    let text = clean(&f.text, secrets);
    let code = f.code.map(|c| format!(" {c}")).unwrap_or_default();
    Err(match f.kind {
        ErrorKind::Rejected if f.permanent => {
            ExtError::never(format!("the SMTP server refused the message{code}: {text}"))
        }
        ErrorKind::Rejected => ExtError::new(format!(
            "the SMTP server refused the message for now{code}: {text}"
        )),
        ErrorKind::Timeout => ExtError::new(format!("SMTP timed out: {text}")),
        ErrorKind::ConnectionFailed => ExtError::new(format!("SMTP connection failed: {text}")),
        ErrorKind::NotAllowed => ExtError::never(format!(
            "SMTP not allowed: {text} (the server's host:port must be in the installation's \
             allowed hosts)"
        )),
        ErrorKind::Invalid => {
            ExtError::never(format!("SMTP refused the message as invalid: {text}"))
        }
        ErrorKind::Unavailable => ExtError::never(text),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use trestap::ext::Retry;

    fn fail(
        kind: ErrorKind,
        code: Option<u16>,
        permanent: bool,
        text: &str,
    ) -> Result<Sent, Failure> {
        Err(Failure {
            kind,
            code,
            permanent,
            text: text.into(),
        })
    }

    #[test]
    fn outcomes() {
        let ok = Sent {
            code: 250,
            text: "queued".into(),
        };
        assert_eq!(outcome(Ok(ok.clone()), &[]).unwrap(), ok);
        let e = outcome(
            fail(ErrorKind::Rejected, Some(550), true, "5.1.1 no such user"),
            &[],
        )
        .unwrap_err();
        assert_eq!(e.retry, Retry::Never);
        assert_eq!(
            e.message,
            "the SMTP server refused the message 550: 5.1.1 no such user"
        );
        let e = outcome(
            fail(ErrorKind::Rejected, Some(451), false, "greylisted"),
            &[],
        )
        .unwrap_err();
        assert_eq!(e.retry, Retry::Policy);
        for k in [ErrorKind::Timeout, ErrorKind::ConnectionFailed] {
            assert_eq!(
                outcome(fail(k, None, false, "x"), &[]).unwrap_err().retry,
                Retry::Policy
            );
        }
        for k in [
            ErrorKind::NotAllowed,
            ErrorKind::Invalid,
            ErrorKind::Unavailable,
        ] {
            assert_eq!(
                outcome(fail(k, None, false, "x"), &[]).unwrap_err().retry,
                Retry::Never
            );
        }
        let e = outcome(
            fail(
                ErrorKind::Rejected,
                Some(535),
                true,
                "auth failed for hunter2-pass\r\n",
            ),
            &["hunter2-pass"],
        )
        .unwrap_err();
        assert!(!e.message.contains("hunter2"), "{}", e.message);
    }

    #[cfg(not(feature = "smtp"))]
    #[test]
    fn without_the_feature_smtp_fails_clearly() {
        let s = SmtpServer {
            host: "smtp.example.com".into(),
            port: 587,
            tls: Tls::Starttls,
            username: None,
            password: None,
        };
        let e = outcome(Host.send(&s, "a@example.com", &[], b""), &[]).unwrap_err();
        assert_eq!(e.retry, Retry::Never);
        assert!(e.message.contains("no SMTP support"));
    }
}
