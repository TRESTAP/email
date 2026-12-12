# Registers a signed version of the first-party (site) extension `email`
# in the tenant that owns the first-party extensions (README.md in this
# directory: how package.json is made and signed, and the review step,
# which Terraform cannot do).
#
# `email` has no publisher prefix, so the server registers it only for a
# LOGIN SESSION holding the site role `catalogue:manage` (the release
# account, docs/DEPLOY.md "First-party catalogue and the release account"):
# give the provider that session token (TRESTAP_TOKEN). A tenant API token
# (`trestap_t_...`) is refused at apply with 403 ("extension names without
# a publisher prefix are first-party ..."), and a publisher token cannot be
# used: the publisher name `trestap` is reserved.
#
# Each version is its own resource: registered versions never change, and
# a new package with the same version is refused.

terraform {
  required_providers {
    trestap = { source = "trestap.com/trestap/trestap" }
  }
}

variable "tenant_id" {
  description = "The tenant that owns the first-party extensions (\"Trestap\" on production)."
  type        = string
}

variable "package_file" {
  description = "The signed package written by `trestap extension publish --out` (no --publisher)."
  type        = string
  default     = "package.json"
}

resource "trestap_extension_package" "email_0_1_0" {
  tenant       = var.tenant_id
  package_file = var.package_file
  # Pinned: a package of another name or version fails the plan.
  name    = "email"
  version = "0.1.0"
}

output "review_status" {
  description = "`pending` until a reviewer (site role `extensions:review`) approves it."
  value       = trestap_extension_package.email_0_1_0.review_status
}

output "visibility" {
  value = trestap_extension_package.email_0_1_0.visibility
}

output "content_hash" {
  value = trestap_extension_package.email_0_1_0.content_hash
}
