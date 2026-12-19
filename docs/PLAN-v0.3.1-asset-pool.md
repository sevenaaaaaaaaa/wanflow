# v0.3.1 第一步设计：统一素材池（Asset / Carrier / Source / Device / Batch）

> 状态：设计稿，待评审后实施。
> 目标版本：v0.3.1（v0.2.9 之后的第一步；对应上一轮路线图「第 1 步」）。
> 约束：原图一个字节都不动；新增表/列只做向后兼容的追加，旧代码可继续打开新库。

---

## 一、目标与非目标

### 目标

1. 把「一个物理文件 = 一张照片」升级为「**逻辑素材 Asset + 物理副本 Carrier + 来源 Source + 导入批次 Batch + 设备 Device**」。
2. 同一张照片在本地文件夹、苹果相册、NAS、WebDAV 网盘各有副本时，数据层能归到同一个 `asset`。
3. 导入流程统一收口到 `SourceProvider`，新增来源不再复制粘贴四份 `commands.rs` 逻辑。
4. 补上来源能力、设备、批次、增量游标等基础字段，为后续「项目 / 时间纠偏 / 多形态交付」提供身份链。
5. **不破坏现有行为**：现有媒体 id、决策、标签、精选集、人脸、时间修正、导出、`.wanpack` 全部继续可用。

### 非目标（留给后续步骤）

- 不在本步重写网格 UI 的「去重折叠」展示（仅暴露 `assetId` / 副本计数，折叠视图放下一步）。
- 不合并不同 `media` 行上已有的决策/标签/相册（重复副本的决策合并策略需要单独 dry-run 与确认）。
- 不把 WebDAV 从「整片下载到 cache」改成「远端索引 + 按需下载」——本步只抽出 Provider 接口、记录远端元数据与游标、补取消检查。
- 不实现 SMB/S3、Photos 相簿/人物/收藏等完整元数据入库（本步先打通字段与管道，Photos 元数据按 osxphotos 可用字段尽量写入 `meta_json`）。
- 不做时间纠偏算法、项目容器、打印/线上相册、CRDT、加密库。
- 不改原图、不写回 EXIF（导出副本上的改写仍走现有 `export.rs`）。

---

## 二、总体原则

1. **增量兼容**：不重命名/删除现有 `media`、`verdicts`、`tag_ops`、`album_members`、`faces`、`time_overrides`；`media.id` 仍是前端与事件表的主键。
2. **一份素材一条 Asset**：按 `content_hash`（SHA256）唯一；完全相同内容的多个物理文件共享同一个 `asset_id`。
3. **每个物理副本一条 Carrier**：记录它来自哪个来源、路径/远端 locator、是否本地可用、是否主副本。
4. **MEDIA_COLS 列序不动**：新增字段不塞进 `MEDIA_COLS`，避免 `smart.rs` 等按下标读列的查询错位；新增信息用单独查询回填（仿照 `attach_tags`）。
5. **旧库自动迁移 + 迁移前备份**：迁移只运行一次，幂等；失败回滚事务，备份保留。
6. **原图只读**：所有新字段与关联表都在旁车 DB；provider 只读来源目录/远端。

---

## 三、数据模型

### 3.1 新增表

```sql
-- 设备：WanFlow 安装 / 家庭成员的导入端，不是相机型号（相机型号进 media/carrier meta）
CREATE TABLE IF NOT EXISTS devices(
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    owner_person_id INTEGER REFERENCES persons(id),
    platform TEXT,
    timezone TEXT,
    clock_offset_sec INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER
);

-- 一次导入/同步批次：后续「按批次/设备批量修时间」「排查某个来源」的锚点
CREATE TABLE IF NOT EXISTS import_batches(
    id INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES sources(id),
    device_id INTEGER REFERENCES devices(id),
    kind TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    inserted INTEGER NOT NULL DEFAULT 0,
    unchanged INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    cursor_before TEXT,
    cursor_after TEXT
);

-- 逻辑素材：content_hash 唯一
CREATE TABLE IF NOT EXISTS assets(
    id INTEGER PRIMARY KEY,
    content_hash TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    phash TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);

-- 物理副本：一个 asset 可以来自多个来源/多个路径
CREATE TABLE IF NOT EXISTS carriers(
    id INTEGER PRIMARY KEY,
    asset_id INTEGER NOT NULL REFERENCES assets(id),
    source_id INTEGER REFERENCES sources(id),
    media_id INTEGER REFERENCES media(id),
    -- path | photos_uuid | dav_path | smb_path
    locator TEXT NOT NULL,
    locator_kind TEXT NOT NULL,
    -- 本地可读路径：本地/图库=locator；WebDAV 暂存=staging 下实际路径
    cached_path TEXT,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER,
    etag TEXT,
    -- local | staged | remote | missing
    availability TEXT NOT NULL DEFAULT 'local',
    is_primary INTEGER NOT NULL DEFAULT 0,
    device_id INTEGER REFERENCES devices(id),
    batch_id INTEGER REFERENCES import_batches(id),
    last_seen_at INTEGER,
    -- 来源特有元数据（Photos UUID/album/favorite、远端路径、HTTP 响应头等）
    meta_json TEXT NOT NULL DEFAULT '{}',
    UNIQUE(source_id, locator)
);
CREATE INDEX IF NOT EXISTS idx_carriers_asset ON carriers(asset_id);
CREATE INDEX IF NOT EXISTS idx_carriers_media ON carriers(media_id);
CREATE INDEX IF NOT EXISTS idx_carriers_source ON carriers(source_id);

-- 轻量迁移版本记录
CREATE TABLE IF NOT EXISTS schema_migrations(
    name TEXT PRIMARY KEY,
    applied_at INTEGER NOT NULL
);
```

### 3.2 现有表追加列（全部可空 / 有默认值，旧代码忽略）

```sql
-- sources：来源身份、能力与增量游标
ALTER TABLE sources ADD COLUMN fingerprint TEXT;          -- kind+标识 归一化后的唯一指纹
ALTER TABLE sources ADD COLUMN capabilities TEXT NOT NULL DEFAULT 'list,reference';
ALTER TABLE sources ADD COLUMN cursor TEXT;               -- Provider 增量游标（如 Photos UUID / WebDAV 时间）
ALTER TABLE sources ADD COLUMN device_id INTEGER;
ALTER TABLE sources ADD COLUMN timezone_hint TEXT;
ALTER TABLE sources ADD COLUMN meta_json TEXT NOT NULL DEFAULT '{}';

CREATE UNIQUE INDEX IF NOT EXISTS idx_sources_fingerprint
    ON sources(fingerprint) WHERE fingerprint IS NOT NULL;

-- media：素材归属 + 基础 EXIF 元数据（供时间纠偏/设备识别后续使用）
ALTER TABLE media ADD COLUMN asset_id INTEGER;
ALTER TABLE media ADD COLUMN batch_id INTEGER;
ALTER TABLE media ADD COLUMN device_id INTEGER;
ALTER TABLE media ADD COLUMN camera_make TEXT;
ALTER TABLE media ADD COLUMN camera_model TEXT;
ALTER TABLE media ADD COLUMN software TEXT;
ALTER TABLE media ADD COLUMN exif_offset_min INTEGER;     -- OffsetTimeOriginal，分钟（+08:00 → 480）
ALTER TABLE media ADD COLUMN gps_lat REAL;
ALTER TABLE media ADD COLUMN gps_lon REAL;

CREATE INDEX IF NOT EXISTS idx_media_asset ON media(asset_id);
CREATE INDEX IF NOT EXISTS idx_media_batch ON media(batch_id);
```

> 说明：`media` 保留为「当前主副本的快捷视图 + 兼容层」。所有已有事件表继续引用 `media.id`；`assets.id` 是新身份。后续若把前端完全切到 asset，再逐步让 `media` 变成只读视图。

### 3.3 来源指纹（fingerprint）

用于避免重复导入同一来源（当前 `create_source` 每次都 INSERT）：

| kind | fingerprint 组成 |
|---|---|
| `folder` | `folder:<canonical_root_path>` |
| `qq` | `qq:<canonical_root_path>` |
| `photos` | `photos:<canonical_library_path>`（默认 `~/Pictures/Photos Library.photoslibrary`） |
| `webdav` | `webdav:<normalized_url>|<username>|<trimmed remote_path>` |

- 新导入先按 fingerprint 查已有 source；存在则复用并更新 label，不存在才 INSERT。
- `canonical_root_path` 用 `std::fs::canonicalize`（不存在的路径退回原字符串）。
- 历史库里若已有重复来源，迁移**不自动删除**：只给每组第一条写 fingerprint，其余保持 `NULL` 并在来源管理面板标注「重复来源（旧数据）」，由用户手动解除。

---

## 四、迁移方案

### 4.1 触发时机与顺序

在 `db::init()` 创建完基础表、执行 `ensure_columns` 之后调用 `migrations::run(&mut conn)?`：

1. 检查 `schema_migrations` 是否已有 `asset_pool_v1`；有则直接返回。
2. **备份旧库**（仅当库里已有 media 数据且没有该迁移记录）：
   - `PRAGMA wal_checkpoint(TRUNCATE);`
   - `VACUUM INTO '<db_path>.bak-assetpool-<ts>';`
   - 备份路径打日志；失败则中止迁移并返回可读错误（不带着未备份的风险改库）。
3. 单事务内执行：
   - 建 `devices` / `import_batches` / `assets` / `carriers` / `schema_migrations`；
   - `ensure_columns` 补 `sources`、`media` 新列与索引；
   - 创建设备默认行：`本机（macOS）`（`platform='macos'`）；
   - 回填 `assets`：
     ```sql
     INSERT OR IGNORE INTO assets(content_hash, kind, phash, created_at)
     SELECT CASE WHEN content_hash = '' THEN 'legacy:' || id ELSE content_hash END,
            MIN(kind), MAX(phash), ?
     FROM media
     GROUP BY CASE WHEN content_hash = '' THEN 'legacy:' || id ELSE content_hash END;
     ```
   - 回填 `media.asset_id`（按同一 hash 表达式关联）；
   - 回填 `carriers`：每行 media 一条，`locator=media.path`、`locator_kind='path'`、`cached_path=media.path`、`availability='local'`、`source_id=media.source_id`、`device_id=默认设备`、`meta_json='{}'`；同一 `asset_id` 中最小 `media.id` 的 `is_primary=1`，其余 0；
   - 回填 `sources.fingerprint`：按 `(kind, root_path, url, remote_path)` 分组，只写每组最小 id；其余保持 NULL；
   - 写 `schema_migrations('asset_pool_v1', now)`。
4. 失败自动回滚事务，不写迁移记录；下次启动可重试。

### 4.2 幂等与兼容性

- 迁移只跑一次；重复运行返回 OK 且不产生新行。
- 旧版本代码打开迁移后的库：
  - 新版照常构造 handle；
  - 新增列可空/有默认，旧的 `INSERT INTO media(...)` 显式列名不受影响；
  - 新增表不被旧代码查询，无影响。
- 回滚代码不需要还原数据库；备份只作为保险。
- 大库（10 万张）迁移预计在数秒级：纯 SQL 批量 `INSERT ... SELECT` + 两个索引；不做逐行循环哈希。

### 4.3 新库

新库也走同一迁移流程（空表直接建表、写 `asset_pool_v1`），保证新老库结构一致。

---

## 五、导入架构：SourceProvider

### 5.1 位置与接口

新增：

```text
src-tauri/src/source/
  mod.rs       # 接口、能力、注册表、统一导入编排
  folder.rs    # 本地文件夹 / QQ·微信导出目录
  photos.rs    # macOS 照片图库（osxphotos + 直扫兜底）
  webdav_provider.rs  # 包装现有 webdav.rs 客户端
```

现有 `src-tauri/src/webdav.rs` 保留为底层协议客户端（PROPFIND/GET），不合并进 provider。

```rust
#[derive(Debug, Clone, Copy, Serialize)]
pub enum Capability {
    List,          // 能列目录/变更
    Metadata,      // 能返回拍摄时间/来源元数据
    Incremental,   // 支持 cursor 增量
    Reference,     // 原文件可原地只读引用，无需复制
    Thumb,         // 能生成/缓存缩略图
    Original,      // 能按需取到原片
    Remote,        // 原片可能在远端，本地不一定有
}

#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub locator: String,
    pub locator_kind: &'static str, // path | photos_uuid | dav_path
    pub cached_path: Option<PathBuf>, // 本地可读路径（本地/已暂存时）
    pub size_bytes: i64,
    pub mtime: Option<i64>,
    pub etag: Option<String>,
    pub time_hint: Option<i64>,
    pub metadata: EntryMetadata,
    pub meta_json: serde_json::Value,
}

pub struct EntryMetadata {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub software: Option<String>,
    pub exif_offset_min: Option<i64>,
    pub gps_lat: Option<f64>,
    pub gps_lon: Option<f64>,
}

pub trait SourceProvider: Send + Sync {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> &'static [Capability];
    fn fingerprint(&self) -> String;

    fn test(&self) -> Result<(), String>;

    /// 列出待处理条目。cursor 为上次成功后的游标。
    fn list(
        &self,
        cursor: Option<&str>,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<ListResult, String>;

    /// 确保这个条目在本地可读（本地/图库返回已有路径；WebDAV 下载到 staging）
    fn materialize(
        &self,
        entry: &SourceEntry,
        staging_dir: &Path,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<PathBuf, String>;
}
```

### 5.2 统一导入编排（`source::import`）

替换 `commands.rs` 里 `import_folder` / `import_photos_library` / `rescan_source` 的重复流程：

1. `guard_scan`；
2. `spawn_blocking` 开独立连接；
3. `provider.test()`；
4. `find_or_create_source(conn, &provider)`（按 fingerprint）；
5. `create import_batch`（记录 cursor_before）；
6. `provider.list(cursor)`；
7. 对每个条目 `materialize`（本地/图库直接返回路径；WebDAV 在循环内检查 `should_stop` 并更新暂存文件）；
8. 构造 `scanner::FileRow`（带 `locator`、`locator_kind`、`batch_id`、`device_id`、`meta`、`time_hint`）；
9. `scanner::ingest_rows`：写 media + upsert asset/carrier（同一事务块内）；
10. 收尾更新 `import_batches`（finished_at / 计数 / cursor_after）与 `sources.last_scanned/cursor`。

### 5.3 各 Provider 的实现边界（本步）

| Provider | 本步行为 | 能力标记 |
|---|---|---|
| `folder` / `qq` | 保持现有 WalkDir 扫描 + 原地引用；source 复用（不再重复 INSERT） | `list, metadata, reference, thumb, original` |
| `photos` | 默认路径；有 osxphotos 时走 osxphotos 并把可用字段写入 `meta_json`（uuid、albums、favorite、keywords、location 等，缺失即 None），同时把 EXIF Make/Model/GPS/OffsetTime 写入 `media`；无 osxphotos 回退直扫 `originals`；iCloud 未下载仍跳过并计数 | `list, metadata, reference, thumb, original` |
| `webdav` | 包装现有下载到 staging 的流程；记录远端 locator / etag / last_modified；**下载循环检查取消**；支持 cursor（沿用 size+mtime 判定，cursor 存粗粒度完成时间）；权限仍走钥匙串 | `list, metadata, incremental, thumb, original, remote` |

> 本步仍不把 WebDAV 改成「远端按需取原片」；那需要缩略图远端缓存与访问失败降级，放下一步。

### 5.4 写入 Asset / Carrier 的规则（`scanner.rs`）

在 `ingest_rows` 的每块事务里：

1. `process_file` 算出 `content_hash`（已有）。
2. 查/建 `assets`：
   ```sql
   INSERT INTO assets(content_hash, kind, phash, created_at)
   VALUES (?1, ?2, ?3, ?4)
   ON CONFLICT(content_hash) DO UPDATE SET phash = CASE WHEN excluded.phash <> '' THEN excluded.phash ELSE assets.phash END
   RETURNING id;
   ```
   （若 SQLite 版本不支持 `RETURNING` 则用 `SELECT id` 二次查询。）
3. `INSERT INTO media(...)` 保持现状（按 path upsert），并补写新列（batch_id/device_id/EXIF 元数据/asset_id）。
4. Upsert `carriers`：`ON CONFLICT(source_id, locator) DO UPDATE`，更新 cached_path、size、mtime、etag、availability、batch_id、last_seen_at；若该 asset 尚无 primary 或原 primary 不可用，则把本条设为 primary。
5. 同一 `content_hash` 的第二份物理文件：仍写自己的 `media` 行（保持现有 dup 分组与旧前端行为），但 `media.asset_id` 指向同一个 asset；`carriers` 多一条。
6. `dup_group` 逻辑先保持不变；后续再把「精确重复」从 dup 面板迁到 asset 视图。

### 5.5 元数据抽取（新增 `src-tauri/src/meta.rs`）

- 用现有 `exif` crate 读取：`Make`、`Model`、`Software`、`OffsetTimeOriginal/OffsetTime/OffsetTimeDigitized`、`GPSLatitude/GPSLongitude` 与 Ref 符号、`DateTimeOriginal/DateTimeDigitized/DateTime`。
- 仅在 `timefix::recover` 已经读文件时顺带抽取，避免重复打开大文件（或先独立实现，后续合并）。
- HEIC/AVIF 若 `exif` crate 读不到容器内 EXIF，返回 None，不报错。
- 视频暂不抽 GPS/Make/Model（后续 ffprobe/容器解析再做）。

---

## 六、前端与 API 改动（最小）

### 6.1 Rust 命令

- 现有 `import_folder` / `import_photos_library` / `import_webdav` / `rescan_source` 的签名保持不变（前端零改动也能跑）；内部改走 `source::import`。
- `list_sources` 返回增加：
  - `capabilities: string[]`（由 `sources.capabilities` 解析）
  - `deviceId: number | null`
  - `mediaCount` 改为统计 `carriers`（无 carrier 时回退统计 media）
  - `duplicateOf` 或 `isLegacyDuplicate` 标记（用于提示旧重复来源）
- `MediaItem` 增加（按单独查询回填，不动 `MEDIA_COLS`）：
  - `assetId: number | null`
  - `sourceId: number | null`
  - `deviceId: number | null`
  - `carrierCount: number`（同 asset 的 carrier 数）
- 新增可选命令（不阻塞主流程）：
  - `list_devices() -> Vec<DeviceItem>`
  - `set_device_name(id, name)`

### 6.2 前端

- `src/api.ts`：补 `SourceItem` 新字段、`MediaItem` 新字段和 `DeviceItem`。
- `src/components/ImportModal.vue`：
  - 来源管理显示设备名与能力标签（如「本地引用」「远端暂存」）；
  - 旧重复来源显示警告；
  - 照片图库页加入可选的「选择图库…」入口（默认仍是 `~/Pictures/Photos Library.photoslibrary`；实现为传 library 路径给 provider）。
- 不改网格/故事线的主交互；副本数仅在缩略图角标或详情中后续展示。

---

## 七、代码改动清单

| 文件 | 改动 |
|---|---|
| `src-tauri/src/db.rs` | 新增表 DDL、`ensure_columns` 追加列、唯一指纹索引、调用 `migrations::run` |
| `src-tauri/src/migrations.rs`（新） | `asset_pool_v1` 备份与回填迁移；幂等、事务、备份日志 |
| `src-tauri/src/asset.rs`（新） | `upsert_asset` / `upsert_carrier` / `primary_carrier` / `carrier_count` 等纯函数 + 单测 |
| `src-tauri/src/meta.rs`（新） | EXIF 元数据抽取（Make/Model/Software/OffsetTime/GPS）+ 单测 |
| `src-tauri/src/source/mod.rs`（新） | `SourceProvider` trait、`Capability`、`SourceEntry`、`import_from_source` 统一编排、`find_or_create_source`、`create_batch`、`finish_batch` |
| `src-tauri/src/source/folder.rs`（新） | 文件夹/QQ 导出目录 Provider |
| `src-tauri/src/source/photos.rs`（新） | Photos Provider（osxphotos 扩展字段解析 + 直扫回退） |
| `src-tauri/src/source/webdav_provider.rs`（新） | WebDAV Provider（包装 `webdav.rs`、取消检查、etag/last_modified、游标） |
| `src-tauri/src/scanner.rs` | `FileRow` 增加 locator/batch/device/metadata 字段；`ingest_rows` 同步写 asset/carrier；`process_file` 调 `meta`；保持旧 `scan_core` 签名或提供新入口 |
| `src-tauri/src/commands.rs` | 导入命令改为调用 `source::import`；`create_source` 改为 `find_or_create_source`；`list_sources` / `MediaItem` 新字段回填；导出/标签/相册查询不变 |
| `src-tauri/src/lib.rs` | 注册 `pub mod asset; mod migrations; mod meta; pub mod source;` 与新增命令 |
| `src-tauri/src/export.rs` / `smart.rs` / `tags.rs` / `family.rs` / `wanpack.rs` | **原则上不改 SQL 列序**；确认新增列不影响 `MEDIA_COLS` 与位置读取；`wanpack` 打包会自然带上新表（VACUUM INTO 整库快照） |
| `src/api.ts` | 类型补字段 + `listDevices` / `setDeviceName` |
| `src/components/ImportModal.vue` | 来源能力/设备/旧重复提示；可选图库路径 |
| `src-tauri/src/webdav.rs` | 保持底层客户端；如需暴露 last-modified/etag 可小改 `DavEntry`（已有 `modified`，补 `etag` 可选） |

> 注意 `smart.rs:495` 的 `ScoredMedia.score` 按下标读列；本方案不往 `MEDIA_COLS` 追加列，因此不需要改下标。若后续一定要加列，必须同步检查 `smart.rs` 与所有 `map_media_item` 调用点。

---

## 八、分期实施

### 1A：数据模型与迁移（纯后端，零行为变化）

- 建表/加列/migration 备份与回填。
- 单测：迁移幂等、旧库回填、空 hash 兜底、`media.id` 全部保留、旧代码兼容（用升级前的 SQL 查询仍可读）。
- 验收：旧真实库副本跑 `db::init` 后：
  - `SELECT COUNT(*) FROM media` 不变；
  - `SELECT COUNT(*) FROM assets` = 不同 `content_hash` 数；
  - `SELECT COUNT(*) FROM carriers` = `media` 行数；
  - decisions/tags/albums 计数不变。
- 回滚：`git revert`；新表/列保持不动（旧代码忽略）。

### 1B：Provider 抽象与导入收口（行为等价 + 元数据增强）

- 抽出 `source/`；三个现成导入与 `rescan_source` 改走统一编排；source 复用；WebDAV 下载循环补取消；
- `scanner` 写 asset/carrier/batch/device；
- `meta.rs` 抽 EXIF 额外字段；Photos 读取 osxphotos 可用字段写入 `meta_json`；
- `list_sources` / `MediaItem` 暴露新字段；`ImportModal` 展示能力/设备/重复提示与可选图库路径。
- 验收：
  - 同一文件夹连续导入两次：`SELECT COUNT(*) FROM sources` 不增；batch 增 2；
  - 同一张图复制到两个文件夹分别导入：`assets` 只有 1 行，`carriers` 2 行，两条 `media.asset_id` 相同；
  - 含 EXIF Make/Model/GPS/OffsetTime 的 JPEG：`media` 对应列非空；
  - WebDAV 导入中途点「停止」能在下载循环内停下，已下载文件保留；
  - 原有 96 个 Rust 测试全绿，新增测试全绿。

### 1C：资产视图最小可用（可选，若 1B 稳定后同一版本推进）

- `MediaItem.carrierCount` 与副本来源列表命令（`asset_carriers(asset_id)`）；
- 网格/详情显示「同一张有 N 个副本」；默认行为不变，折叠视图作为开关。
- 决策/标签/相册的跨副本合并**不在 1C 做**——需要单列方案与 dry-run。

---

## 九、验证与回滚

### 实现后必须给出的验证命令

```bash
npm run typecheck
npm run lint
npm run build
cargo test --manifest-path src-tauri/Cargo.toml
```

新增单测（建议名）：

```text
db::migration::asset_pool_backfill_is_idempotent_and_preserves_ids
db::migration::asset_pool_handles_empty_hash
source::tests::find_or_create_source_reuses_fingerprint
source::tests::folder_provider_lists_and_marks_reference
scanner::tests::duplicate_hash_files_share_asset_but_keep_carriers
meta::tests::extracts_make_model_gps_and_offset_time
```

真实库冒烟（拷贝一份库，不直接改正在用的库）：

```bash
cp ~/Library/Caches/com.wanflow.app/wanflow.db /tmp/wf-assetpool-smoke.db
# 用临时测试/命令打开 /tmp/wf-assetpool-smoke.db 跑迁移，核对：
# media 总数、assets 数、carriers 数、verdicts/tags/albums 计数
```

### 回滚

- 代码回滚：`git revert <本步提交>`（新增表/列为追加式，旧代码可直接打开迁移后的库）。
- 若迁移本身需要回退：用迁移前自动备份 `wanflow.db.bak-assetpool-<ts>`（连同启动时已 checkpoint 的 WAL）替换当前库。
- 不涉及原图；不需要重建缩略图/索引。

---

## 十、风险与待确认决策

1. **重复副本的决策归属**：两条 `media` 行共享 asset 时，现有 verdict/tag/album 仍分别挂在 media 上。1A/1B 不合并，只建立关联；后续需要明确「主副本」规则与合并预览。
2. **`media` 行数量不减少**：本步不会让网格里的重复照片立刻变少，只是数据层统一。若用户期望立刻看到「一个副本」，需要顺带做 1C 折叠 UI。
3. **Photos 元数据字段**：不同 osxphotos 版本 JSON 字段可能变化；实现要按字段存在性兼容解析，不做强依赖。
4. **WebDAV 仍占用本地 cache**：本步只补 Provider 接口与取消，不改变暂存策略；如需「只索引不下载」应在第二步引入远端缩略图缓存与可用性降级。
5. **旧重复来源**：迁移不自动删除/合并旧 source；是否要在 UI 里提供「合并重复来源」命令，待实现时确认。
6. **备份策略**：迁移前 `VACUUM INTO` 备份会占用一份库大小的临时空间；如果空间不足要中止迁移并提示，不强行继续。

---

## 十一、后续步骤衔接

- **第 2 步**：Photos 完整元数据、人物筛选接入 `ListQuery`、项目/智能项目容器、WebDAV/NAS 远端引用式。
- **第 3 步**：`time_evidence` + 设备时钟偏移 + 同场景对齐 + 待确认时间队列。
- **第 4 步**：`project → print_pack / photo_book_pdf / gallery_html / online_gallery` 交付管线。
- **第 5 步**：CRDT 协同、加密库、远端部署。
