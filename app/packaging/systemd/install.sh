#!/usr/bin/env bash
# Nookrel offline Linux VPS systemd installer & safe upgrade helper.
set -euo pipefail

BIN_SRC="${1:-./nookrel}"
UNIT_SRC="${2:-./nookrel.service}"

if [ "$(id -u)" -ne 0 ]; then
  echo "ERROR: must run as root" >&2
  exit 1
fi

if [ ! -f "$BIN_SRC" ]; then
  echo "ERROR: binary not found at $BIN_SRC" >&2
  exit 1
fi

if [ ! -f "$UNIT_SRC" ]; then
  echo "ERROR: systemd unit file not found at $UNIT_SRC" >&2
  exit 1
fi

# Validate candidate binary before replacing any installed binary
chmod 0755 "$BIN_SRC"
VERSION_OUT="$("$BIN_SRC" --version)"
echo "Validated binary: $VERSION_OUT"

gen_hex32() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -tx1 -N 32 /dev/urandom | tr -d ' \n'
  fi
}

# 1. Create dedicated non-privileged user
if ! id -u nookrel >/dev/null 2>&1; then
  useradd --system --no-create-home --shell /usr/sbin/nologin nookrel
fi

# 2. Back up existing binary (if present) and install new binary atomically
WAS_ACTIVE=0
if systemctl is-active --quiet nookrel.service 2>/dev/null; then
  WAS_ACTIVE=1
fi

if [ -f /usr/local/bin/nookrel ]; then
  cp -pf /usr/local/bin/nookrel /usr/local/bin/nookrel.bak
  echo "Backed up previous binary to /usr/local/bin/nookrel.bak"
fi
install -m 0755 "$BIN_SRC" /usr/local/bin/nookrel.new
mv -f /usr/local/bin/nookrel.new /usr/local/bin/nookrel

# 3. Create restricted directories (data, backups, secrets)
install -d -o nookrel -g nookrel -m 0750 /var/lib/nookrel/data
install -d -o nookrel -g nookrel -m 0750 /var/lib/nookrel/backups
install -d -o root -g nookrel -m 0750 /etc/nookrel

for key_file in /etc/nookrel/master.key /etc/nookrel/backup.key; do
  if [ ! -f "$key_file" ]; then
    umask 077
    gen_hex32 > "$key_file"
    echo "Created key file (0600): $key_file"
  fi
  chown nookrel:nookrel "$key_file"
  chmod 0600 "$key_file"
done

if [ ! -f /etc/nookrel/nookrel.env ]; then
  INIT_TOKEN="$(gen_hex32)"
  umask 077
  cat > /etc/nookrel/nookrel.env <<EOF
NOOKREL_LISTEN_ADDR=127.0.0.1:8080
NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080
NOOKREL_DATA_DIR=/var/lib/nookrel/data
NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups
NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key
NOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key
NOOKREL_ENV=production
NOOKREL_INSTANCE_ID=nookrel-prod
NOOKREL_ALLOW_FIRST_INIT=true
NOOKREL_OWNER_INIT_TOKEN=${INIT_TOKEN}
EOF
  chown root:nookrel /etc/nookrel/nookrel.env
  chmod 0640 /etc/nookrel/nookrel.env
else
  if ! grep -q '^NOOKREL_BACKUP_KEY_FILE=' /etc/nookrel/nookrel.env; then
    printf '\nNOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key\n' >> /etc/nookrel/nookrel.env
    echo "Configured NOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key in /etc/nookrel/nookrel.env"
  fi
  chown root:nookrel /etc/nookrel/nookrel.env
  chmod 0640 /etc/nookrel/nookrel.env
fi

# 4. Install and enable systemd unit (and restart cleanly on upgrade)
install -m 0644 "$UNIT_SRC" /etc/systemd/system/nookrel.service
systemctl daemon-reload
systemctl enable nookrel.service

if [ "$WAS_ACTIVE" -eq 1 ]; then
  echo "Restarting running nookrel.service..."
  systemctl restart nookrel.service
  echo "Upgrade complete. Rollback binary available at /usr/local/bin/nookrel.bak."
else
  echo "Installed nookrel successfully."
  echo "Review /etc/nookrel/nookrel.env and start with 'systemctl start nookrel'."
  echo "Back up /etc/nookrel/master.key and /etc/nookrel/backup.key offline in a secure location."
fi
