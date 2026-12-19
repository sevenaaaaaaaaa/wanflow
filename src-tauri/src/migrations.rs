//! v0.3.1 统一素材池迁移（asset_pool_v1）。
//!
//! 只做追加式回填：assets / carriers / devices / import_batches / schema_migrations
//! 以及 sources / media 的新列，不删改既有数据；旧代码忽略新表新列仍可打开新库。
//! 迁移前对已有 media 数据的库做一次 `VACUUM INTO` 备份；整个回填在单个事务内完成。

use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const ASSET_POOL_V1: &str = "asset_pool_v1";

/// 执行全部待应用迁移。幂等：已应用则直接返回。
pub fn run(conn: &mut Connection, db_path: &Path) -> rusqlite::Result<()> {
    if is_applied(conn)? {
        return Ok(());
    }

    let media_count: i64 = conn.query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))?;
    if media_count > 0 && can_backup(db_path) {
        backup_before_migration(conn, db_path)?;
    }

    let tx = conn.transaction()?;
    let now = crate::db::now_secs();
    let default_device = default_device_id(&tx)?;
    backfill_assets_and_carriers(&tx, now, default_device)?;
    backfill_source_fingerprints(&tx)?;
    tx.execute(
        "INSERT INTO schema_migrations(name, applied_at) VALUES (?1, ?2)",
        params![ASSET_POOL_V1, now],
    )?;
    tx.commit()?;
    Ok(())
}

fn is_applied(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE name = ?1)",
        [ASSET_POOL_V1],
        |r| r.get(0),
    )
}

fn can_backup(db_path: &Path) -> bool {
    let raw = db_path.to_string_lossy();
    if raw.is_empty() || raw == ":memory:" {
        return false;
    }
    db_path
        .parent()
        .map(|p| p.as_os_str().is_empty() || p.exists())
        .unwrap_or(false)
}

fn backup_before_migration(conn: &Connection, db_path: &Path) -> rusqlite::Result<PathBuf> {
    // 先 checkpoint 把 WAL 里已提交的内容并回主库，再对一致快照做 VACUUM INTO。
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    let backup = unique_backup_path(db_path);
    let escaped = backup.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}';"))?;
    eprintln!("[migrate] 已备份旧库到 {}", backup.display());
    Ok(backup)
}

fn unique_backup_path(db_path: &Path) -> PathBuf {
    let ts = crate::db::now_secs();
    let base = format!("{}.bak-assetpool-{ts}", db_path.to_string_lossy());
    let mut candidate = PathBuf::from(&base);
    let mut i = 1;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{base}-{i}"));
        i += 1;
    }
    candidate
}

fn default_device_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "本机（macOS）"
    } else if cfg!(target_os = "windows") {
        "本机（Windows）"
    } else {
        "本机（Linux）"
    }
}

/// 迁移只跑一次；若库里已有设备（例如以后重跑），复用最早的一条。
pub fn default_device_id(conn: &Connection) -> rusqlite::Result<i64> {
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM devices ORDER BY id LIMIT 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO devices(name, platform, created_at) VALUES (?1, ?2, ?3)",
        params![default_device_name(), std::env::consts::OS, crate::db::now_secs()],
    )?;
    Ok(conn.last_insert_rowid())
}

fn backfill_assets_and_carriers(
    tx: &rusqlite::Transaction<'_>,
    now: i64,
    default_device_id: i64,
) -> rusqlite::Result<()> {
    // 同一 content_hash 只建一条 asset；空 hash 用 legacy:<media.id> 兜底，避免误并。
    tx.execute(
        "INSERT OR IGNORE INTO assets(content_hash, kind, phash, created_at)
         SELECT CASE WHEN content_hash = '' THEN 'legacy:' || id ELSE content_hash END,
                kind, phash, ?1
         FROM media
         ORDER BY id",
        params![now],
    )?;

    tx.execute(
        "UPDATE media SET asset_id = (
            SELECT a.id FROM assets a
            WHERE a.content_hash = CASE
                WHEN media.content_hash = '' THEN 'legacy:' || media.id
                ELSE media.content_hash
            END
        )",
        [],
    )?;

    tx.execute(
        "INSERT OR IGNORE INTO carriers(
            asset_id, source_id, media_id, locator, locator_kind, cached_path,
            size_bytes, mtime, availability, is_primary, device_id, last_seen_at, meta_json
         )
         SELECT m.asset_id, m.source_id, m.id, m.path, 'path', m.path,
                m.size_bytes, m.mtime, 'local',
                CASE WHEN m.id = (
                    SELECT MIN(m2.id) FROM media m2 WHERE m2.asset_id = m.asset_id
                ) THEN 1 ELSE 0 END,
                ?1, m.scanned_at, '{}'
         FROM media m
         WHERE m.asset_id IS NOT NULL
         ORDER BY m.id",
        params![default_device_id],
    )?;

    Ok(())
}

fn backfill_source_fingerprints(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let rows: Vec<(
        i64,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = {
        let mut stmt = tx.prepare(
            "SELECT id, kind, root_path, url, username, remote_path FROM sources ORDER BY id",
        )?;
        let mapped = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        mapped.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut seen: HashSet<String> = HashSet::new();
    for (id, kind, root, url, username, remote) in rows {
        let fp = source_fingerprint(
            &kind,
            root.as_deref(),
            url.as_deref(),
            username.as_deref(),
            remote.as_deref(),
        );
        // 历史重复来源只给最早一条写指纹，其余保持 NULL（不自动删除，交给 UI 提示）。
        if seen.insert(fp.clone()) {
            tx.execute(
                "UPDATE sources SET fingerprint = ?1 WHERE id = ?2",
                params![fp, id],
            )?;
        }
    }
    Ok(())
}

/// 来源身份指纹：folder/qq/photos 用规范化的根路径；webdav 用 URL + 用户名 + 远端目录。
pub fn source_fingerprint(
    kind: &str,
    root_path: Option<&str>,
    url: Option<&str>,
    username: Option<&str>,
    remote_path: Option<&str>,
) -> String {
    match kind {
        "folder" | "qq" | "photos" | "mobile" => {
            let raw = root_path.unwrap_or("").trim();
            format!("{kind}:{}", canonical_or_trimmed(raw))
        }
        "webdav" => {
            let url_norm = url.unwrap_or("").trim().trim_end_matches('/');
            let user = username.unwrap_or("").trim();
            let remote = remote_path.unwrap_or("").trim().trim_matches('/');
            format!("webdav:{url_norm}|{user}|{remote}")
        }
        other => {
            let raw = root_path.or(url).unwrap_or("").trim();
            format!("{other}:{}", canonical_or_trimmed(raw))
        }
    }
}

fn canonical_or_trimmed(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    match std::fs::canonicalize(raw) {
        Ok(p) => trim_trailing_slash(&p.to_string_lossy()),
        Err(_) => trim_trailing_slash(raw),
    }
}

fn trim_trailing_slash(s: &str) -> String {
    // 保留 POSIX 根目录 / 与 Windows 盘符根目录（如 C:\），其余去掉尾部分隔符。
    if s == "/" || (s.len() == 3 && s.as_bytes()[1] == b':' && matches!(s.as_bytes()[2], b'/' | b'\\')) {
        s.to_string()
    } else {
        s.trim_end_matches(['/', '\\']).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::path::PathBuf;

    fn legacy_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE media(
                id INTEGER PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                filename TEXT NOT NULL,
                ext TEXT NOT NULL,
                kind TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                mtime INTEGER NOT NULL,
                content_hash TEXT NOT NULL,
                phash TEXT NOT NULL DEFAULT '',
                base_time INTEGER NOT NULL,
                time_source TEXT NOT NULL,
                time_confidence INTEGER NOT NULL DEFAULT 0,
                width INTEGER,
                height INTEGER,
                thumb TEXT,
                preview TEXT,
                dup_group INTEGER,
                scanned_at INTEGER NOT NULL
            );
            CREATE TABLE sources(
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                label TEXT NOT NULL,
                root_path TEXT,
                url TEXT,
                username TEXT,
                remote_path TEXT,
                staging_path TEXT,
                last_scanned INTEGER,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE actions(
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL,
                label TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                undone INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE verdicts(
                id INTEGER PRIMARY KEY,
                action_id INTEGER NOT NULL REFERENCES actions(id),
                media_id INTEGER NOT NULL REFERENCES media(id),
                decision TEXT,
                stars INTEGER
            );
            INSERT INTO sources(id, kind, label, root_path, url, username, remote_path, created_at)
            VALUES
                (1, 'folder', '照片', '/tmp/photos', NULL, NULL, NULL, 0),
                (2, 'folder', '照片重复导入', '/tmp/photos/', NULL, NULL, NULL, 0),
                (3, 'webdav', '网盘', NULL, 'https://dav.example.com/dav/', 'alice', 'photos/', 0);
            INSERT INTO media(id, path, filename, ext, kind, size_bytes, mtime, content_hash, phash,
                              base_time, time_source, time_confidence, scanned_at)
            VALUES
                (1, '/tmp/photos/a.jpg', 'a.jpg', 'jpg', 'image', 100, 1, 'h1', 'p1', 1000, 'EXIF 拍摄时间', 3, 10),
                (2, '/tmp/backup/a.jpg', 'a.jpg', 'jpg', 'image', 100, 1, 'h1', 'p1', 1000, 'EXIF 拍摄时间', 3, 11),
                (3, '/tmp/photos/b.jpg', 'b.jpg', 'jpg', 'image', 200, 2, 'h2', '', 2000, '文件名时间', 1, 12),
                (4, '/tmp/photos/c.jpg', 'c.jpg', 'jpg', 'image', 300, 3, '', '', 3000, '文件修改时间', 0, 13);
            INSERT INTO actions(id, kind, label, created_at, undone) VALUES (1, 'decide', '保留 1 张', 1, 0);
            INSERT INTO verdicts(id, action_id, media_id, decision, stars) VALUES (1, 1, 1, 'keep', 5);",
        )
        .unwrap();
        // 老库没有 source_id 列，需要手动补（模拟 v0.2.x 已升级后的老库）
        conn.execute("ALTER TABLE media ADD COLUMN source_id INTEGER", [])
            .unwrap();
        conn.execute(
            "UPDATE media SET source_id = CASE WHEN id = 2 THEN 2 WHEN id = 4 THEN NULL ELSE 1 END",
            [],
        )
        .unwrap();
    }

    fn backup_files(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().contains(".bak-assetpool-"))
                    .unwrap_or(false)
            })
            .collect()
    }

    #[test]
    fn asset_pool_backfill_is_idempotent_and_preserves_ids() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("wanflow.db");
        legacy_db(&db);

        {
            let conn = crate::db::init(&db).unwrap();
            let media: i64 = conn
                .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
                .unwrap();
            assert_eq!(media, 4);
            let ids: Vec<i64> = {
                let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
                let rows = stmt.query_map([], |r| r.get(0)).unwrap();
                rows.flatten().collect()
            };
            assert_eq!(ids, vec![1, 2, 3, 4]);

            let verdict: (i64, String, i64) = conn
                .query_row(
                    "SELECT media_id, decision, stars FROM verdicts WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(verdict, (1, "keep".into(), 5));

            let assets: i64 = conn
                .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
                .unwrap();
            assert_eq!(assets, 3, "h1 两条共用一条 asset，h2 一条，空 hash 一条");
            let carriers: i64 = conn
                .query_row("SELECT COUNT(*) FROM carriers", [], |r| r.get(0))
                .unwrap();
            assert_eq!(carriers, 4);

            let a1: i64 = conn
                .query_row("SELECT asset_id FROM media WHERE id = 1", [], |r| r.get(0))
                .unwrap();
            let a2: i64 = conn
                .query_row("SELECT asset_id FROM media WHERE id = 2", [], |r| r.get(0))
                .unwrap();
            assert_eq!(a1, a2, "重复内容共享同一 asset");
            let a4: Option<i64> = conn
                .query_row("SELECT asset_id FROM media WHERE id = 4", [], |r| r.get(0))
                .unwrap();
            assert!(a4.is_some(), "空 hash 也要有 legacy asset");

            let primary: Vec<i64> = {
                let mut stmt = conn
                    .prepare("SELECT media_id FROM carriers WHERE is_primary = 1 ORDER BY media_id")
                    .unwrap();
                let rows = stmt.query_map([], |r| r.get(0)).unwrap();
                rows.flatten().collect()
            };
            assert_eq!(primary, vec![1, 3, 4], "同 asset 取最小 media.id 为主副本");

            let devices: i64 = conn
                .query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
                .unwrap();
            assert_eq!(devices, 1);
            let carrier_devices: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM carriers WHERE device_id IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(carrier_devices, 4);

            let fp1: Option<String> = conn
                .query_row("SELECT fingerprint FROM sources WHERE id = 1", [], |r| {
                    r.get(0)
                })
                .unwrap();
            let fp2: Option<String> = conn
                .query_row("SELECT fingerprint FROM sources WHERE id = 2", [], |r| {
                    r.get(0)
                })
                .unwrap();
            let fp3: Option<String> = conn
                .query_row("SELECT fingerprint FROM sources WHERE id = 3", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(fp1.as_deref(), Some("folder:/tmp/photos"));
            assert_eq!(fp2, None, "历史重复来源不自动合并");
            assert_eq!(
                fp3.as_deref(),
                Some("webdav:https://dav.example.com/dav|alice|photos")
            );

            let applied: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM schema_migrations WHERE name = ?1",
                    [ASSET_POOL_V1],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(applied, 1);
        }

        assert_eq!(backup_files(dir.path()).len(), 1, "迁移前应有一份备份");

        // 再开一次库：迁移不重跑、计数不变、不产生第二份备份
        {
            let conn = crate::db::init(&db).unwrap();
            let assets: i64 = conn
                .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))
                .unwrap();
            let carriers: i64 = conn
                .query_row("SELECT COUNT(*) FROM carriers", [], |r| r.get(0))
                .unwrap();
            let devices: i64 = conn
                .query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
                .unwrap();
            assert_eq!((assets, carriers, devices), (3, 4, 1));
        }
        assert_eq!(backup_files(dir.path()).len(), 1, "重复打开不应再备份");
    }

    #[test]
    fn fresh_db_records_migration_without_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("wanflow.db");
        let conn = crate::db::init(&db).unwrap();
        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE name = ?1",
                [ASSET_POOL_V1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1);
        let devices: i64 = conn
            .query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(devices, 1);
        assert!(backup_files(dir.path()).is_empty());
    }

    #[test]
    fn source_fingerprint_normalizes_kind_and_webdav() {
        assert_eq!(
            source_fingerprint("folder", Some("/tmp/photos/"), None, None, None),
            source_fingerprint("folder", Some("/tmp/photos"), None, None, None)
        );
        assert_eq!(
            source_fingerprint(
                "webdav",
                None,
                Some("https://dav.example.com/dav/"),
                Some("alice"),
                Some("/photos/")
            ),
            "webdav:https://dav.example.com/dav|alice|photos"
        );
        assert_ne!(
            source_fingerprint("folder", Some("/tmp/a"), None, None, None),
            source_fingerprint("qq", Some("/tmp/a"), None, None, None)
        );
    }
}
