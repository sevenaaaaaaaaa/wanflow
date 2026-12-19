//! 统一素材池的写入口：逻辑素材（assets）与物理副本（carriers）。
//! 所有函数都只操作旁车数据库，不触碰原文件。

use rusqlite::{params, Connection, OptionalExtension};

/// 按 content_hash 找/建 asset；已有 asset 只在新 phash 非空时补全 phash。
pub fn upsert_asset(
    conn: &Connection,
    content_hash: &str,
    kind: &str,
    phash: &str,
) -> rusqlite::Result<i64> {
    let id: Option<i64> = conn
        .query_row(
            "INSERT INTO assets(content_hash, kind, phash, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(content_hash) DO UPDATE SET
                 phash = CASE WHEN excluded.phash <> '' THEN excluded.phash ELSE assets.phash END
             RETURNING id",
            params![content_hash, kind, phash, crate::db::now_secs()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = id {
        return Ok(id);
    }
    // 理论上 RETURNING 总会返回；留一个兼容兜底。
    conn.query_row(
        "SELECT id FROM assets WHERE content_hash = ?1",
        [content_hash],
        |r| r.get(0),
    )
}

pub struct CarrierInput<'a> {
    pub asset_id: i64,
    pub source_id: Option<i64>,
    pub media_id: i64,
    pub locator: &'a str,
    pub locator_kind: &'a str,
    pub cached_path: &'a str,
    pub size_bytes: i64,
    pub mtime: Option<i64>,
    pub etag: Option<&'a str>,
    pub availability: &'a str,
    pub device_id: Option<i64>,
    pub batch_id: Option<i64>,
    pub meta_json: &'a str,
}

/// 按 (source_id, locator) upsert 物理副本，并维护每个 asset 恰好一个可用 primary。
pub fn upsert_carrier(conn: &Connection, c: &CarrierInput<'_>) -> rusqlite::Result<i64> {
    let now = crate::db::now_secs();
    let carrier_id = if let Some(source_id) = c.source_id {
        conn.execute(
            "INSERT INTO carriers(
                asset_id, source_id, media_id, locator, locator_kind, cached_path,
                size_bytes, mtime, etag, availability, is_primary, device_id, batch_id,
                last_seen_at, meta_json
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12, ?13, ?14)
             ON CONFLICT(source_id, locator) DO UPDATE SET
                asset_id = excluded.asset_id,
                media_id = excluded.media_id,
                locator_kind = excluded.locator_kind,
                cached_path = excluded.cached_path,
                size_bytes = excluded.size_bytes,
                mtime = excluded.mtime,
                etag = excluded.etag,
                availability = excluded.availability,
                device_id = COALESCE(excluded.device_id, carriers.device_id),
                batch_id = excluded.batch_id,
                last_seen_at = excluded.last_seen_at,
                meta_json = excluded.meta_json",
            params![
                c.asset_id,
                source_id,
                c.media_id,
                c.locator,
                c.locator_kind,
                c.cached_path,
                c.size_bytes,
                c.mtime,
                c.etag,
                c.availability,
                c.device_id,
                c.batch_id,
                now,
                c.meta_json,
            ],
        )?;
        conn.query_row(
            "SELECT id FROM carriers WHERE source_id = ?1 AND locator = ?2",
            params![source_id, c.locator],
            |r| r.get(0),
        )?
    } else {
        // source_id 为 NULL 时 SQLite 的 UNIQUE 不把 NULL 视为相等，手动查找避免重复行。
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM carriers WHERE source_id IS NULL AND locator = ?1 ORDER BY id LIMIT 1",
                [c.locator],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            conn.execute(
                "UPDATE carriers SET
                    asset_id = ?1, media_id = ?2, locator_kind = ?3, cached_path = ?4,
                    size_bytes = ?5, mtime = ?6, etag = ?7, availability = ?8,
                    device_id = COALESCE(?9, device_id), batch_id = ?10,
                    last_seen_at = ?11, meta_json = ?12
                 WHERE id = ?13",
                params![
                    c.asset_id,
                    c.media_id,
                    c.locator_kind,
                    c.cached_path,
                    c.size_bytes,
                    c.mtime,
                    c.etag,
                    c.availability,
                    c.device_id,
                    c.batch_id,
                    now,
                    c.meta_json,
                    id,
                ],
            )?;
            id
        } else {
            conn.execute(
                "INSERT INTO carriers(
                    asset_id, source_id, media_id, locator, locator_kind, cached_path,
                    size_bytes, mtime, etag, availability, is_primary, device_id, batch_id,
                    last_seen_at, meta_json
                 )
                 VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13)",
                params![
                    c.asset_id,
                    c.media_id,
                    c.locator,
                    c.locator_kind,
                    c.cached_path,
                    c.size_bytes,
                    c.mtime,
                    c.etag,
                    c.availability,
                    c.device_id,
                    c.batch_id,
                    now,
                    c.meta_json,
                ],
            )?;
            conn.last_insert_rowid()
        }
    };

    ensure_primary(conn, c.asset_id, carrier_id)?;
    Ok(carrier_id)
}

fn ensure_primary(conn: &Connection, asset_id: i64, carrier_id: i64) -> rusqlite::Result<()> {
    let (is_primary, availability): (i64, String) = conn.query_row(
        "SELECT is_primary, availability FROM carriers WHERE id = ?1",
        [carrier_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let available = availability != "missing" && availability != "unavailable";
    if !available || is_primary == 1 {
        return Ok(());
    }
    let has_primary: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM carriers
            WHERE asset_id = ?1 AND is_primary = 1
              AND availability NOT IN ('missing', 'unavailable')
        )",
        [asset_id],
        |r| r.get(0),
    )?;
    if !has_primary {
        conn.execute(
            "UPDATE carriers SET is_primary = 0 WHERE asset_id = ?1 AND id <> ?2",
            params![asset_id, carrier_id],
        )?;
        conn.execute(
            "UPDATE carriers SET is_primary = 1 WHERE id = ?1",
            [carrier_id],
        )?;
    }
    Ok(())
}

pub fn primary_carrier(conn: &Connection, asset_id: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM carriers
         WHERE asset_id = ?1 AND is_primary = 1
         ORDER BY availability IN ('missing', 'unavailable'), id
         LIMIT 1",
        [asset_id],
        |r| r.get(0),
    )
    .optional()
}

pub fn carrier_count(conn: &Connection, asset_id: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM carriers WHERE asset_id = ?1",
        [asset_id],
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carrier<'a>(
        asset_id: i64,
        source_id: Option<i64>,
        media_id: i64,
        locator: &'a str,
    ) -> CarrierInput<'a> {
        CarrierInput {
            asset_id,
            source_id,
            media_id,
            locator,
            locator_kind: "path",
            cached_path: locator,
            size_bytes: 10,
            mtime: Some(1),
            etag: None,
            availability: "local",
            device_id: Some(1),
            batch_id: None,
            meta_json: "{}",
        }
    }

    #[test]
    fn upsert_asset_reuses_hash_and_fills_phash() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::init(&dir.path().join("t.db")).unwrap();
        let a = upsert_asset(&conn, "h1", "image", "").unwrap();
        let b = upsert_asset(&conn, "h1", "image", "ph1").unwrap();
        assert_eq!(a, b);
        let phash: String = conn
            .query_row("SELECT phash FROM assets WHERE id = ?1", [a], |r| r.get(0))
            .unwrap();
        assert_eq!(phash, "ph1");
        // 空 phash 不覆盖已有值
        upsert_asset(&conn, "h1", "image", "").unwrap();
        let phash2: String = conn
            .query_row("SELECT phash FROM assets WHERE id = ?1", [a], |r| r.get(0))
            .unwrap();
        assert_eq!(phash2, "ph1");
    }

    #[test]
    fn carrier_upsert_keeps_one_primary_and_dedupes_null_source() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::init(&dir.path().join("t.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO sources(id, kind, label, created_at) VALUES
                (1, 'folder', 'a', 0), (2, 'folder', 'b', 0);
             INSERT INTO media(id, path, filename, ext, kind, size_bytes, mtime, content_hash, base_time, time_source, scanned_at) VALUES
                (1, '/a.jpg', 'a.jpg', 'jpg', 'image', 10, 1, 'h1', 1, 'x', 0),
                (2, '/b.jpg', 'b.jpg', 'jpg', 'image', 10, 1, 'h1', 1, 'x', 0),
                (3, '/c.jpg', 'c.jpg', 'jpg', 'image', 10, 1, 'h1', 1, 'x', 0);",
        )
        .unwrap();
        let asset = upsert_asset(&conn, "h1", "image", "").unwrap();
        let c1 = upsert_carrier(&conn, &carrier(asset, Some(1), 1, "/a.jpg")).unwrap();
        let c2 = upsert_carrier(&conn, &carrier(asset, Some(2), 2, "/b.jpg")).unwrap();
        assert_eq!(primary_carrier(&conn, asset).unwrap(), Some(c1));
        assert_eq!(carrier_count(&conn, asset).unwrap(), 2);
        assert_ne!(c1, c2);
        // 同一 source+locator 再写一次仍然是一行
        upsert_carrier(&conn, &carrier(asset, Some(1), 1, "/a.jpg")).unwrap();
        assert_eq!(carrier_count(&conn, asset).unwrap(), 2);
        // source_id = NULL 时也不能重复
        let c3 = upsert_carrier(&conn, &carrier(asset, None, 3, "/c.jpg")).unwrap();
        let c3b = upsert_carrier(&conn, &carrier(asset, None, 3, "/c.jpg")).unwrap();
        assert_eq!(c3, c3b);
        assert_eq!(carrier_count(&conn, asset).unwrap(), 3);
    }
}
