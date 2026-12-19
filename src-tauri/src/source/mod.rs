//! 统一来源抽象与导入编排（v0.3.1 1B）。
//! 所有导入入口只负责构造 Provider，然后交给 `import_from_source`；
//! 来源复用、批次、素材/副本关联与游标都在这里收口。

pub mod folder;
pub mod photos;
pub mod webdav_provider;

use crate::meta::ExifMeta;
use crate::scanner::{self, FileRow};
use crate::state::ScanSummary;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Capability {
    /// 能列目录/变更
    List,
    /// 能返回拍摄时间/来源元数据
    Metadata,
    /// 支持 cursor 增量
    Incremental,
    /// 原文件可原地只读引用，无需复制
    Reference,
    /// 能生成/缓存缩略图
    Thumb,
    /// 能按需取到原片
    Original,
    /// 原片可能在远端，本地不一定有
    Remote,
}

impl Capability {
    pub fn as_str(self) -> &'static str {
        match self {
            Capability::List => "list",
            Capability::Metadata => "metadata",
            Capability::Incremental => "incremental",
            Capability::Reference => "reference",
            Capability::Thumb => "thumb",
            Capability::Original => "original",
            Capability::Remote => "remote",
        }
    }
}

pub fn join_capabilities(caps: &[Capability]) -> String {
    caps.iter()
        .map(|c| c.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// 解析 `sources.capabilities` 存储串给前端展示。
pub fn parse_capabilities(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub type EntryMetadata = ExifMeta;

#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub locator: String,
    pub locator_kind: &'static str,
    /// 本地可读路径（本地/已暂存时）
    pub cached_path: Option<PathBuf>,
    pub size_bytes: i64,
    pub mtime: Option<i64>,
    pub etag: Option<String>,
    pub time_hint: Option<i64>,
    pub metadata: EntryMetadata,
    pub meta_json: Value,
}

#[derive(Debug, Clone)]
pub struct ListResult {
    pub entries: Vec<SourceEntry>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SourceFields {
    pub label: String,
    pub root_path: Option<String>,
    pub url: Option<String>,
    pub username: Option<String>,
    pub remote_path: Option<String>,
    pub timezone_hint: Option<String>,
    pub meta_json: Value,
}

pub trait SourceProvider: Send + Sync {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> &'static [Capability];
    fn fingerprint(&self) -> String;
    /// 建/复用 sources 行所需的来源字段（kind 由 `kind()` 提供）。
    fn source_fields(&self) -> SourceFields;

    /// WebDAV 等需要 source_id 才能确定暂存目录；默认按通用规则生成。
    fn staging_dir(&self, cache_dir: &Path, source_id: i64) -> PathBuf {
        cache_dir.join("staging").join(source_id.to_string())
    }

    /// 来源行就绪后的回调（WebDAV 用它更新 staging_path、写钥匙串）。
    fn on_source_ready(
        &self,
        _conn: &Connection,
        _source_id: i64,
        _staging_dir: &Path,
    ) -> Result<(), String> {
        Ok(())
    }

    fn test(&self) -> Result<(), String>;

    /// 列出待处理条目。cursor 为上次成功后的游标。
    fn list(
        &self,
        cursor: Option<&str>,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<ListResult, String>;

    /// 确保这个条目在本地可读（本地/图库返回已有路径；WebDAV 下载到 staging）。
    fn materialize(
        &self,
        entry: &SourceEntry,
        staging_dir: &Path,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<PathBuf, String>;
}

impl Default for SourceFields {
    fn default() -> Self {
        Self {
            label: String::new(),
            root_path: None,
            url: None,
            username: None,
            remote_path: None,
            timezone_hint: None,
            meta_json: Value::Object(Default::default()),
        }
    }
}

fn meta_json_string(v: &Value) -> String {
    if v.is_null() {
        "{}".to_string()
    } else {
        v.to_string()
    }
}

/// 按 fingerprint 复用已有来源；找不到则新建。旧的重复来源（fingerprint 为 NULL）
/// 若指纹一致也会被认领，避免再次导入时又多出一行。
pub fn find_or_create_source(
    conn: &Connection,
    provider: &dyn SourceProvider,
    label_override: Option<&str>,
) -> Result<i64, String> {
    let fp = provider.fingerprint();
    let caps = join_capabilities(provider.capabilities());
    let fields = provider.source_fields();
    let default_device = crate::migrations::default_device_id(conn).ok();

    if let Some(id) = find_source_by_fingerprint(conn, &fp)? {
        conn.execute(
            "UPDATE sources SET capabilities = ?1, device_id = COALESCE(device_id, ?2) WHERE id = ?3",
            params![caps, default_device, id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(id);
    }

    if let Some(id) = find_legacy_source_by_computed_fingerprint(conn, &fp)? {
        conn.execute(
            "UPDATE sources SET fingerprint = ?1, capabilities = ?2,
                    device_id = COALESCE(device_id, ?3)
             WHERE id = ?4",
            params![fp, caps, default_device, id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(id);
    }

    let label = label_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(fields.label);
    let now = crate::db::now_secs();
    let insert = conn.execute(
        "INSERT INTO sources(
            kind, label, root_path, url, username, remote_path, staging_path,
            last_scanned, created_at, fingerprint, capabilities, cursor,
            device_id, timezone_hint, meta_json
         )
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7, ?8, ?9, NULL, ?10, ?11, ?12)",
        params![
            provider.kind(),
            label,
            fields.root_path,
            fields.url,
            fields.username,
            fields.remote_path,
            now,
            fp,
            caps,
            default_device,
            fields.timezone_hint,
            meta_json_string(&fields.meta_json),
        ],
    );
    match insert {
        Ok(_) => Ok(conn.last_insert_rowid()),
        Err(e) => {
            // 并发或旧数据冲突时再查一次指纹
            if let Some(id) = find_source_by_fingerprint(conn, &fp)? {
                Ok(id)
            } else {
                Err(e.to_string())
            }
        }
    }
}

fn find_source_by_fingerprint(conn: &Connection, fp: &str) -> Result<Option<i64>, String> {
    conn.query_row("SELECT id FROM sources WHERE fingerprint = ?1", [fp], |r| {
        r.get(0)
    })
    .optional()
    .map_err(|e| e.to_string())
}

fn find_legacy_source_by_computed_fingerprint(
    conn: &Connection,
    fp: &str,
) -> Result<Option<i64>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, root_path, url, username, remote_path
             FROM sources WHERE fingerprint IS NULL ORDER BY id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        let computed = crate::migrations::source_fingerprint(
            &row.1,
            row.2.as_deref(),
            row.3.as_deref(),
            row.4.as_deref(),
            row.5.as_deref(),
        );
        if computed == fp {
            return Ok(Some(row.0));
        }
    }
    Ok(None)
}

fn bind_existing_source(
    conn: &Connection,
    provider: &dyn SourceProvider,
    source_id: i64,
) -> Result<(), String> {
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sources WHERE id = ?1",
            [source_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if exists == 0 {
        return Err("来源不存在".into());
    }
    let caps = join_capabilities(provider.capabilities());
    let default_device = crate::migrations::default_device_id(conn).ok();
    conn.execute(
        "UPDATE sources SET capabilities = ?1, device_id = COALESCE(device_id, ?2) WHERE id = ?3",
        params![caps, default_device, source_id],
    )
    .map_err(|e| e.to_string())?;
    // 旧重复来源（fingerprint 为 NULL）在重新同步时补齐指纹；若有冲突保持 NULL。
    let fp = provider.fingerprint();
    let conflict: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sources WHERE fingerprint = ?1 AND id <> ?2)",
            params![fp, source_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !conflict {
        conn.execute(
            "UPDATE sources SET fingerprint = ?1 WHERE id = ?2 AND fingerprint IS NULL",
            params![fp, source_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn create_batch(
    conn: &Connection,
    source_id: i64,
    device_id: Option<i64>,
    kind: &str,
    cursor_before: Option<&str>,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO import_batches(source_id, device_id, kind, started_at, cursor_before)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            source_id,
            device_id,
            kind,
            crate::db::now_secs(),
            cursor_before
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub fn finish_batch(
    conn: &Connection,
    batch_id: i64,
    summary: &ScanSummary,
    cursor_after: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE import_batches SET
            finished_at = ?1, inserted = ?2, unchanged = ?3, failed = ?4, cursor_after = ?5
         WHERE id = ?6",
        params![
            crate::db::now_secs(),
            summary.inserted as i64,
            summary.unchanged as i64,
            summary.failed as i64,
            cursor_after,
            batch_id
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn abort_batch(conn: &Connection, batch_id: i64) {
    let _ = conn.execute(
        "UPDATE import_batches SET finished_at = ?1 WHERE id = ?2 AND finished_at IS NULL",
        params![crate::db::now_secs(), batch_id],
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStage {
    List,
    Materialize,
    Process,
}

pub struct ImportOptions<'a> {
    /// 重新同步已有来源时传入；普通导入为 None（按 fingerprint 复用/新建）。
    pub source_id: Option<i64>,
    pub label: Option<String>,
    pub progress: &'a dyn Fn(ImportStage, usize, usize, &str),
    pub should_stop: &'a dyn Fn() -> bool,
}

/// 统一导入编排：test → 来源复用/绑定 → batch → list → materialize → 入库 → 收尾。
pub fn import_from_source(
    conn: &mut Connection,
    cache_dir: &Path,
    provider: &dyn SourceProvider,
    opts: ImportOptions<'_>,
) -> Result<ScanSummary, String> {
    provider.test()?;

    let source_id = match opts.source_id {
        Some(id) => {
            bind_existing_source(conn, provider, id)?;
            id
        }
        None => find_or_create_source(conn, provider, opts.label.as_deref())?,
    };
    let staging_dir = provider.staging_dir(cache_dir, source_id);
    provider.on_source_ready(conn, source_id, &staging_dir)?;

    let default_device = crate::migrations::default_device_id(conn).map_err(|e| e.to_string())?;
    let device_id: i64 = conn
        .query_row(
            "SELECT COALESCE(device_id, ?1) FROM sources WHERE id = ?2",
            params![default_device, source_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE sources SET device_id = COALESCE(device_id, ?1) WHERE id = ?2",
        params![device_id, source_id],
    )
    .map_err(|e| e.to_string())?;

    let cursor_before: Option<String> = conn
        .query_row(
            "SELECT cursor FROM sources WHERE id = ?1",
            [source_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .flatten();

    let batch_id = create_batch(
        conn,
        source_id,
        Some(device_id),
        provider.kind(),
        cursor_before.as_deref(),
    )?;

    let list_progress = |done: usize, total: usize, current: &str| {
        (opts.progress)(ImportStage::List, done, total, current);
    };
    let list = match provider.list(cursor_before.as_deref(), &list_progress, opts.should_stop) {
        Ok(list) => list,
        Err(e) => {
            abort_batch(conn, batch_id);
            return Err(e);
        }
    };

    let total = list.entries.len();
    let mut files: Vec<FileRow> = Vec::with_capacity(total);
    let mut stopped_during_materialize = (opts.should_stop)();
    let item_progress = |done: usize, total: usize, current: &str| {
        (opts.progress)(ImportStage::Materialize, done, total, current);
    };
    for (i, entry) in list.entries.iter().enumerate() {
        if (opts.should_stop)() {
            stopped_during_materialize = true;
            break;
        }
        (opts.progress)(ImportStage::Materialize, i + 1, total, &entry.locator);
        let path = match provider.materialize(entry, &staging_dir, &item_progress, opts.should_stop)
        {
            Ok(p) => p,
            Err(e) => {
                abort_batch(conn, batch_id);
                return Err(e);
            }
        };
        let Some(mut row) = scanner::file_row(path) else {
            continue;
        };
        row.locator = entry.locator.clone();
        row.locator_kind = if entry.locator_kind.is_empty() {
            "path".into()
        } else {
            entry.locator_kind.to_string()
        };
        row.etag = entry.etag.clone();
        row.batch_id = Some(batch_id);
        row.device_id = Some(device_id);
        row.time_hint = entry.time_hint;
        row.metadata = entry.metadata.clone();
        row.meta_json = meta_json_string(&entry.meta_json);
        files.push(row);
    }

    let thumb_dir = cache_dir.join("thumbs");
    let _ = std::fs::create_dir_all(&thumb_dir);
    let scan_progress = |done: usize, total: usize, current: &str| {
        (opts.progress)(ImportStage::Process, done, total, current);
    };
    let mut summary = scanner::ingest_rows(
        conn,
        files,
        &thumb_dir,
        &scan_progress,
        opts.should_stop,
        Some(source_id),
    );
    if stopped_during_materialize && !summary.cancelled {
        summary.cancelled = true;
    }

    // 取消时游标不前进，避免下次漏掉还没处理完的远端文件。
    let cursor_after = if summary.cancelled {
        None
    } else {
        list.cursor.as_deref()
    };
    finish_batch(conn, batch_id, &summary, cursor_after)?;
    conn.execute(
        "UPDATE sources SET
            last_scanned = ?1,
            cursor = COALESCE(?2, cursor)
         WHERE id = ?3",
        params![crate::db::now_secs(), cursor_after, source_id],
    )
    .map_err(|e| e.to_string())?;

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::folder::FolderProvider;

    fn write_image(path: &Path, seed: u8) {
        let img =
            image::RgbImage::from_pixel(24, 24, image::Rgb([seed, seed.wrapping_mul(3), 180]));
        image::DynamicImage::ImageRgb8(img).save(path).unwrap();
    }

    #[test]
    fn find_or_create_source_reuses_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        let conn = crate::db::init(&dir.path().join("t.db")).unwrap();
        let provider = FolderProvider::new("folder", media.clone(), "照片".into()).unwrap();

        let id1 = find_or_create_source(&conn, &provider, None).unwrap();
        let id2 = find_or_create_source(&conn, &provider, None).unwrap();
        assert_eq!(id1, id2, "同一路径重复导入应复用来源行");

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sources", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let (fp, caps, device): (Option<String>, String, Option<i64>) = conn
            .query_row(
                "SELECT fingerprint, capabilities, device_id FROM sources WHERE id = ?1",
                [id1],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(fp.as_deref(), Some(provider.fingerprint().as_str()));
        assert!(caps.contains("reference"));
        assert!(device.is_some());

        // 同目录但不同来源类型是不同来源
        let qq = FolderProvider::new("qq", media.clone(), "QQ".into()).unwrap();
        let id3 = find_or_create_source(&conn, &qq, None).unwrap();
        assert_ne!(id1, id3);
    }

    #[test]
    fn folder_provider_lists_and_marks_reference() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        write_image(&media.join("a.jpg"), 12);
        std::fs::write(media.join("notes.txt"), b"not media").unwrap();

        let provider = FolderProvider::new("folder", media.clone(), "照片".into()).unwrap();
        assert!(provider.capabilities().contains(&Capability::Reference));
        assert!(provider.capabilities().contains(&Capability::Original));
        let list = provider.list(None, &|_, _, _| {}, &|| false).unwrap();
        assert_eq!(list.entries.len(), 1);
        let entry = &list.entries[0];
        assert_eq!(entry.locator_kind, "path");
        assert_eq!(entry.locator, media.join("a.jpg").to_string_lossy());
        assert!(entry.cached_path.as_ref().unwrap().is_file());
        let local = provider
            .materialize(entry, &dir.path().join("staging"), &|_, _, _| {}, &|| false)
            .unwrap();
        assert_eq!(local, media.join("a.jpg"));
    }

    #[test]
    fn duplicate_hash_files_share_asset_but_keep_carriers() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        let p1 = media.join("a.jpg");
        write_image(&p1, 33);
        let same = std::fs::read(&p1).unwrap();
        std::fs::write(media.join("copy.jpg"), &same).unwrap();

        let db_path = dir.path().join("t.db");
        let mut conn = crate::db::init(&db_path).unwrap();
        let cache = dir.path().join("cache");
        let provider = FolderProvider::new("folder", media.clone(), "照片".into()).unwrap();
        let summary = import_from_source(
            &mut conn,
            &cache,
            &provider,
            ImportOptions {
                source_id: None,
                label: Some("照片".into()),
                progress: &|_, _, _, _| {},
                should_stop: &|| false,
            },
        )
        .unwrap();
        assert_eq!(summary.inserted, 2);
        assert_eq!(summary.failed, 0);

        let assets: i64 = conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
            .unwrap();
        let carriers: i64 = conn
            .query_row("SELECT COUNT(*) FROM carriers", [], |r| r.get(0))
            .unwrap();
        let media_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
            .unwrap();
        let primaries: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM carriers WHERE is_primary = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let asset_ids: i64 = conn
            .query_row(
                "SELECT COUNT(DISTINCT asset_id) FROM media WHERE asset_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(assets, 1, "相同内容共享一个逻辑素材");
        assert_eq!(carriers, 2, "两份物理副本各自保留 carrier");
        assert_eq!(media_rows, 2, "旧前端仍按 media 行展示");
        assert_eq!(primaries, 1, "每个 asset 只有一个 primary");
        assert_eq!(asset_ids, 1);
        let primary_media: i64 = conn
            .query_row(
                "SELECT media_id FROM carriers WHERE is_primary = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let min_media: i64 = conn
            .query_row("SELECT MIN(id) FROM media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(primary_media, min_media);

        let (finished, inserted, unchanged): (Option<i64>, i64, i64) = conn
            .query_row(
                "SELECT finished_at, inserted, unchanged FROM import_batches ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert!(finished.is_some());
        assert_eq!((inserted, unchanged), (2, 0));
        let last_scanned: Option<i64> = conn
            .query_row(
                "SELECT last_scanned FROM sources ORDER BY id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(last_scanned.is_some());

        // 再次导入同一来源：复用 source，不新增来源/批次行以外的东西
        let again = import_from_source(
            &mut conn,
            &cache,
            &provider,
            ImportOptions {
                source_id: None,
                label: Some("照片".into()),
                progress: &|_, _, _, _| {},
                should_stop: &|| false,
            },
        )
        .unwrap();
        assert_eq!(again.unchanged, 2);
        let sources: i64 = conn
            .query_row("SELECT COUNT(*) FROM sources", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sources, 1);
        let batches: i64 = conn
            .query_row("SELECT COUNT(*) FROM import_batches", [], |r| r.get(0))
            .unwrap();
        assert_eq!(batches, 2);
    }
}
