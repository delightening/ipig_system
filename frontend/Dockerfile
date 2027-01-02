# ============================================
# Stage 1: Build frontend (pnpm via corepack)
# ============================================
FROM node:26-alpine AS builder

WORKDIR /app

# 啟用 corepack 並啟用 package.json 中 "packageManager" 指定的 pnpm 版本
# 避免 pnpm 版本漂移導致 lockfile 格式不相容
#
# ⚠️ Node 25 起 corepack **不再隨發行版附帶**（node 22/24 內建、26 沒有）。
#    直接 `RUN corepack enable` 在 node 26 上會 `/bin/sh: corepack: not found`
#    → exit 127，整個 build 掛掉（2026-08-23 PR #1 實測）。
#
#    這裡刻意寫成「有就用、沒有才裝」而不是無條件 `npm i -g corepack`：
#    前者在仍內建 corepack 的版本上省一次網路安裝，且日後 base image 上下調
#    都不用再改這行。
#
#    ⚠️ **不要改成 `npm i -g pnpm@<版本>`**——那會讓 pnpm 版本同時存在於
#    `package.json` 的 `packageManager` 與這支 Dockerfile 兩處，正是上面那句
#    註解要避免的「版本漂移」。corepack 的價值就是讓 `packageManager` 當唯一來源。
#
#    corepack 本身**釘版本**：不釘的話 `npm i -g corepack` 每次 build 都可能拉到
#    不同版，build 不可重現。選 0.35.0 的依據是實測（2026-08-24）——
#    node:22-alpine 內建 0.34.6、node:24-alpine 內建 0.35.0、node:26-alpine 無，
#    所以 0.35.0 是官方映像帶過的最新版，不是憑空挑的數字；
#    並已在 node:26-alpine 上實測它能啟用 packageManager 指定的 pnpm 10.33.0。
#    ⚠️ 這裡釘的是 **corepack 不是 pnpm**——pnpm 版本仍然只有 package.json 一個來源。
RUN command -v corepack >/dev/null 2>&1 || npm install -g corepack@0.35.0
RUN corepack enable

# Copy package files first for layer caching
COPY package.json pnpm-lock.yaml ./
# 提高 fetch 重試與超時，應付 ECONNRESET 等短暫網路問題
# --frozen-lockfile：lock 和 package.json 必須完全一致，否則 fail（等效 npm ci）
# --ignore-scripts：略過套件 postinstall（等效 npm ci --ignore-scripts）
RUN pnpm config set fetch-retries 5 && \
    pnpm config set fetch-retry-maxtimeout 120000 && \
    pnpm install --frozen-lockfile --ignore-scripts

# Copy source and build
COPY . .
# E2E 覆蓋率：docker-compose.test.yml 傳 ARG 進來，觸發 vite 產 hidden source map
ARG VITE_E2E_COVERAGE=0
ENV VITE_E2E_COVERAGE=${VITE_E2E_COVERAGE}
RUN pnpm run build

# ============================================
# Stage 2: Serve with nginx (Brotli 支援)
# ============================================
FROM georgjung/nginx-brotli:1.31.11-alpine3.24

# 版本釘選：nginx 1.31.9 + Alpine 3.24（2026-11-21；georgjung 1.31.7 起只出 alpine3.24 tag）
# 1.31.8 → 1.31.9：涵蓋 nginx 公告的 CVE-2026-123007／CVE-2026-123633（兩者在 1.31.8 皆受影響，
# 1.31.9／1.30.7 修復；2026-11-21 確認 georgjung 已發布 1.31.9-alpine3.24 tag）。
# 本專案 nginx.conf 以 `listen 8080 http2;` 提供服務，屬可能受影響的設定，故升級；
# 純 base image 版號變動，不改任何 nginx 設定。
#
# 前次釘選：nginx 1.31.8（2026-10-21）
# 1.31.2 → 1.31.8 涵蓋 1.31.7（2026-10-14）的 nginx core CVE：
# - CVE-2026-93479 (含變數的字串運算式 buffer overflow，影響 document root 計算與 request logging
#   ——nginx-main.conf 的 log_format json_combined、nginx.conf 的 set $cspNonce 都在可觸發路徑上)
# - CVE-2026-15176 (alias + rewrite buffer overflow — 沒用 alias/rewrite，binary 層一併修)
# - CVE-2026-97205 (SSI + AIO use-after-free — 沒用 SSI/AIO)
# - CVE-2026-95101 (HTTP/3 request body injection — 只 listen http2，未開 QUIC)
# - CVE-2026-97629 (TLS session ticket key rotation session forgery — TLS 在 Cloudflare Tunnel 終結)
# 1.31.8 本身只有 bugfix（working_directory、HTTP/3 SIGBUS、kTLS log），無 config 相容性影響。
#
# 前次釘選：nginx 1.31.0 + Alpine 3.23（2026-05-13 發佈，新 mainline series）
# 升級理由：1.29.x 在 1.31.0 釋出後等於 EOL（mainline 切到新 series，未來 CVE
# patch 只走 1.31.x）；R56 AWS migration 為 park 狀態（規劃中、未實作），不能
# 等 3 個月才補資安。
#
# 1.29.5 → 1.31.0 升級涵蓋的 nginx core CVE：
# - CVE-2026-42945 (Critical, heap buffer overflow in rewrite module → arbitrary code exec)
# - CVE-2026-42946 (HIGH, scgi/uwsgi buffer overread → memory disclosure)
# - CVE-2026-42934 (UTF-8 charset_map memory disclosure)
# - CVE-2026-42926 (HTTP/2 backend data injection via proxy_set_body)
# - CVE-2026-40460 (HIGH, HTTP/3 connection migration spoofing)
# - CVE-2026-40701 (HIGH, use-after-free in ssl_ocsp DNS resolution)
# - CVE-2026-27654 (alias 路徑穿越 — 我們沒用 alias 但 binary 層仍修)
#
# Config 相容性驗證（對應我們既有 directive）：
# - sub_filter / $request_id / brotli / gzip / limit_req / try_files / add_header → CHANGES 無變動
# - proxy_http_version 1.1 → 已顯式設定，1.29.7 default 變動無影響
# - listen 8080 http2 + 1.31 HTTP/2 嚴格 header reject → 無 WebSocket 使用，browser
#   client 不送 Connection/Upgrade over HTTP/2，無實際影響
# - DAV / MP4 / CRAM-MD5 modules → 全沒用
#
# 僅精準升級有 CVE 的套件，避免全系統 apk upgrade 導致 Brotli ABI 不相容。
# - zlib: CVE-2026-22184
# - libexpat: CVE-2026-32776 / 32777 / 32778 (DTD parsing + NULL deref, 2.7.4 -> 2.7.5)
#   (CodeRabbit PR #419：原 comment 誤寫 CVE-2026-32767，該 CVE 實際是 SiYuan 知識管理系統的漏洞，
#    apk upgrade libexpat 2.7.5 涵蓋的真實 CVE 編號為 32776/32777/32778)
# - libpng: CVE-2026-33416, CVE-2026-33636 (1.6.55-r0 -> 1.6.56-r0)
# - musl/musl-utils: CVE-2026-40200 (1.2.5-r21 -> 1.2.5-r23, stack-based buffer overflow)
# - libcrypto3/libssl3: CVE-2026-31789 (CRITICAL, heap buffer overflow), CVE-2026-28387/28388/28389 (HIGH,
#   DANE TLSA use-after-free + CMS/delta NULL deref DoS) — 3.5.5-r0 → 3.5.6-r0，同主版本 ABI 相容
# - nghttp2/nghttp2-libs: CVE-2026-27135 (HIGH, DoS via malformed HTTP/2 frames after session
#   termination) — 1.68.0-r0 → 1.68.1-r0
# - libxml2: CVE-2026-6732 (DoS via XSLT XML/XSD parsing) — 2.13.9-r0 → 2.13.9-r1
#   靜態檔服務未載入 ngx_http_xslt_module，但 binary 層一併補。（P4-6 2026-06-09）
# - c-ares: CVE-2026-33630 (HIGH, use-after-free / double-free in query-completion
#   handling，可經 ares_getaddrinfo() over TCP 遠端觸發) — 1.34.6-r0 → 1.34.8-r0
#   （upstream 1.34.7 修，Alpine 3.23 收錄於 1.34.8-r0，故 apk upgrade 即拉到修復版）。
#   nginx 雖有設定 resolver directive（nginx.conf:12，供 API proxy_pass 動態解析），
#   但用的是 nginx 自建 async DNS resolver 而非 c-ares，故 c-ares 漏洞路徑不可觸；
#   binary 仍在映像內，一併補以清 Trivy HIGH。（2026-07-10）
# - curl/libcurl: CVE-2026-5773 (HIGH, SMB 錯誤檔案傳輸), CVE-2026-6276 (HIGH, redirect
#   時 cookie 洩漏) — 8.19.0-r0 → 8.20.0-r0。為 base 自帶（HEALTHCHECK 用 wget 非 curl、
#   CLI 實際未用），比照上方 nghttp2/c-ares 的做法 binary 一併補以清 Trivy HIGH。（2026-07-15）
# - libuuid: CVE-2026-53612 / 53613 / 53614 / 76642 / 78408 / 78409 / 78410（皆 HIGH，
#   util-linux 的 mount/nsenter/bind-mount 一系列 TOCTOU 與權限提升問題）——
#   2.42.1-r0 → 2.42.3-r0。這幾個洞全部發生在 `mount(8)`／`nsenter`／特權掛載流程，
#   本映像不執行任何掛載或 namespace 操作（純 nginx 靜態檔服務 + Brotli），
#   libuuid 只是 util-linux 拆出來的共用函式庫、被其他套件間接連結進來，
#   本身不在任何可觸發路徑上；binary 仍在映像內，一併補以清 Trivy HIGH。（2026-09-05，
#   同日 04:29 main 的 Trivy 掃描仍是綠的，07:35 起才出現——Alpine 安全公告即時新增，
#   非本次改動造成）
# - libx11: CVE-2026-88806 (HIGH, 惡意 X server 回應造成 heap-based buffer overflow) —
#   1.8.13-r0 → 1.8.14-r0。本映像不跑 X client，libx11 是 base 內其他函式庫間接連結進來的，
#   不在任何可觸發路徑上；binary 仍在映像內，一併補以清 Trivy HIGH。（2026-10-22，
#   10-09 main 的 Trivy 掃描是綠的，10-21 起才出現——Alpine 安全公告即時新增，非本次改動造成）
# - brotli-libs: CVE-2026-111497 (HIGH, Brotli decoder 越界寫入) — 1.2.0-r1 → 1.2.1-r0。
#   nginx 的 Brotli 模組只做壓縮（編碼端），本映像不解壓不受信任的 Brotli 資料，但函式庫整體
#   在映像內，一併補以清 Trivy HIGH。同為 1.2.x patch 升級、soname 不變；2026-10-27 實測在
#   georgjung/nginx-brotli:1.31.8-alpine3.24 上升級後載入 brotli_filter／static 模組，
#   `Accept-Encoding: br` 請求回 `Content-Encoding: br`，壓縮正常（Alpine v3.24/main 已有 1.2.1-r0）。
#   （2026-10-27，Alpine 安全公告即時新增，非本次改動造成）
# - libxslt: CVE-2026-125350 / 87636 / 9947（皆 HIGH，Trivy 標題為 chromium-browser 的 XML
#   use-after-free／type confusion，經 libxslt 套件回報）— 1.1.43-r3 → 1.1.43-r4。
#   靜態檔服務不處理 XSLT，這些路徑不可觸；binary 仍在映像內，一併補以清 Trivy HIGH。
#   2026-11-12 實測：在 georgjung/nginx-brotli:1.31.8-alpine3.24 上 `apk upgrade libxslt`
#   會拉到 1.1.43-r4，升級後 `nginx -t` 通過。（Alpine 安全公告即時新增，非任何功能 PR 造成；
#   同日稍早 #220／#221 的 Trivy 是綠的，之後新開的 PR 才開始紅燈。）
# - busybox / busybox-binsh / ssl_client: CVE-2026-140044（HIGH，未設定的 HTTP daemon
#   document root 造成資訊洩漏）— 1.37.0-r31 → 1.37.0-r32。HEALTHCHECK 使用 busybox wget，
#   這三個套件都在 runtime 映像內，一併補以清 Trivy HIGH。Alpine v3.24/main 已提供 r32。
#   （2026-12-02，同日 15:08／15:42 的 #300／#301 Trivy 掃描仍是綠的，17:40 起 #302／#303
#   才出現——Alpine 安全公告即時新增，非本次 lockfile 修補造成）
# 註：openssl (libcrypto3/libssl3 3.5.6-r0) 已由 georgjung base 2026 重建涵蓋多個 CVE。
# 其他安全更新透過升級基底映像版號處理，見 docs/security.md。
RUN apk update && apk upgrade zlib libexpat libpng musl musl-utils libcrypto3 libssl3 nghttp2 nghttp2-libs libxml2 c-ares curl libcurl libuuid libx11 libxslt pcre2 tiff brotli-libs busybox busybox-binsh ssl_client && rm -rf /var/cache/apk/*

# 主配置：載入 Brotli 模組並 include conf.d
COPY nginx-main.conf /etc/nginx/nginx.conf
# Server block（含 brotli on / brotli_static 等）- 作為模板使用
# 放在 /etc/nginx/templates/ 而非 conf.d/，避免 conf.d 掛成 tmpfs 後模板被遮蔽
RUN mkdir -p /etc/nginx/templates
COPY nginx.conf /etc/nginx/templates/default.conf.template
# 共用安全標頭 snippet（HSTS/CSP/X-Frame-Options 等），由 nginx.conf 多處 include
COPY security-headers.conf /etc/nginx/snippets/security-headers.conf
# 容器啟動腳本（R27-1+R27-2：原 240+ 字 CMD 拆出，含 API_BACKEND_URL 非空驗證）
# 合併 chown + chmod 至 COPY 一步，省 1 層；明確指定 nginx 為 owner（Gemini PR #217）
COPY --chown=nginx:nginx --chmod=755 docker-entrypoint.sh /docker-entrypoint.sh

# Copy build output from builder stage
COPY --from=builder /app/dist /usr/share/nginx/html

# 非 root 運行：設定目錄權限給 nginx 使用者
RUN chown -R nginx:nginx /usr/share/nginx/html \
    /var/cache/nginx /var/log/nginx /etc/nginx/conf.d && \
    touch /var/run/nginx.pid && \
    chown nginx:nginx /var/run/nginx.pid && \
    mkdir -p /tmp/nginx && chown nginx:nginx /tmp/nginx

USER nginx

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD wget -qO- http://127.0.0.1:8080/ || exit 1

EXPOSE 8080

# 啟動流程交給獨立腳本（見 docker-entrypoint.sh），方便維護 + 支援 fail-fast
# 驗證 API_BACKEND_URL（R27-1+R27-2）。
CMD ["/docker-entrypoint.sh"]
