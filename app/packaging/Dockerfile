# Nookrel multi-stage single-container image (AMD64 & ARM64).
# Final stage contains ONLY the pre-built binary, ca-certificates, tzdata, and a non-privileged user.
# Zero build tools (no rustc, cargo, gcc, node, npm, cmake, make, curl).
ARG RUNTIME_BASE=debian:trixie-slim
FROM ${RUNTIME_BASE}

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tzdata \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 1000 nookrel \
 && useradd --uid 1000 --gid 1000 --no-create-home --shell /usr/sbin/nologin nookrel \
 && mkdir -p /var/lib/nookrel/data /var/lib/nookrel/backups /etc/nookrel \
 && chown -R 1000:1000 /var/lib/nookrel /etc/nookrel

ARG TARGETARCH
ARG BIN_PATH=nookrel-linux-${TARGETARCH}
COPY --chmod=0755 ${BIN_PATH} /usr/local/bin/nookrel

USER 1000:1000
EXPOSE 8080

ENV NOOKREL_LISTEN_ADDR=0.0.0.0:8080 \
    NOOKREL_DATA_DIR=/var/lib/nookrel/data \
    NOOKREL_BACKUP_DIR=/var/lib/nookrel/backups \
    NOOKREL_MASTER_KEY_FILE=/etc/nookrel/master.key \
    NOOKREL_BACKUP_KEY_FILE=/etc/nookrel/backup.key \
    NOOKREL_ENV=production

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
  CMD ["/usr/local/bin/nookrel", "--healthcheck", "http://127.0.0.1:8080/health/ready"]

ENTRYPOINT ["/usr/local/bin/nookrel"]
