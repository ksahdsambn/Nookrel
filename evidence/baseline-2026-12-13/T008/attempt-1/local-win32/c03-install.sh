#!/usr/bin/env bash
# Nookrel offline Linux VPS systemd installer (T008).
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

# 1. Create dedicated non-privileged user
if ! id -u nookrel >/dev/null 2>&1; then
  useradd --system --no-create-home --shell /usr/sbin/nologin nookrel
fi

# 2. Install binary
install -m 0755 "$BIN_SRC" /usr/local/bin/nookrel

# 3. Create restricted directories (data, backups, secrets)
install -d -o nookrel -g nookrel -m 0750 /var/lib/nookrel/data
install -d -o nookrel -g nookrel -m 0750 /var/lib/nookrel/backups
install -d -o root -g nookrel -m 0750 /etc/nookrel

if [ ! -f /etc/nookrel/master.key ]; then
  od -An -tx1 -N 32 /dev/urandom | tr -d ' \n' > /etc/nookrel/master.key
  chown nookrel:nookrel /etc/nookrel/master.key
  chmod 0600 /etc/nookrel/master.key
fi

if [ ! -f /etc/nookrel/nookrel.env ]; then
  cat > /etc/nookrel/nookrel.env <<'EOF'
NOOKREL_LISTEN_ADDR=127.0.0.1:8080
NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080
NOOKREL_DATA_DIR=/var/lib/nookrel/data
NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups
NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key
NOOKREL_ENV=production
NOOKREL_INSTANCE_ID=nookrel-vps
NOOKREL_ALLOW_FIRST_INIT=true
EOF
  chown root:nookrel /etc/nookrel/nookrel.env
  chmod 0640 /etc/nookrel/nookrel.env
fi

# 4. Install and enable systemd unit
install -m 0644 "$UNIT_SRC" /etc/systemd/system/nookrel.service
systemctl daemon-reload
systemctl enable nookrel.service
echo "Installed nookrel successfully."
