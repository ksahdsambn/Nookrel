# 02. 部署、配置、迁移、回退与备份恢复运维手册（PRD §13.3 / §13.4 / §15.3#1b）

本手册面向系统管理员，提供仅凭离线产物与本文档即可在全新隔离 Linux 主机上完成部署、配置、加固、迁移、升级回退及全站灾备恢复的完整操作步骤。

## 1. 运行前提与本地卷约束

- **操作系统**：Linux (`x86_64` 或 `aarch64`)，推荐 Debian 13 (trixie) 或同代 glibc 发行版。
- **硬件基线**：推荐 `>= 1 vCPU / 1 GiB RAM`（本地 SSD）；低配挑战已验证原生 `1 vCPU / 512 MiB (Swap=0)` 与单容器 `1 vCPU / 256 MiB (Swap=0)`。
- **严格禁止网络文件系统挂载活动数据卷**：`NOOKREL_DATA_DIR` 必须是本地 POSIX 文件系统（如 `ext4`、`xfs`），启动时自动检测并拒绝 `nfs/nfs4/cifs/smb/sshfs/9p/glusterfs/ceph/lustre/davfs/afs` 等网络挂载。
- **密钥物理隔离与最小权限**：`NOOKREL_MASTER_KEY_FILE` 与 `NOOKREL_BACKUP_KEY_FILE` 必须存放在 `NOOKREL_DATA_DIR` 与 `NOOKREL_BACKUP_DIR` **之外**的独立只读路径，权限须禁止同组与其他用户访问（推荐 `0400` 或 `0600`，且有效密钥字节 `>= 32` 字节）。
- **单实例独占锁**：每个 `NOOKREL_DATA_DIR` 受 `nookrel.instance.lock` OS 级排他锁保护，禁止两个进程同时挂载同一数据卷；跨实例 ID 或跨环境（`production` 与 `test`）混用同一数据卷会被启动守卫直接拒绝。

---

## 2. 配置项与覆盖优先级（PRD §13.3#5a / #5b）

Nookrel 严格按 **`环境变量 (ENV) > JSON 配置文件 (NOOKREL_CONFIG_FILE) > 内置默认值`** 顺序解析配置。

### 2.1 JSON 配置文件（`NOOKREL_CONFIG_FILE`）

将配置文件放置在 `/etc/nookrel/config.json`（权限 `0640`，属主 `root:nookrel`），通过设置环境变量 `NOOKREL_CONFIG_FILE=/etc/nookrel/config.json` 启用：

```json
{
  "listen_addr": "127.0.0.1:8080",
  "external_url": "https://workspace.example.com",
  "data_dir": "/var/lib/nookrel/data",
  "backup_dir": "/var/lib/nookrel/backups",
  "master_key_file": "/etc/nookrel/master.key",
  "backup_key_file": "/etc/nookrel/backup.key",
  "environment": "production",
  "instance_id": "nookrel-prod",
  "allow_first_init": false,
  "log_level": "info",
  "budget": {
    "tokio_worker_threads": 1,
    "db_write_threads": 1,
    "db_read_threads": 1,
    "cpu_heavy_concurrency": 1,
    "password_hash_concurrency": 1,
    "heavy_job_concurrency": 1,
    "model_stream_concurrency": 3,
    "app_cache_bytes": 8388608,
    "max_queue_depth": 1024,
    "max_upload_bytes": 1073741824
  }
}
```

### 2.2 环境变量完整参考

| 环境变量 | 对应 JSON 字段 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `NOOKREL_CONFIG_FILE` | — | 未启用 | 可选 JSON 配置文件路径；同名环境变量优先级始终高于配置文件 |
| `NOOKREL_LISTEN_ADDR` | `listen_addr` | `127.0.0.1:8080` | 服务监听地址与单一端口（容器内通常设为 `0.0.0.0:8080`） |
| `NOOKREL_EXTERNAL_URL` | `external_url` | `http://<listen_addr>` | 对外访问完整源（`http://` 或 `https://`），用于同源校验与 `Secure` Cookie |
| `NOOKREL_DATA_DIR` | `data_dir` | `/var/lib/nookrel/data` | 主库（`nookrel.db`）、WAL、状态与私密附件目录（必须独立于备份目录） |
| `NOOKREL_BACKUP_DIR` | `backup_dir` | `/var/lib/nookrel/backups` | 本地加密备份暂存与归档目录（不得与 `data_dir` 相同） |
| `NOOKREL_MASTER_KEY_FILE` | `master_key_file` | `/etc/nookrel/master.key` | 主密钥文件路径（`>= 32` 字节，权限 `0400`/`0600`，位于数据与备份目录外） |
| `NOOKREL_BACKUP_KEY_FILE` | `backup_key_file` | `/etc/nookrel/backup.key` | 备份加密密钥文件路径（`>= 32` 字节，权限 `0400`/`0600`，`production`/`staging` 强制必配且不得与 `master_key_file` 相同或位于数据/备份卷内） |
| `NOOKREL_ENV` | `environment` | `production` | 运行环境：`production` / `staging` / `test` / `development`（与卷元数据强绑定） |
| `NOOKREL_INSTANCE_ID` | `instance_id` | `nookrel-prod` | 实例唯一标识（ASCII 字母/数字/`-`/`_`；`production` 禁止 `test-`/`dev-` 前缀；未显式设置环境变量时自动沿用已有卷 `.nookrel-volume.json` 中的实例标识） |
| `NOOKREL_ALLOW_FIRST_INIT` | `allow_first_init` | `false` | 仅首次空卷初始化设为 `true`，初始化完成后立即改为 `false` 防止错卷误建空库 |
| `NOOKREL_OWNER_INIT_TOKEN` | — | 未启用 | 首次创建根管理员时的初始化口令（`production` 强烈建议配置；已有管理员时重传不会重置账户） |
| `NOOKREL_LOG_LEVEL` | `log_level` | `info` | 日志级别（`error`/`warn`/`info`/`debug`/`trace`）；日志自动脱敏 |
| `NOOKREL_STORAGE_QUOTA_BYTES` | — | 读取实际卷容量 | 逻辑存储配额（字节）；与实际磁盘容量**取更紧者**触发 75%/90%/安全只读保护 |
| `NOOKREL_TLS_CERT_FILE` / `NOOKREL_TLS_KEY_FILE` | — | 未启用 | 应用直连 `rustls` TLS 1.2/1.3 证书与私钥路径（二者必须同时设置） |
| `NOOKREL_TRUSTED_PROXIES` | — | 空 | 逗号分隔的可信反向代理 IP 列表（仅来自可信代理的 `X-Forwarded-Proto` 才生效） |
| `NOOKREL_TOKIO_WORKERS` | `budget.tokio_worker_threads` | `1`（范围 `1..=16`） | Tokio 工作线程数（单核部署保持 `1`） |
| `NOOKREL_DB_READ_THREADS` | `budget.db_read_threads` | `1`（范围 `1..=2`） | SQLite 只读连接池线程数（单核部署保持 `1`；写线程固定为 `1`） |
| `NOOKREL_IDLE_MAINTENANCE_SECS` | — | `30`（范围 `5..=300`） | 空闲内存裁剪与 WAL 维护周期（秒） |
| `NOOKREL_SHUTDOWN_DRAIN_SECS` | — | 默认优雅排空 | `SIGTERM` 停机请求排空宽限时间（秒） |
| `NOOKREL_SMTP_HOST` / `_PORT` / `_FROM` | — | 未启用 | 可选外部 SMTP 邮件配置；未配置时系统全部核心流程与免邮件恢复均可正常使用 |

---

## 3. 三种官方离线部署方式

### 3.1 方式一：Linux 原生单文件 + `systemd`（推荐生产裸机/VPS）

随仓脚本位于 [app/packaging/systemd/install.sh](../../packaging/systemd/install.sh) 与 [app/packaging/systemd/nookrel.service](../../packaging/systemd/nookrel.service)。

```bash
# 1. 校验离线产物（以 amd64 为例；arm64 替换为 nookrel-linux-arm64）
sha256sum -c SHA256SUMS.txt --ignore-missing

# 2. 使用官方安装脚本离线安装（自动校验二进制 --version、备份旧程序至 .bak、生成 master.key 与 backup.key）
sudo bash ./app/packaging/systemd/install.sh ./nookrel-linux-amd64 ./app/packaging/systemd/nookrel.service

# 3. 生成独立的备份加密密钥（权限 0400，位于数据与备份卷之外）
sudo sh -c "od -An -tx1 -N 32 /dev/urandom | tr -d ' \n' > /etc/nookrel/backup.key"
sudo chown nookrel:nookrel /etc/nookrel/backup.key
sudo chmod 0400 /etc/nookrel/backup.key
sudo chmod 0400 /etc/nookrel/master.key

# 4. 补全 /etc/nookrel/nookrel.env（首次初始化启用 NOOKREL_ALLOW_FIRST_INIT=true）
sudo tee /etc/nookrel/nookrel.env >/dev/null <<'EOF'
NOOKREL_LISTEN_ADDR=127.0.0.1:8080
NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080
NOOKREL_DATA_DIR=/var/lib/nookrel/data
NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups
NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key
NOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key
NOOKREL_ENV=production
NOOKREL_INSTANCE_ID=nookrel-prod
NOOKREL_ALLOW_FIRST_INIT=true
NOOKREL_OWNER_INIT_TOKEN=<REPLACE_WITH_ONE_TIME_INIT_TOKEN>
NOOKREL_LOG_LEVEL=info
EOF
sudo chown root:nookrel /etc/nookrel/nookrel.env
sudo chmod 0640 /etc/nookrel/nookrel.env

# 5. 启动服务并验证健康检查与开机自启
sudo systemctl start nookrel.service
sudo systemctl is-enabled nookrel.service
sudo systemctl is-active nookrel.service
/usr/local/bin/nookrel --healthcheck http://127.0.0.1:8080/health/ready
```

**systemd 单元加固要点**（已内置于 `nookrel.service`）：`User=nookrel`、`EnvironmentFile=/etc/nookrel/nookrel.env`（强校验无忽略前缀）、`UMask=0077`、`NoNewPrivileges=true`、`ProtectSystem=strict`、`ProtectHome=true`、`PrivateTmp=true`、`ProtectKernelTunables=true`、`ProtectKernelModules=true`、`ProtectControlGroups=true`、`RestrictSUIDSGID=true`、`RestrictNamespaces=true`、`LockPersonality=true`、`SystemCallArchitectures=native`、`CapabilityBoundingSet=`、`MemoryMax=1G`、`LimitNOFILE=4096`、`Restart=on-failure`。

### 3.2 方式二：单容器离线 `docker run`

```bash
# 1. 离线加载压缩镜像并校验摘要（arm64 替换为 nookrel-t158-docker-arm64.tar.gz）
sha256sum -c SHA256SUMS.txt
LOADED_IMG=$(gunzip -c ./nookrel-t158-docker-amd64.tar.gz | docker load | sed -n 's/.*Loaded image.*: //p' | tail -n 1)
docker tag "$LOADED_IMG" nookrel:latest

# 2. 准备本地持久化目录与独立只读密钥目录（属主 UID 1000:1000）
sudo mkdir -p /srv/nookrel/data /srv/nookrel/backups /srv/nookrel/secrets
sudo sh -c "od -An -tx1 -N 32 /dev/urandom | tr -d ' \n' > /srv/nookrel/secrets/master.key"
sudo sh -c "od -An -tx1 -N 32 /dev/urandom | tr -d ' \n' > /srv/nookrel/secrets/backup.key"
sudo chown -R 1000:1000 /srv/nookrel/data /srv/nookrel/backups /srv/nookrel/secrets
sudo chmod 0400 /srv/nookrel/secrets/master.key /srv/nookrel/secrets/backup.key

# 3. 以非特权、只读根文件系统、全丢弃能力、单端口回环绑定启动单容器
docker run -d --name nookrel --restart unless-stopped \
  --user 1000:1000 \
  --read-only \
  --cap-drop=ALL \
  --security-opt no-new-privileges:true \
  --tmpfs /tmp:size=64m,noexec,nosuid \
  -p 127.0.0.1:8080:8080 \
  -v /srv/nookrel/data:/var/lib/nookrel/data \
  -v /srv/nookrel/backups:/var/lib/nookrel/backups \
  -v /srv/nookrel/secrets/master.key:/etc/nookrel/master.key:ro \
  -v /srv/nookrel/secrets/backup.key:/etc/nookrel/backup.key:ro \
  -e NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \
  -e NOOKREL_EXTERNAL_URL=http://127.0.0.1:8080 \
  -e NOOKREL_ENV=production \
  -e NOOKREL_INSTANCE_ID=nookrel-prod \
  -e NOOKREL_ALLOW_FIRST_INIT=true \
  -e NOOKREL_OWNER_INIT_TOKEN='<REPLACE_WITH_ONE_TIME_INIT_TOKEN>' \
  -e NOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key \
  nookrel:latest

# 4. 核对内置 HEALTHCHECK 状态变为 healthy
docker inspect --format '{{.State.Health.Status}}' nookrel
```

### 3.3 方式三：单服务 `docker compose` v2（推荐容器编排）

使用仓库根目录加固模板 [docker-compose.yml](../../../docker-compose.yml) 与自动初始化脚本 [scripts/init-instance.sh](../../../scripts/init-instance.sh)（**仅含 1 个应用服务 `nookrel`**，无外部数据库、无缓存、无消息队列容器，自动对齐宿主机与容器 `NOOKREL_UID:NOOKREL_GID` 与 `0600` 密钥权限）。

```bash
# 1. 在部署目录自动生成 0600 master.key、backup.key 与 .env（自动检测 root / 普通用户 UID:GID）
chmod +x ./scripts/init-instance.sh
./scripts/init-instance.sh

# 2. 启动单容器服务
docker compose up -d

# 3. 验证容器状态与内置健康检查
docker compose ps
docker inspect --format '{{.State.Health.Status}} uid={{.Config.User}} ro={{.HostConfig.ReadonlyRootfs}} cap_drop={{.HostConfig.CapDrop}}' \
  "$(docker compose ps -q nookrel)"
```

---

## 4. 首次初始化与初始化后收口

1. 访问 `http://127.0.0.1:8080`（或通过 `POST /api/v1/auth/setup`）提交初始化口令、根管理员用户名、密码与工作区名称。
2. 系统会在 `NOOKREL_DATA_DIR` 下原子写入 `.nookrel-volume.json` 并创建唯一根团队与根管理员；重复调用 `/api/v1/auth/setup` 将严格返回 `409 Conflict`，即使重启或更换 `NOOKREL_OWNER_INIT_TOKEN` 也**绝不会重置**已有管理员。
3. **初始化完成后务必立即收口**：
   - 将 `NOOKREL_ALLOW_FIRST_INIT` 改为 `false`（删除或清空 `NOOKREL_OWNER_INIT_TOKEN`），再重启服务（`systemctl restart nookrel.service` 或 `docker compose up -d`）。
   - 这样今后若因磁盘未挂载或配置路径写错指向空目录，启动守卫会直接拒绝（`FirstInitNotAllowed`），防止误初始化新库。

---

## 5. TLS 证书与可信反向代理配置

### 5.1 应用直连 TLS（内置 `rustls` TLS 1.2/1.3）

同时配置以下两个只读证书与私钥路径（权限 `0400`），并将 `NOOKREL_EXTERNAL_URL` 设为 `https://...`：

```bash
NOOKREL_TLS_CERT_FILE=/etc/nookrel/tls.crt
NOOKREL_TLS_KEY_FILE=/etc/nookrel/tls.key
NOOKREL_EXTERNAL_URL=https://workspace.example.com
```

### 5.2 反向代理终止 TLS（Nginx / Caddy）

仅允许本机回环或指定代理 IP 传递转发协议头：

```bash
NOOKREL_LISTEN_ADDR=127.0.0.1:8080
NOOKREL_EXTERNAL_URL=https://workspace.example.com
NOOKREL_TRUSTED_PROXIES=127.0.0.1,::1
```

- 仅当连接来源 IP 位于 `NOOKREL_TRUSTED_PROXIES` 时，服务端才采信 `X-Forwarded-Proto: https`；来自非可信来源的伪造头会被自动忽略。
- 跨站 `Origin` 写请求被同源守卫拒绝（`403` 且不输出 `Access-Control-Allow-Origin`）；对外 Webhook 回调默认阻止私网与云元数据地址（`169.254.169.254` 等），仅允许管理员显式加入出站白名单的目标。

---

## 6. 单核资源配额与低配约束

默认单核 1 GiB 预算已内置于二进制（`ResourceBudget::single_core_default()`）：

| 预算项 | 默认值 | 合法范围 | 目的 |
| --- | --- | --- | --- |
| `tokio_worker_threads` | `1` | `1..=16` | 匹配单核 CPU，避免上下文切换抖动 |
| `db_write_threads` | `1` | 固定 `1` | SQLite WAL 串行写事务，消除写锁争用 |
| `db_read_threads` | `1` | `1..=2` | 受控只读连接数 |
| `password_hash_concurrency` | `1` | 固定 `1` | 串行执行 OWASP Argon2id，绝不降级密码学参数 |
| `heavy_job_concurrency` | `1` | `1..=2` | 导出、重算、备份等重作业背压保护 |
| `model_stream_concurrency` | `3` | `1..=8` | 限制外部模型并发流 |
| `app_cache_bytes` | `8 MiB` | `1 B..=64 MiB` | 有界应用缓存 |
| `max_upload_bytes` | `1 GiB` | `> 0` | 流式大文件上传上限 |

Linux 下进程启动时会自动执行 `prctl(PR_SET_THP_DISABLE, 1)` 与 glibc `mallopt` 内存回收约束，结合后台空闲维护定时释放堆碎片。

---

## 7. 整卷迁移与原生/容器形态互转（`migrate-volume`）

当本地卷容量不足、需要迁移到更大本地磁盘，或在**原生部署 <-> 单容器部署**之间切换形态时，执行以下停写独占迁移流程（禁止双写）：

```bash
# 1. 先执行一次完整备份并通过校验
#    POST /api/v1/admin/backups/run  ->  POST /api/v1/admin/backups/{backup_id}/verify

# 2. 停止旧实例写入并完整停机（释放排他锁与完成 WAL 检查点）
sudo systemctl stop nookrel.service          # 或 docker stop nookrel

# 3. 执行原子校验复制与旧卷退役标记（旧卷写入 volume.retired，禁止再次启动）
/usr/local/bin/nookrel migrate-volume \
  --source-data-dir /var/lib/nookrel/data \
  --target-data-dir /mnt/nvme-large/nookrel/data \
  --source-state-dir /var/lib/nookrel/data/state \
  --target-state-dir /mnt/nvme-large/nookrel/data/state \
  --backup-dir /var/lib/nookrel/backups \
  --backup-key-file /etc/nookrel/backup.key

# 4. 确认新卷权限与属主一致（原生为 nookrel:nookrel，容器为 1000:1000）
#    更新 NOOKREL_DATA_DIR 或容器挂载源为 /mnt/nvme-large/nookrel/data，保持相同的
#    NOOKREL_INSTANCE_ID、NOOKREL_ENV 与主/备份密钥文件，再启动新实例！

# 5. 若尝试误启动旧卷，服务将立即报错退出：VOLUME_RETIRED_MIGRATED
```

---

## 8. 兼容升级与升级失败回退流程

1. **升级前检查与全量备份**：通过 `POST /api/v1/admin/backups/run` 生成升级前全量加密备份并完成 `verify` 与 `restore-drill`；核对新版本二进制/镜像的 `SHA256SUMS.txt`。
2. **停机替换**：
   - 原生：`sudo systemctl stop nookrel.service && sudo install -m 0755 ./nookrel-new /usr/local/bin/nookrel && sudo systemctl start nookrel.service`
   - 容器：`gunzip -c ./nookrel-new-docker.tar.gz | docker load`，更新 `NOOKREL_IMAGE` 后执行 `docker compose up -d`（数据卷与密钥挂载不变）。
3. **升级后验证**：检查 `/health/ready` 为 `200`，检查 `GET /api/v1/admin/status` 无致命告警，抽检核心读写与权限边界。
4. **升级失败回退（兼容迁移窗口内）**：
   - 如 `T151 (V067) -> T158 (V068)` 迁移仅含向后兼容索引变更，直接停止新版本服务、切回已归档校验的前版二进制或镜像并启动即可恢复全部既有与新增数据读写。
   - 若升级伴随不兼容结构变更，则使用升级前的离线加密全量备份按第 9 节执行整站恢复。

---

## 9. 在线加密备份、离线导出与全站灾备恢复（RPO <= 1h / RTO <= 4h）

### 9.1 日常备份与演练接口（需根管理员会话）

| 操作 | API 接口 | 说明 |
| --- | --- | --- |
| 查询/更新定时备份策略 | `GET/PUT /api/v1/admin/backups/config` | 周期备份频率、保留数与独立备份副本检查 |
| 触发加密全量/增量备份 | `POST /api/v1/admin/backups/run` | 在线一致快照，密文落盘至 `NOOKREL_BACKUP_DIR` |
| 校验备份完整性 | `POST /api/v1/admin/backups/{backup_id}/verify` | 核对清单摘要、密文完整性与主/备份密钥匹配 |
| 离线导出独立介质包 | `POST /api/v1/admin/backups/{backup_id}/offline-export` | 导出可脱离原主机校验的离线备份包 |
| 校验离线备份包 | `POST /api/v1/admin/backups/offline-verify` | 不覆盖现网数据，验证离线包可解密且完整 |
| 非破坏性恢复演练 | `POST /api/v1/admin/backups/{backup_id}/restore-drill` | 在隔离临时目录校验 DB 与文件摘要 |
| 按保留策略清理过期备份 | `POST /api/v1/admin/backups/prune` | 释放过期备份空间（始终保留最近有效全量备份） |

### 9.2 灾难恢复标准步骤（实测 `RPO <= 4.12s`, `RTO <= 4.25s`）

1. **发起恢复执行（自动进入隔离恢复模式）**：
   - 调用 `POST /api/v1/admin/backups/{backup_id}/restore-execute`，请求体 `{"confirm_phrase": "RESTORE"}`。
   - 恢复执行将：恢复 SQLite 数据库与私密附件对象、推进 `auth_generation` 使**全部旧会话立即失效（`401`）**、暂停全部对外 Webhook / 自动外发、并进入隔离模式（`quarantine`），同时返回一次性 `owner_recovery_code`。
2. **管理员重设凭据并登录**：
   - 调用 `POST /api/v1/admin/backups/restore/owner-recover`，请求体提交 `username_or_email`、`recovery_code` 与新密码。
   - 使用新密码重新登录获取新会话。
3. **逐项核对并退出隔离模式**：
   - 调用 `GET /api/v1/admin/backups/restore/status` 确认恢复状态与摘要。
   - 如有需要，通过 `POST /api/v1/admin/backups/restore/verify-account` 核对关键账户状态、通过 `POST /api/v1/admin/backups/restore/confirm-outbound` 显式确认外发规则。
   - 确认无误后调用 `POST /api/v1/admin/backups/restore/exit-quarantine` 恢复正常团队协作服务，并按需执行 `POST /api/v1/search/rebuild` 刷新全文索引。

### 9.3 离线无引用对象回收（`gc-objects`）

```bash
# 先试运行（dry-run）查看可回收无引用对象，确认后再正式执行
/usr/local/bin/nookrel gc-objects --data-dir /var/lib/nookrel/data --state-dir /var/lib/nookrel/data/state --backup-dir /var/lib/nookrel/backups --dry-run
/usr/local/bin/nookrel gc-objects --data-dir /var/lib/nookrel/data --state-dir /var/lib/nookrel/data/state --backup-dir /var/lib/nookrel/backups
```

在线运行中也可通过根管理员调用 `POST /api/v1/admin/storage/gc` 触发受控垃圾回收。
