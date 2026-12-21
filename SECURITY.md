# Security Policy

## Secret & Key Isolation Model

Nookrel is designed for zero-secret images and zero-secret repositories:

1. **Never bake secrets into Docker images or Git commits.** `Dockerfile` and `Dockerfile.source` contain no keys, tokens, or default passwords.
2. **Instance root keys (`master.key`, `backup.key`)** must be generated locally per deployment (`chmod 0600`) and mounted read-only (`:ro` / `/etc/nookrel/`). Keep an offline backup of both keys separate from your data and backup volumes.
3. **One-time initialization (`NOOKREL_OWNER_INIT_TOKEN`)** must be disabled immediately after creating the first administrator (`NOOKREL_ALLOW_FIRST_INIT=false`).
4. **Integration credentials** (AI model API keys, SMTP passwords, external Agent tokens, third-party OAuth tokens) are configured through the authenticated Web UI after deployment and envelope-encrypted at rest using the instance's `master.key`.

## Incident Response & Key Rotation

For key rotation, credential compromise response, offline administrator recovery, and isolated disaster recovery procedures, see:
- [app/docs/delivery/02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md)
- [app/docs/delivery/06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)

## Reporting a Vulnerability

Please **do not** open public GitHub issues for undisclosed security vulnerabilities. Instead, use GitHub Private Vulnerability Reporting (Security Advisories) in this repository and include reproduction steps, affected version/commit, and impact assessment.
