# A tenant that installs the first-party extension `email` and sends its
# send requests through Postmark. Swap the settings and secrets for another
# provider (README.md, "Settings and secrets"); the SMTP variant is at the
# end.
#
#   terraform init
#   TF_VAR_tenant_id=... TF_VAR_postmark_server_token=... terraform apply
#
# Run it with a Terraform token holding schemas:manage,
# extensions:install and grants:manage.
#
# Secrets (`api_key`, `password`, `access_key_id`, `secret_access_key`)
# belong in `secrets_wo`, never in `settings`: settings are shown back and
# kept in the state, and the provider does not refuse them there yet.

terraform {
  required_providers {
    trestap = { source = "trestap.com/trestap/trestap" }
  }
}

variable "tenant_id" {
  type = string
}

variable "postmark_server_token" {
  type      = string
  sensitive = true
}

# Bump to send the secrets again (rotation).
variable "secrets_version" {
  type    = string
  default = "1"
}

# The event type the extension brings (a site schema). Installing would
# enable it too; declaring it keeps it in this configuration.
resource "trestap_enabled_schema" "send_requested" {
  tenant = var.tenant_id
  name   = "email.send_requested"
}

resource "trestap_extension" "email" {
  tenant  = var.tenant_id
  listing = "email"
  # version = "0.1.0"   # pin; absent: the newest the tenant may install

  settings = jsonencode({
    provider       = "postmark"
    from           = "noreply@fleet.example.com"
    max_per_minute = 120
  })

  # Write-only: never in the plan or state, never shown back.
  secrets_wo = {
    api_key = var.postmark_server_token
  }
  secrets_wo_version = var.secrets_version

  # The provider API hosts are in the manifest already. For SMTP, list the
  # server here: "smtp.example.com" allows ports 587 and 465,
  # "smtp.example.com:2525" another port (25 is always refused).
  allowed_hosts = []

  subscription {
    name        = "email-out"
    kind        = "output"
    event_types = [trestap_enabled_schema.send_requested.name]
  }

  depends_on = [trestap_enabled_schema.send_requested]
}

# The extension reads the whole request (every field).
resource "trestap_grant" "read_send_requested" {
  extension = trestap_extension.email.id
  access    = "read"
  schema    = trestap_enabled_schema.send_requested.name
}

# At-least-once delivery: keep the attempts modest; a dead letter is
# better than a storm of retries to the provider.
resource "trestap_delivery_policy" "email" {
  extension          = trestap_extension.email.id
  max_attempts       = 8
  initial_backoff_ms = 5000
  max_backoff_ms     = 900000
  dead_letter        = "queue"
}

# --- The same installation over SMTP ------------------------------------
#
#   settings = jsonencode({
#     provider = "smtp"
#     from     = "noreply@fleet.example.com"
#     host     = "smtp.example.com"
#     tls      = "starttls"          # port 587; "implicit" for 465
#     username = "mailer@fleet.example.com"
#   })
#   secrets_wo    = { password = var.smtp_password }
#   allowed_hosts = ["smtp.example.com"]
