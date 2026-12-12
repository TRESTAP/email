# Changelog

## 0.1.0 (unreleased)

- First version of the first-party (site) extension `email`. Brings the site
  schemas `email` and `email.send_requested`, and sends each
  `email.send_requested` event over SMTP (host import, TLS only), Postmark,
  SendGrid v3, Mailgun (US/EU), Resend (idempotent by event ID) and Amazon
  SES v2 (SigV4, raw MIME).
- RFC 5322 messages: `multipart/alternative` for text and HTML, RFC 2047
  encoded subjects and names, `Message-ID: <event id>@trestap.email`, `Date`
  from the wall clock, CRLF only, no line over 998 bytes. Headers cannot be
  injected.
- Retries HTTP 408/429/5xx (honouring `Retry-After`), network failures,
  timeouts and SMTP 4xx. Fails SMTP 5xx and other HTTP 4xx with the
  provider's text, never a secret.
- `max_per_minute` cap per sandbox instance.
