# 部署與儀表板目錄說明

本目錄存放**正式或測試環境**所需的部署設定與 Grafana 儀表板。

---

## 目錄結構

```
deploy/
├── README.md                    # 本說明
└── cloudflared-config.yml       # Cloudflare 具名隧道設定（生產用）
```

Grafana provisioning 與儀表板已移至 `monitoring/grafana/`，由 `docker-compose.yml` 掛載。

---

## 分類說明

| 類型 | 檔案 | 說明 |
|------|------|------|
| **隧道 + WAF** | `cloudflared-config.yml` | 生產環境對外暴露用，WAF 由 Cloudflare Dashboard 管理；詳見 `docs/operations/TUNNEL.md` |

---

## 部署順序

後端（`api`）不可晚於前端（`web`）上線。新版前端可能讀取舊版後端還沒有的欄位，例如採購單詳情的
「撤銷」與「沖銷」按鈕：缺少後端欄位時兩顆都不顯示（#190）。

- 前後端都有變動時，用 `scripts/deploy-prod.ps1` 的預設服務一起部署，不要只指定 `-Services web`。
- 只有在正式環境的後端版本已包含前端需要的欄位時，才可以單獨部署 `web`。
- 退回舊版時順序相反：先退前端，再退後端，或兩者一起退。

---

## 相關文件

- Docker Compose 總覽：`docs/operations/COMPOSE.md`
- 維運手冊：`docs/operations/OPERATIONS.md`
- 隧道設定：`docs/operations/TUNNEL.md`
- 監控設定檔：`monitoring/` 目錄（見 [monitoring/README.md](../monitoring/README.md)）
