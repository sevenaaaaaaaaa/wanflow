# WanFlow 云端同步中转（可选，自托管）

WanFlow 的跨设备协作有三种承载方式，任选其一即可把工程文件同步到所有平台：

| 方式 | 适合谁 | 是否需要服务器 |
|---|---|---|
| 网盘同步目录 | iCloud Drive / OneDrive / Dropbox / 坚果云同步盘 / 挂载的 NAS 共享目录 | 不需要 |
| WebDAV | 群晖 / 威联通 / Nextcloud / Alist 聚合网盘 | 复用已有 NAS/网盘 |
| 自托管云服务 | 有 VPS / 家庭服务器 / 容器平台，想走 HTTP 而不是 WebDAV | 运行本目录服务 |

本目录是第三种方式的零依赖 Node 服务（Node 18+），只保存同步日志，**不接收原图**。

## 启动

```bash
cd sync-server
WANFLOW_SYNC_TOKEN='换成你的长随机令牌' DATA_DIR=./sync-data PORT=8787 node server.mjs
```

Docker：

```bash
docker build -t wanflow-sync .
docker run -d --name wanflow-sync -p 8787:8787 \
  -e WANFLOW_SYNC_TOKEN='换成你的长随机令牌' \
  -v "$PWD/sync-data:/data" \
  wanflow-sync
```

公网部署请放在 HTTPS 反向代理后，并务必设置 `WANFLOW_SYNC_TOKEN`。未设置令牌时服务无鉴权，只适合本机/可信内网测试。

## API

所有 `/v1/*` 请求在设置令牌后需要 `Authorization: Bearer <WANFLOW_SYNC_TOKEN>`。

- `GET /healthz` → `{ ok: true }`
- `GET|PUT /v1/workspaces/:ws/manifest` → 空间清单
- `GET /v1/workspaces/:ws/devices` → `{ devices: ["dev-..."] }`
- `GET|PUT /v1/workspaces/:ws/devices/:uid` → 某台设备的完整操作日志

`ws` / `uid` 只允许字母、数字、`-`、`_`、`.`；数据以 JSON 文件落在 `DATA_DIR/workspaces/...`，写入使用临时文件 + rename，不覆盖别人设备的文件。

## 用法

在 WanFlow 任意平台的「跨设备同步」里选 **云服务**，填服务地址（如 `https://sync.example.com`）、令牌，以及：

- 新建空间：空间 ID 留空，WanFlow 会自动生成；
- 加入已有空间：填第一台设备创建后显示的空间 ID。

## 测试

```bash
cd sync-server
node --test
```
