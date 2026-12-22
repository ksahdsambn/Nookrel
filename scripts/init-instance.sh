#!/usr/bin/env bash
# Generate local instance-unique secrets (master.key, backup.key) and .env
# before starting Nookrel with Docker Compose.
# Safe & idempotent: never overwrites existing key files or .env.
set -euo pipefail

TARGET_DIR="${1:-.}"
mkdir -p "$TARGET_DIR"

gen_hex32() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -tx1 -N 32 /dev/urandom | tr -d ' \n'
  fi
}

gen_key_file() {
  local path="$1"
  if [ -d "$path" ]; then
    echo "ERROR: $path is a directory (likely created by running docker compose before init-instance.sh)." >&2
    echo "Remove the empty directory with 'rmdir \"$path\"' and re-run this script." >&2
    exit 1
  fi
  if [ -f "$path" ]; then
    echo "Keeping existing key file: $path"
  else
    umask 077
    gen_hex32 > "$path"
    chmod 0600 "$path"
    echo "Created key file (0600): $path"
  fi
}

gen_key_file "$TARGET_DIR/master.key"
gen_key_file "$TARGET_DIR/backup.key"

ENV_FILE="$TARGET_DIR/.env"
if [ -f "$ENV_FILE" ]; then
  echo "Keeping existing env file: $ENV_FILE"
else
  INIT_TOKEN="$(gen_hex32)"
  umask 077
  cat > "$ENV_FILE" <<EOF
NOOKREL_IMAGE=ghcr.io/ksahdsambn/nookrel:latest
NOOKREL_HOST_PORT=8080
NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080
NOOKREL_ENV=production
NOOKREL_INSTANCE_ID=nookrel-prod
NOOKREL_ALLOW_FIRST_INIT=true
NOOKREL_OWNER_INIT_TOKEN=${INIT_TOKEN}
EOF
  chmod 0600 "$ENV_FILE"
  echo "Created env file (0600): $ENV_FILE"
  echo ""
  echo "Next steps:"
  echo "  1. Edit $ENV_FILE to set NOOKREL_EXTERNAL_URL (e.g. https://nookrel.yourdomain.com)."
  echo "  2. Start Nookrel: docker compose up -d"
  echo "  3. Complete first-admin setup in the browser using NOOKREL_OWNER_INIT_TOKEN from $ENV_FILE."
  echo "  4. Set NOOKREL_ALLOW_FIRST_INIT=false and clear NOOKREL_OWNER_INIT_TOKEN, then run: docker compose up -d"
  echo "  5. Back up master.key and backup.key offline in a secure location separate from your data volume."
fi
