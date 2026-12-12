//! `email`: the first-party output extension that sends one e-mail per
//! `email.send_requested` event, over SMTP or a provider's HTTP
//! API (Postmark, SendGrid, Mailgun, Resend, Amazon SES).
//!
//! The sender (`From`) always comes from the installation's settings,
//! never from the event. Settings and the event are checked on every call;
//! anything that cannot work answers `fail` (dead-lettered) with a reason
//! naming keys, never values or secrets. Temporary trouble (HTTP 408, 429,
//! 5xx, network failures, SMTP 4xx, timeouts) answers `retry`, honouring
//! `Retry-After`. See README.md.

pub mod address;
pub mod mime;
pub mod outcome;
pub mod providers;
pub mod rate;
pub mod request;
pub mod settings;
pub mod sigv4;
pub mod smtp;

use trestap::ext::{self, ExtError, Request, Response, http};

pub use request::{EVENT_TYPE, SendRequest};
pub use settings::{Config, Provider};

/// Send the message of one event, with the SMTP transport `smtp`.
pub fn send_with(req: &Request, smtp: &dyn smtp::Transport) -> Result<Response, ExtError> {
    let config = Config::from_settings(&req.settings()?)?;
    let event = req.require_event()?;
    if !event.is_a(EVENT_TYPE) {
        return Err(ExtError::never(format!(
            "the email extension sends `{EVENT_TYPE}` events only; check the subscription"
        )));
    }
    let mail = SendRequest::from_payload(&event.payload_json()?)?;
    mail.check_for(&config.provider)?;
    let now = ext::now()?;
    rate::admit(config.max_per_minute, now)?;

    let event_id = event.id();
    let message_id = mime::message_id(&event_id);
    let message = mime::build(&mime::Message {
        from: &config.from,
        from_name: mail.from_name.as_deref(),
        to: &mail.to,
        cc: &mail.cc,
        reply_to: mail.reply_to.as_deref(),
        subject: &mail.subject,
        text: mail.text.as_deref(),
        html: mail.html.as_deref(),
        message_id: &message_id,
        date_micros: now,
    });
    let secrets = config.provider.secrets();
    let out = providers::Outgoing {
        from: &config.from,
        req: &mail,
        event_id: &event_id,
        message: &message,
    };
    let request = match &config.provider {
        Provider::Smtp(server) => {
            smtp::outcome(
                smtp.send(server, &config.from, &mail.recipients(), &message),
                &secrets,
            )?;
            return Ok(Response::ack());
        }
        Provider::Postmark { api_key } => providers::postmark(&out, api_key),
        Provider::Sendgrid { api_key } => providers::sendgrid(&out, api_key),
        Provider::Mailgun {
            api_key,
            domain,
            region,
        } => providers::mailgun(&out, api_key, domain, *region),
        Provider::Resend { api_key } => providers::resend(&out, api_key),
        Provider::Ses {
            region,
            access_key_id,
            secret_access_key,
        } => providers::ses(&out, region, access_key_id, secret_access_key, now),
    };
    let name = config.provider.name();
    let resp = http::fetch(&request).map_err(|e| outcome::http_failure(name, e, &secrets))?;
    outcome::http_answer(name, &resp, &secrets, now)?;
    Ok(Response::ack())
}

/// The `output` function.
pub fn send(req: Request) -> Result<Response, ExtError> {
    send_with(&req, &smtp::Host)
}

trestap::extension!(output = send);
