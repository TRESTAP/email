# Registers a signed trestap:email version for the `trestap` publisher
# organisation (README.md in this directory: how package.json is made and
# signed). Run with a token of the publisher's home tenant that may
# publish for the publisher (listing:submit) and manage schemas (the
# package brings schemas/email.trestap).
#
# Each version is its own resource: registered versions never change, and
# a new package with the same version is refused.

terraform {
  required_providers {
    trestap = { source = "trestap.com/trestap/trestap" }
  }
}

variable "tenant_id" {
  description = "The publisher's home tenant."
  type        = string
}

variable "package_file" {
  description = "The signed package written by `trestap extension publish --out`."
  type        = string
  default     = "package.json"
}

resource "trestap_extension_package" "email_0_1_0" {
  tenant       = var.tenant_id
  publisher    = "trestap"
  package_file = var.package_file
  # Pinned: a package of another name or version fails the plan.
  name    = "trestap:email"
  version = "0.1.0"
}

output "review_status" {
  value = trestap_extension_package.email_0_1_0.review_status
}

output "content_hash" {
  value = trestap_extension_package.email_0_1_0.content_hash
}
