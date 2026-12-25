#!/usr/bin/env bash
# Generate local instance-unique secrets (master.key, backup.key) and .env
# before starting Nookrel with Docker Compose.
# Safe & idempotent: never overwrites existing key files or .env.
set -euo pipefail

TARGET_DIR="${1:-.}"
mkdir -p "$TARGET_DIR"

HOST_UID="$(id -u)"
HOST_GID="$(id -g)"
if [ "$HOST_UID" -eq 0 ]; then
  RUN_UID=1000
  RUN_GID=1000
else
  RUN_UID="$HOST_UID"
  RUN_GID="$HOST_GID"
fi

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
    echo "Created key file (0600): $path"
  fi
  chmod 0600 "$path"
  if [ "$HOST_UID" -eq 0 ]; then
    chown "${RUN_UID}:${RUN_GID}" "$path"
  fi
}

gen_key_file "$TARGET_DIR/master.key"
gen_key_file "$TARGET_DIR/backup.key"

ENV_FILE="$TARGET_DIR/.env"
if [ -f "$ENV_FILE" ]; then
  echo "Keeping existing env file: $ENV_FILE"
  if ! grep -q '^NOOKREL_UID=' "$ENV_FILE"; then
    printf '\nNOOKREL_UID=%s\nNOOKREL_GID=%s\n' "$RUN_UID" "$RUN_GID" >> "$ENV_FILE"
    echo "Appended NOOKREL_UID=${RUN_UID} and NOOKREL_GID=${RUN_GID} to $ENV_FILE"
  fi
else
  INIT_TOKEN="$(gen_hex32)"
  umask 077
  cat > "$ENV_FILE" <<EOF
NOOKREL_IMAGE=ghcr.io/ksahdsambn/nookrel:latest
NOOKREL_UID=${RUN_UID}
NOOKREL_GID=${RUN_GID}
NOOKREL_HOST_PORT=8080
NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080
NOOKREL_ENV=production
NOOKREL_INSTANCE_ID=nookrel-prod
NOOKREL_ALLOW_FIRST_INIT=true
NOOKREL_OWNER_INIT_TOKEN=${INIT_TOKEN}
EOF
  chmod 0600 "$ENV_FILE"
  echo "Created env file (0600, UID:GID=${RUN_UID}:${RUN_GID}): $ENV_FILE"
  echo ""
  echo "Next steps:"
  echo "  1. Edit $ENV_FILE to set NOOKREL_EXTERNAL_URL (e.g. https://nookrel.yourdomain.com)."
  echo "  2. Start Nookrel: docker compose up -d"
  echo "  3. Open your URL and create the first administrator using NOOKREL_OWNER_INIT_TOKEN from $ENV_FILE"
  echo "     (initialization is permanently sealed in SQLite once the first administrator is created;"
  echo "     you may clear NOOKREL_OWNER_INIT_TOKEN from $ENV_FILE afterward)."
  echo "  4. Back up master.key, backup.key, and your Admin Recovery Credential offline in a secure location"
  echo "     separate from your data and backup volumes."
fi
