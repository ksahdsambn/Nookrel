echo "== identity"; id; hostname
echo "== system"; uname -srm; . /etc/os-release 2>/dev/null && echo "$PRETTY_NAME"
echo "== cpu"; nproc; getconf _NPROCESSS_ONLN; lscpu 2>/dev/null | grep -E '^(Architecture|CPU\(s\)|Model name|Thread\(s\) per core|Core\(s\) per socket|Socket\(s\))'
echo "== memory"; free -m
echo "== swap"; swapon --show 2>/dev/null || echo "(none)"
echo "== disk"; df -hT / "$HOME" 2>/dev/null; lsblk -o NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT 2>/dev/null | head -30
echo "== uptime"; uptime
echo "== home"; echo "home=$HOME"; test -w "$HOME" && echo "home_writable=yes" || echo "home_writable=no"; echo "shell=$SHELL"
echo "== tools"; for t in rustup cargo rustc rustfmt cargo-clippy node npm pnpm docker podman git curl gcc cc make cmake pkg-config python3 jq tar; do printf '%s=' "$t"; command -v "$t" || echo "(missing)"; done
echo "== versions"; (cargo --version; rustc --version; node --version; npm --version; docker --version; git --version; gcc --version | head -1) 2>&1 | head -20
echo "== sudo"; sudo -n true 2>&1 | head -1 && echo "sudo_without_password=yes"
echo "== docker"; docker info --format '{{.ServerVersion}} {{.Architecture}} {{.OSType}}' 2>&1 | head -3
echo "== egress"; for u in https://crates.io/api/v1/crates/serde https://registry.npmjs.org/svelte/latest https://static.rust-lang.org/dist/channel-rust-stable.toml.sha256 https://github.com; do printf '%s ' "$u"; curl -sS -o /dev/null -m 20 -A 'Nookrel-precheck/0.1' -w '%{http_code} %{time_total}s\n' "$u" 2>&1 | tail -1; done
