# Publishing `email` (first party)

`email` is a first-party (site) extension: its name has no publisher
prefix, it brings the site schemas `email` and `email.send_requested`, and
the marketplace shows it with the `first_party` badge. It is registered in
the tenant that owns the first-party extensions (**Trestap** on
production) by a login session holding the site role `catalogue:manage`,
signed with the first-party signing key, and approved by someone holding
`extensions:review`. On production that is the release account
(`release@trestap.com`, both roles) and `/etc/trestap/firstparty-signing.key`
(docs/DEPLOY.md, "First-party catalogue and the release account").

Signing happens on the machine that holds the key, never in CI and never in
Terraform: the key is not in any configuration, plan or state. Terraform
only registers the signed file.

## 1. Build and sign

From the repository root, with the `trestap` CLI of the target site:

```sh
cargo test                                   # the harness tests and samples
trestap extension test                       # the samples, as the CLI runs them
trestap extension publish \
  --key /path/to/firstparty-signing.key \
  --summary "Send e-mail over SMTP, Postmark, SendGrid, Mailgun, Resend or Amazon SES" \
  --category notification \
  --description-file README.md \
  --changelog "First version: SMTP, Postmark, SendGrid, Mailgun, Resend and Amazon SES." \
  --out terraform/publish/package.json
```

No `--publisher`: a first-party version is registered in a tenant
(`POST /v1/tenants/{t}/extensions`), not submitted to a publisher.
`--out` writes the registration body (manifest, component, signature,
public key, the brought `schemas/email.trestap`, listing text, changelog)
without registering it. The first registered version pins the key: every
later version must be signed with the same one.

Check before registering: the version in `trestap-extension.toml`,
`Cargo.toml` and `CHANGELOG.md` agree, and `Cargo.lock` is committed (the
component must be reproducible from the tagged commit).

## 2. Register

Either with Terraform, using the release account's **login session** token
(an API token is refused: first-party names need a session):

```sh
export TRESTAP_TOKEN=$(curl -sf -H 'Content-Type: application/json' \
  -d '{"email": "release@trestap.com", "password": "..."}' \
  "$TRESTAP_SERVER/v1/auth/login" | jq -r .token)
cd terraform/publish
terraform init
TF_VAR_tenant_id=<Trestap tenant ID> terraform apply
```

or without Terraform, logged in as the release account with the Trestap
tenant selected (drop `--out`):

```sh
trestap tenant use Trestap
trestap extension publish --key /path/to/firstparty-signing.key \
  --summary "..." --category notification --description-file README.md \
  --changelog "..." --yes
```

## 3. Review

The version is `pending` (the brought schemas stay hidden from other
tenants) until it is approved. Terraform has no resource for this and the
CLI has no review command: approve it in the dashboard's review queue, or
with the API, as the release account (`extensions:review`):

```sh
curl -sf -X POST -H "Authorization: Bearer $TRESTAP_TOKEN" -H 'Content-Type: application/json' \
  -d '{"status": "approved", "reason": "first-party"}' \
  "$TRESTAP_SERVER/v1/catalogue/extensions/email/versions/0.1.0/review"
```

Then every tenant can find it (`trestap extension search email`) and
install it (`terraform/example-tenant/`).

For a new version, add a new `trestap_extension_package` resource with the
new `version` (keep the old ones: destroying one does nothing on the
server, and versions are permanent) and write a new `package.json`.

Do not commit `package.json`.
