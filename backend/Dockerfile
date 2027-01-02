# Stage 1: Chef — pre-built image includes cargo-chef, no install step needed
# ⚠️ 必須釘 -bookworm：不帶後綴的標籤是較新的 Debian（glibc ≥2.38），aws-lc-sys 的 C 程式碼
# 會連結 GLIBC_2.38 符號，在 runtime（debian:bookworm-slim / distroless cc-debian12，glibc 2.36）
# 啟動即 "version `GLIBC_2.38' not found"。builder 與 runtime 要同一代 Debian。
FROM lukemathwalker/cargo-chef:latest-rust-1.100.1-bookworm AS chef
WORKDIR /app

# Stage 2: Planner — cargo metadata requires src/ to resolve [[bin]] / default-run targets,
# but the resulting recipe.json only encodes *dependency* info, so dep-cache layer is still
# invalidated only when Cargo.toml / Cargo.lock change (not on src changes).
FROM chef AS planner

COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo chef prepare --recipe-path recipe.json

# Stage 3: Builder — compile dependencies (cached), then source
FROM chef AS builder

# 限制 cargo 並行度：本機 prod 部署在筆電 WSL2（6 vCPU）內 build，滿載會把 CPU 推到 93°C、
# M.2 SSD 撞 SMART 溫控跳點（56°C）。預設 4 對 CI（ubuntu-latest = 4 vCPU）等同其原生預設、無損；
# 本機 6→4 壓掉尖峰。設在 builder 開頭，同時涵蓋下方 `cargo chef cook` 與 `cargo build`。
# 要覆寫（例如 self-hosted 大 runner 求快）：docker build --build-arg CARGO_BUILD_JOBS=N。
ARG CARGO_BUILD_JOBS=4
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}

RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY --from=planner /app/recipe.json recipe.json

# Build dependencies only (this layer is cached when only source changes)
# Filter cargo-chef/Cargo warnings: edition deprecation, unused manifest key (plugin)
ENV SQLX_OFFLINE=true
RUN bash -c 'set -o pipefail; cargo chef cook --release --recipe-path recipe.json 2>&1 | (grep -vE "warning:.*(edition is set on|unused manifest key:)" || true)'

# Now copy real source and build the application
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY .sqlx ./.sqlx
COPY resources ./resources
COPY build.rs ./build.rs

# R30-22 follow-up：build-time 版本資訊注入給 handlers/version.rs。
# CI / 本地 build 透過 `--build-arg GIT_SHA=$(git rev-parse --short=12 HEAD)` 等傳入。
# 未提供時 build.rs 會 fallback 到 "unknown"（GIT_SHA / RUSTC_VERSION_RUNTIME）
# 或 build.rs 啟動時的 UTC ISO 8601（BUILD_TIME）。
ARG GIT_SHA=""
ARG BUILD_TIME=""
ENV GIT_SHA=${GIT_SHA}
ENV BUILD_TIME=${BUILD_TIME}

RUN cargo build --release --bin erp-backend --bin healthcheck --bin create_admin --bin create_guest --bin provision_legacy_pi_accounts --bin add_contact_accounts --bin fix_pi_memberships --bin align_pens_to_legacy --bin backfill_sacrifice_from_legacy --bin legacy_import_stage --bin legacy_import_approve --bin backfill_surgery_flags_from_legacy --bin import_application_notices --bin import_legacy_protocols --bin backfill_import_reviews --bin verify_audit_chain --bin bind_known_breaks --bin backfill_totp_encryption

# Stage 4: Runtime — minimal Debian for user setup
FROM debian:bookworm-slim AS runtime

WORKDIR /app

RUN apt-get update && apt-get upgrade -y && apt-get install -y \
    ca-certificates \
    libssl3 \
    libbz2-1.0 \
    && rm -rf /var/lib/apt/lists/*

RUN useradd -r -s /bin/false appuser && \
    mkdir -p /app/geoip /app/uploads && \
    chown -R appuser:appuser /app

COPY --from=builder /app/target/release/erp-backend /app/erp-backend
COPY --from=builder /app/target/release/healthcheck /app/healthcheck
COPY --from=builder /app/target/release/create_admin /app/create_admin
COPY --from=builder /app/target/release/create_guest /app/create_guest
COPY --from=builder /app/target/release/provision_legacy_pi_accounts /app/provision_legacy_pi_accounts
# 一次性補登工具（預設 dry-run，--apply 才寫入）；與 provision_legacy_pi_accounts 同類
COPY --from=builder /app/target/release/add_contact_accounts /app/add_contact_accounts
COPY --from=builder /app/target/release/fix_pi_memberships /app/fix_pi_memberships
COPY --from=builder /app/target/release/align_pens_to_legacy /app/align_pens_to_legacy
COPY --from=builder /app/target/release/backfill_sacrifice_from_legacy /app/backfill_sacrifice_from_legacy
# 舊系統紀錄同步：stage 預設 dry-run，--apply 才寫暫存；approve 相反，預設即寫入正式表，--dry-run 才是預覽。
COPY --from=builder /app/target/release/legacy_import_stage /app/legacy_import_stage
COPY --from=builder /app/target/release/legacy_import_approve /app/legacy_import_approve
# 補正舊系統手術匯入漏帶的兩個勾選欄位（預設 dry-run，--apply 才寫入）。
COPY --from=builder /app/target/release/backfill_surgery_flags_from_legacy /app/backfill_surgery_flags_from_legacy
# 一次性匯入工具：須知正文編譯在二進位內，只讀 DATABASE_URL（寫入時另需 AUDIT_HMAC_KEY），
# 不依賴容器內任何檔案，故 doc comment 的 `docker compose exec api /app/import_application_notices`
# 才成立。與上方兩支相反：預設即寫入，--dry-run 才是預覽。
COPY --from=builder /app/target/release/import_application_notices /app/import_application_notices
# 歷史計畫與審查往來匯入工具：payload 以 --file 指定（不進映像），預設即寫入，--dry-run 才是預覽。
COPY --from=builder /app/target/release/import_legacy_protocols /app/import_legacy_protocols
COPY --from=builder /app/target/release/backfill_import_reviews /app/backfill_import_reviews
# 稽核鏈／2FA 維運工具：需要 DATABASE_URL 與對應金鑰（AUDIT_HMAC_KEY／ENCRYPTION_KEY）才有用，
# 映像本身不含任何金鑰。verify_audit_chain 唯讀；bind_known_breaks 與 backfill_totp_encryption
# 預設 dry-run，加 --apply 才寫入。放進映像是因為 prod 沒有 cargo，否則每次都得臨時 build 映像。
COPY --from=builder /app/target/release/verify_audit_chain /app/verify_audit_chain
COPY --from=builder /app/target/release/bind_known_breaks /app/bind_known_breaks
COPY --from=builder /app/target/release/backfill_totp_encryption /app/backfill_totp_encryption
COPY --from=builder /app/migrations /app/migrations
COPY --from=builder /app/resources /app/resources

# Stage 5: Distroless — production image (libbz2 for zip crate bzip2 feature)
FROM gcr.io/distroless/cc-debian12

WORKDIR /app

COPY --from=runtime /etc/passwd /etc/passwd
COPY --from=runtime /etc/group /etc/group
COPY --from=runtime /app /app
COPY --from=runtime /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=runtime /usr/lib/x86_64-linux-gnu/libbz2.so.1.0* /lib/x86_64-linux-gnu/

USER appuser

ENV RUST_LOG=info

EXPOSE 8000

HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=5 \
  CMD ["/app/healthcheck"]

CMD ["./erp-backend"]
