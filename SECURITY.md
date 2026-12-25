# Security Policy

## Secret & Key Isolation Model

Nookrel is designed for zero-secret images and zero-secret repositories:

1. **Never bake secrets into Docker images or Git commits.** `Dockerfile` and `Dockerfile.source` contain no keys, tokens, or default passwords, and `.dockerignore` excludes `*.key`, `*.pem`, and `.env*` from the Docker build context.
2. **Instance root keys (`master.key`, `backup.key`)** are both required in `production` and `staging`. Each must be generated locally per deployment (`chmod 0600`), stored outside `NOOKREL_DATA_DIR` and `NOOKREL_BACKUP_DIR` at distinct paths, and mounted read-only (`:ro` / `/etc/nookrel/`). Keep an offline backup of both keys separate from your data and backup volumes.
3. **First-time initialization (`NOOKREL_OWNER_INIT_TOKEN`)** is permanently and atomically sealed in SQLite as soon as the root administrator is created. Clear `NOOKREL_OWNER_INIT_TOKEN` from `.env` / `nookrel.env` and set `NOOKREL_ALLOW_FIRST_INIT=false` after setup so an unmounted empty volume can never auto-initialize.
4. **Integration credentials** (AI model API keys, SMTP mail server credentials, external Agent tokens, third-party OAuth tokens) are configured through the authenticated Web System Settings UI after deployment and envelope-encrypted at rest using the instance's `master.key`.

## Incident Response & Key Rotation

For key rotation, credential compromise response, offline administrator recovery, and isolated disaster recovery procedures, see:
- [app/docs/delivery/02-deployment-and-operations.md](app/docs/delivery/02-deployment-and-operations.md)
- [app/docs/delivery/06-monitoring-and-fault-runbook.md](app/docs/delivery/06-monitoring-and-fault-runbook.md)

## Reporting a Vulnerability

Please **do not** open public GitHub issues for undisclosed security vulnerabilities. Instead, use GitHub Private Vulnerability Reporting (Security Advisories) in this repository and include reproduction steps, affected version/commit, and impact assessment.
