# email

The first-party output extension of [Trestap](https://trestap.com): every
`email.send_requested` event becomes one e-mail, sent over your own SMTP
server or through a provider's API:

| `provider` | Sends with |
|---|---|
| `smtp` | Your SMTP server, always over TLS (STARTTLS or implicit TLS) |
| `postmark` | Postmark `POST /email` |
| `sendgrid` | SendGrid v3 `POST /v3/mail/send` |
| `mailgun` | Mailgun `POST /v3/<domain>/messages` (US or EU region) |
| `resend` | Resend `POST /emails` (the event ID is the `Idempotency-Key`) |
| `ses` | Amazon SES v2 `SendEmail` (raw MIME, signed with AWS Signature Version 4) |

The sender address is always the installation's `from` setting. An event
cannot choose it, only the display name (`from_name`).

## The event

`email.send_requested`, a site schema brought by the extension (with its
parent `email`) and enabled when you install it:

| Field | Type | Rules |
|---|---|---|
| `to` | list of strings | Required, 1 to 50 addresses |
| `cc` | list of strings, optional | Up to 50 |
| `bcc` | list of strings, optional | Up to 50. Never written into the message headers |
| `reply_to` | string, optional | One address |
| `subject` | string | Required. At most 998 characters, no line breaks or control characters |
| `text` | string, optional | Plain-text body |
| `html` | string, optional | HTML body. Give `text`, `html` or both. Together at most 1 MiB |
| `from_name` | string, optional | Sender display name, at most 200 characters, no line breaks |

The extension checks more than the schema can describe:

- Addresses are plain ASCII `local@domain.tld` with no display names, quotes,
  comments or IP literals. Internationalised addresses are refused.
- A recipient named twice (in any case) is kept once, in the most visible
  field it appears in.
- A message has at most 100 recipients in total (50 with Amazon SES).

```sh
trestap event send email.send_requested --payload '{
  "to": ["ada@example.com"],
  "subject": "Your parcel is on its way",
  "text": "Hello Ada,\n\nyour parcel left the depot.",
  "html": "<p>Hello Ada,</p><p>your parcel left the depot.</p>",
  "from_name": "Fleet desk"
}'
```

The message has `Message-ID: <event id>@trestap.email` and a `Date` taken
from the time of the attempt. Text and HTML together are sent as
`multipart/alternative`. Non-ASCII subjects and names are RFC 2047 encoded
words, and bodies are UTF-8 (7bit when plain ASCII, otherwise base64).

## Settings and secrets
## Settings and secrets

Readable settings go in `settings`. Secrets go in the installation's
write-only secrets (`--secrets-file`, Terraform `secrets_wo`), which are
never shown back. The extension sees both merged into one object, and checks
them on every call. A problem fails the delivery with a message that names
the key and never shows its value.

**`api_key`, `password`, `access_key_id` and `secret_access_key` must go in
the secrets, never in `settings`.** Settings are shown back to members and
kept in Terraform state. Neither the extension (it sees one merged object)
nor the Terraform provider refuses a secret placed in `settings` yet, so
nothing stops the mistake: check your configuration.
| Key | Kind | Providers | Notes |
|---|---|---|---|
| `provider` | setting | all | `smtp`, `postmark`, `sendgrid`, `mailgun`, `resend` or `ses` |
| `from` | setting | all | Required. The sender address (`From`, and the SMTP envelope sender) |
| `max_per_minute` | setting | all | Optional, 1 to 100000. See "Rate" below |
| `host` | setting | smtp | Required. Host name only (no scheme, no port) |
| `port` | setting | smtp | Default 587 (`starttls`) or 465 (`implicit`). Port 25 is refused (by the extension and by the host) |
| `tls` | setting | smtp | `starttls` (default) or `implicit`. There is no plain-text mode |
| `username` | setting | smtp | Optional. If set, `password` is required too |
| `password` | **secret** | smtp | Needed with `username` |
| `api_key` | **secret** | postmark, sendgrid, mailgun, resend | Postmark server token, SendGrid API key, Mailgun private API key, Resend API key |
| `domain` | setting | mailgun | Required. Your Mailgun sending domain |
| `region` | setting | mailgun, ses | Mailgun `us` (default) or `eu`. SES: required, an AWS region such as `eu-west-1` |
| `access_key_id` | **secret** | ses | IAM access key with `ses:SendRawEmail` (and `ses:SendEmail`) |
| `secret_access_key` | **secret** | ses | |

A key that the chosen provider does not use is refused, as is any unknown
key.

## Tenant setup per provider

1. Install (`trestap extension install email`, or the Terraform example in
   `terraform/example-tenant/`). The install plan enables
   `email.send_requested`.
2. Grant it **read** on `email.send_requested` (all fields).
   That is the only grant it needs. It emits nothing, writes nothing and
   searches nothing.
3. Subscribe it (kind `output`) to `email.send_requested`.
4. Set the settings and secrets for your provider:

- **SMTP.** Use the submission port of your mail server or relay. Add the
  server to the installation's allowed hosts (Terraform `allowed_hosts`,
  `--allowed-host`): `smtp.example.com` allows ports 587 (STARTTLS) and 465
  (implicit TLS); for any other port list `smtp.example.com:2525`. Port 25
  is always refused. The host connects only to allowed hosts and public
  addresses, always with TLS, and checks the certificate against `host`.
  ```json
  {"provider": "smtp", "from": "noreply@example.com", "host": "smtp.example.com", "port": 587, "tls": "starttls", "username": "mailer@example.com"}
  ```
  Secrets: `{"password": "..."}`
- **Postmark.** Verify the sender signature or domain, then use a server
  API token. Messages go to the `outbound` stream.
  `{"provider": "postmark", "from": "noreply@example.com"}`. Secrets: `{"api_key": "<server token>"}`
- **SendGrid.** Authenticate the sender domain, then create an API key with
  Mail Send permission.
  `{"provider": "sendgrid", "from": "noreply@example.com"}`. Secrets: `{"api_key": "SG...."}`
- **Mailgun.** Verify the sending domain in the region your account lives
  in. `from` should be at that domain.
  `{"provider": "mailgun", "from": "noreply@mg.example.com", "domain": "mg.example.com", "region": "eu"}`. Secrets: `{"api_key": "<private API key>"}`
- **Resend.** Verify the domain, then create an API key with sending access.
  `{"provider": "resend", "from": "noreply@example.com"}`. Secrets: `{"api_key": "re_..."}`
- **Amazon SES.** Verify the identity (domain or address) in the region and
  leave the sandbox for unrestricted recipients. Create an IAM user or role
  key allowed `ses:SendRawEmail`.
  `{"provider": "ses", "from": "noreply@example.com", "region": "eu-west-1"}`. Secrets: `{"access_key_id": "AKIA...", "secret_access_key": "..."}`

The provider API hosts (including the SES regional endpoints
`email.<region>.amazonaws.com`) are in the manifest. You only list hosts for
SMTP, or for an SES region added after this version.

## Outcomes

| What happened | Outcome |
|---|---|
| Provider answered 2xx, or the SMTP server accepted the message | `ack` |
| HTTP 408, 429 or 5xx | `retry`, after `Retry-After` when given (seconds or an HTTP date, at most 1 hour) |
| Network failure or timeout (HTTP or SMTP), SMTP connection or TLS failure | `retry` |
| SMTP temporary refusal (4xx) | `retry` |
| SMTP permanent refusal (5xx) | `fail`, with the server's reply |
| HTTP 4xx other than 408 and 429 (for example a bad key or an unverified sender) | `fail`, with the provider's error text |
| Invalid settings or event, host not allowed | `fail`, nothing sent |

Failed deliveries go to the delivery policy's dead letters. Retries follow
the policy (`trestap_delivery_policy`). Error texts are cut short and any
secret is scrubbed from them.

## At least once: duplicates

Trestap delivers events at least once. If a provider accepts a message but
the answer is lost, the event is delivered again and **the e-mail may be
sent twice**. This happens when:

- the call times out after the provider or SMTP server took the message
  but before its answer arrived (an **ambiguous timeout**: the extension
  cannot tell "not sent" from "sent, answer lost", so it answers `retry`);
- the connection drops after the SMTP server's final `250`, or after an
  HTTP provider's 2xx was sent but not received;
- the runner or `trestapd` stops after the send but before the
  acknowledgement is stored.

What limits it:

- **Resend** uses the event ID as its `Idempotency-Key`, so Resend sends a
  repeated request within its 24-hour idempotency window only once.
- Every provider gets the same `Message-ID` (`<event id>@trestap.email`)
  each time, where the provider keeps it (SMTP, Mailgun, Postmark,
  SendGrid). Many mail clients then show duplicates as one message. Amazon
  SES replaces the `Message-ID` with its own.
- Postmark, SendGrid and Mailgun get the event ID as metadata
  (`trestap_event_id`), so duplicates can be found in their logs.

SMTP has no idempotency at all. If a duplicate e-mail is unacceptable, use
Resend, or keep `max_attempts` low and watch the dead letters.

## Rate (per instance)

`max_per_minute` is **per sandbox instance, not per installation**. Each
instance counts the messages it starts in one wall-clock minute and answers
`retry` (after the start of the next minute) for those over the cap.
Instances share no state, and an installation runs up to `concurrency`
instances (default 4), possibly on several runners, so the installation as
a whole may send up to `concurrency × max_per_minute` per minute, and a
restarted instance starts counting from zero. For an exact cap, set the
installation's `concurrency` to 1, or use the platform's function limits
(`trestap_function_limits` with `limits = { output = { per_sec = 1, burst = 1 } }`),
which hold for the whole installation.

## Grants and capabilities

The install plan shows:

- **read** `email.send_requested` (required).
- **hosts:** the provider APIs listed in `trestap-extension.toml`, plus the
  hosts you choose (`*`).
- **wall clock** (for the `Date` header and SigV4).
- **SMTP** (the host's SMTP import).

The host's SMTP rules, which the extension stays within: TLS always, port 25
refused, at most 10 messages per call (the extension sends one), at most
100 recipients, CRLF line endings only, no line over 998 bytes (long body
lines are sent base64), at most 10 MiB per message.

## Terraform

`terraform/example-tenant/main.tf` installs the extension with Postmark:
`trestap_enabled_schema`, `trestap_extension` (settings, write-only
secrets, allowed hosts, a `subscription` block), `trestap_grant` and
`trestap_delivery_policy`. The SMTP variant is in its comments.

```hcl
resource "trestap_extension" "email" {
  tenant   = var.tenant_id
  listing  = "email"
  settings = jsonencode({ provider = "postmark", from = "noreply@fleet.example.com" })
  secrets_wo         = { api_key = var.postmark_server_token }  # never in settings
  secrets_wo_version = "1"
  subscription {
    name        = "email-out"
    kind        = "output"
    event_types = ["email.send_requested"]
  }
}

resource "trestap_grant" "read" {
  extension = trestap_extension.email.id
  access    = "read"
  schema    = "email.send_requested"
}
```

## Publishing

`email` is first party: it has no publisher prefix, so only a login session
holding the site role `catalogue:manage` registers it, in the tenant that
owns the first-party extensions, and someone holding `extensions:review`
approves it. `terraform/publish/README.md` has the steps (sign, register
with `trestap_extension_package` or `trestap extension publish`, approve).

## Development

```sh
cargo test                                   # unit, harness and sample tests
cargo clippy --all-targets -- -D warnings
cargo build --release --target wasm32-wasip2
trestap extension test                       # the samples/*.json, as the CLI runs them
```

The SDK (`trestap`) is a git dependency on the platform repository at a fixed
commit. `Cargo.lock` is committed, so a published version builds from exactly
the tagged source. Bump `rev` on purpose. The SMTP harness
(`Harness::on_smtp`, `Harness::smtp_messages`, samples with `"smtp"` canned
replies) runs the host's SMTP checks before a message reaches the test.

`terraform validate` with a provider built from the platform repository:

```sh
(cd ../terraform-provider-trestap && CGO_ENABLED=0 go build -trimpath \
  -o ../email/.tf-mirror/trestap.com/trestap/trestap/0.1.0/linux_amd64/terraform-provider-trestap_v0.1.0 .)
cat > .tf-mirror/terraformrc <<EOF
provider_installation {
  filesystem_mirror {
    path    = "$PWD/.tf-mirror"
    include = ["trestap.com/trestap/trestap"]
  }
  direct { exclude = ["trestap.com/trestap/trestap"] }
}
EOF
for d in terraform/publish terraform/example-tenant; do
  TF_CLI_CONFIG_FILE=$PWD/.tf-mirror/terraformrc terraform -chdir=$d init -backend=false
  TF_CLI_CONFIG_FILE=$PWD/.tf-mirror/terraformrc terraform -chdir=$d validate
done
```
