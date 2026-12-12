# Publishing trestap:email

Signing happens on the machine that holds the publisher's key, never in
CI and never in Terraform: the key is not in any configuration, plan or
state. Terraform only registers the signed file.

## 1. Build and sign

From the repository root, with the `trestap` CLI of the target site:

```sh
cargo test                                   # the harness tests and samples
trestap extension test                       # the samples, as the CLI runs them
trestap extension publish \
  --key /path/to/trestap-publisher.key \
  --publisher trestap \
  --summary "Send e-mail over SMTP, Postmark, SendGrid, Mailgun, Resend or Amazon SES" \
  --category notification \
  --description-file README.md \
  --changelog "First version: SMTP, Postmark, SendGrid, Mailgun, Resend and Amazon SES." \
  --out terraform/publish/package.json
```

`--out` writes the registration body (manifest, component, signature,
public key, the brought `schemas/email.trestap`, listing text, changelog)
without registering it. The first registered version pins the key: every
later version must be signed with the same one.

Check before registering: the version in `trestap-extension.toml`,
`Cargo.toml` and `CHANGELOG.md` agree, and `Cargo.lock` is committed (the
component must be reproducible from the tagged commit).

## 2. Register

```sh
cd terraform/publish
terraform init
TF_VAR_tenant_id=<publisher home tenant> terraform apply
```

The version is then pending review; until it is approved it is
installable only in the publisher's home tenant
(`trestap extension status --publisher trestap`).

For a new version, add a new `trestap_extension_package` resource with the
new `version` (keep the old ones: destroying one does nothing on the
server, and versions are permanent) and write a new `package.json`.

Do not commit `package.json`.
