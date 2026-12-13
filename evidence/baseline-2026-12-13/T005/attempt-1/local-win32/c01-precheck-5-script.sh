# T005 C01 只读核对 5：在派生 Rust 构建镜像和固定 Node 镜像的一次性容器内探测 crates.io 与 registry.npmjs.org 出站。
# 不写文件，不拉取镜像，不挂载主机目录，容器以 uid 1000、限额运行，用后即删。
set -u
RUST_IMG=nookrel-build/rust:1.100.1-slim-trixie
NODE_IMG=node@sha256:9a870218441ce75f25e49dff2ab2a8eefd47004b77da810b4b51986adf4cffcc
RUN="docker run --rm --user $(id -u):$(id -g) --cpus 16 --cpu-shares 256 --memory 32g --memory-swap 32g"

echo "## start $(date -u +%Y-%m-%dT%H:%M:%SZ) host=$(hostname)"
echo "## before"
docker image ls --format '{{.Repository}}:{{.Tag}} {{.ID}} {{.Size}}' | sort | sha256sum | awk '{print "images_sha256=" $1}'
docker system df --format '{{.Type}} {{.TotalCount}} {{.Size}}'
docker ps -a --format '{{.Names}}' | wc -l | awk '{print "containers_total=" $1}'

echo "## rust-container-egress"
read -r -d '' RUST_INNER <<'EOF'
echo "user=$(id)"
export CARGO_HOME=/tmp/cargo-probe
cargo search --limit 1 serde
EOF
$RUN "$RUST_IMG" sh -c "$RUST_INNER" 2>&1
echo "rust_egress_exit=$?"

echo "## node-container-egress"
read -r -d '' NODE_INNER <<'EOF'
echo "user=$(id)"
node -e '
(async () => {
  const urls = [
    ["registry.npmjs.org", "https://registry.npmjs.org/vite"],
    ["index.crates.io", "https://index.crates.io/config.json"],
    ["crates.io", "https://crates.io/api/v1/crates/serde"],
  ];
  for (const [name, url] of urls) {
    const t0 = Date.now();
    const res = await fetch(url, { method: "HEAD", headers: { "User-Agent": "nookrel-egress-probe/1" }, signal: AbortSignal.timeout(15000) });
    const sec = ((Date.now() - t0) / 1000).toFixed(3);
    console.log(`${name} http=${res.status} seconds=${sec}`);
    if (res.status !== 200) process.exit(1);
  }
})().catch((e) => { console.error(e); process.exit(1); });
'
EOF
$RUN "$NODE_IMG" sh -c "$NODE_INNER" 2>&1
echo "node_egress_exit=$?"

echo "## after"
docker image ls --format '{{.Repository}}:{{.Tag}} {{.ID}} {{.Size}}' | sort | sha256sum | awk '{print "images_sha256=" $1}'
docker system df --format '{{.Type}} {{.TotalCount}} {{.Size}}'
docker ps -a --format '{{.Names}}' | wc -l | awk '{print "containers_total=" $1}'
echo "## end $(date -u +%Y-%m-%dT%H:%M:%SZ)"
