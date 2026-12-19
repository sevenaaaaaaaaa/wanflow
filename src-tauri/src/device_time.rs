//! 按设备时钟偏移批量校时（dry-run 预览 + 可撤销）。
//! `devices.clock_offset_sec` 语义：设备时钟相对真实时间的偏差（正 = 设备快了）。
//! 修正时照片时间会减去这个偏移；已有生效时间修正的照片跳过，避免覆盖手工修正。

use crate::commands::TimeDiffRow;
use crate::db::{self, EFF_TIME};
use crate::state::AppState;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::{Mutex, MutexGuard};
use tauri::State;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 允许的设备时钟偏差上限：±30 天（再大请用时间修正的其它模式）。
pub const MAX_OFFSET_SEC: i64 = 30 * 24 * 3600;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceTimePreview {
    pub device_id: i64,
    pub device_name: String,
    pub offset_sec: i64,
    pub total: i64,
    pub changed: i64,
    pub skipped: i64,
    pub rows: Vec<TimeDiffRow>,
}

fn validate_offset(offset_sec: i64) -> Result<(), String> {
    if offset_sec.abs() > MAX_OFFSET_SEC {
        return Err("设备时钟偏差超出 ±30 天，请改用批量时间修正".into());
    }
    Ok(())
}

fn fmt_offset(sec: i64) -> String {
    let sign = if sec >= 0 { "+" } else { "-" };
    let abs = sec.abs();
    let h = abs / 3600;
    let m = (abs % 3600) / 60;
    let s = abs % 60;
    if h > 0 && s == 0 {
        format!("{sign}{h} 小时 {m} 分")
    } else if h == 0 && s == 0 {
        format!("{sign}{m} 分")
    } else {
        format!("{sign}{h} 小时 {m} 分 {s} 秒")
    }
}

fn device_name(conn: &Connection, device_id: i64) -> Result<String, String> {
    conn.query_row(
        "SELECT name FROM devices WHERE id = ?1",
        [device_id],
        |r| r.get(0),
    )
    .map_err(|_| "设备不存在".to_string())
}

pub(crate) fn set_device_clock_offset_conn(
    conn: &Connection,
    device_id: i64,
    offset_sec: i64,
) -> Result<(), String> {
    validate_offset(offset_sec)?;
    let changed = conn
        .execute(
            "UPDATE devices SET clock_offset_sec = ?1 WHERE id = ?2",
            params![offset_sec, device_id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("设备不存在".into());
    }
    Ok(())
}

pub(crate) fn device_time_preview_conn(
    conn: &Connection,
    device_id: i64,
    offset_sec: i64,
) -> Result<DeviceTimePreview, String> {
    validate_offset(offset_sec)?;
    let name = device_name(conn, device_id)?;
    let sql = format!(
        "SELECT m.id, m.filename, m.time_source, COALESCE(ot.eff, m.base_time) AS eff,
                CASE WHEN ot.eff IS NULL THEN 0 ELSE 1 END AS has_override
         FROM media m {EFF_TIME}
         WHERE m.device_id = ?1
            OR EXISTS (
                SELECT 1 FROM carriers c
                WHERE c.media_id = m.id AND c.device_id = ?1
            )
         ORDER BY eff ASC, m.id ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows: Vec<(i64, String, String, i64, i64)> = stmt
        .query_map([device_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;

    let mut out = Vec::with_capacity(rows.len());
    let mut changed_count = 0i64;
    let mut skipped = 0i64;
    for (id, filename, source, old, has_override) in rows {
        if has_override != 0 {
            skipped += 1;
            out.push(TimeDiffRow {
                id,
                filename,
                old_time: old,
                old_source: source,
                new_time: Some(old),
                changed: false,
                note: Some("已有时间修正，保留原值（可先撤销那一步）".into()),
            });
            continue;
        }
        if offset_sec == 0 {
            out.push(TimeDiffRow {
                id,
                filename,
                old_time: old,
                old_source: source,
                new_time: Some(old),
                changed: false,
                note: Some("偏移为 0，不需要修正".into()),
            });
            continue;
        }
        let new = old - offset_sec;
        // 防止把时间推到这个明显不合理的范围（例如 1970/2100）
        if !(315532800..=4102444800).contains(&new) {
            skipped += 1;
            out.push(TimeDiffRow {
                id,
                filename,
                old_time: old,
                old_source: source,
                new_time: Some(old),
                changed: false,
                note: Some("修正后时间超出合理范围，已跳过".into()),
            });
            continue;
        }
        changed_count += 1;
        out.push(TimeDiffRow {
            id,
            filename,
            old_time: old,
            old_source: source,
            new_time: Some(new),
            changed: true,
            note: Some(format!(
                "设备「{name}」时钟偏差 {}，照片时间{}",
                fmt_offset(offset_sec),
                if offset_sec > 0 { "往回调" } else { "往后调" }
            )),
        });
    }
    Ok(DeviceTimePreview {
        device_id,
        device_name: name,
        offset_sec,
        total: out.len() as i64,
        changed: changed_count,
        skipped,
        rows: out,
    })
}

pub(crate) fn device_time_apply_conn(
    conn: &mut Connection,
    device_id: i64,
    offset_sec: i64,
) -> Result<String, String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let preview = device_time_preview_conn(&tx, device_id, offset_sec)?;
    let changed: Vec<&TimeDiffRow> = preview.rows.iter().filter(|d| d.changed).collect();
    if changed.is_empty() {
        if preview.total == 0 {
            return Err("这台设备还没有关联照片".into());
        }
        if preview.skipped > 0 {
            return Err(format!(
                "没有可修正的照片（{} 张已有时间修正或超出合理范围，已跳过）",
                preview.skipped
            ));
        }
        return Err("偏移为 0，没有需要修正的照片".into());
    }
    let label = format!(
        "按设备时钟偏移修正 {} 张拍摄时间（{}）",
        changed.len(),
        preview.device_name
    );
    tx.execute(
        "INSERT INTO actions(kind, label, created_at) VALUES ('device_time', ?1, ?2)",
        params![label, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    let action_id = tx.last_insert_rowid();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO time_overrides(action_id, media_id, new_time, note)
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .map_err(|e| e.to_string())?;
        for d in &changed {
            stmt.execute(params![
                action_id,
                d.id,
                d.new_time.unwrap_or(d.old_time),
                d.note
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.execute(
        "UPDATE devices SET clock_offset_sec = ?1 WHERE id = ?2",
        params![offset_sec, device_id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(label)
}

#[tauri::command]
pub fn set_device_clock_offset(
    state: State<'_, AppState>,
    id: i64,
    offset_sec: i64,
) -> Result<(), String> {
    let conn = lock(&state.db);
    set_device_clock_offset_conn(&conn, id, offset_sec)
}

#[tauri::command]
pub fn device_time_preview(
    state: State<'_, AppState>,
    device_id: i64,
    offset_sec: i64,
) -> Result<DeviceTimePreview, String> {
    let conn = lock(&state.db);
    device_time_preview_conn(&conn, device_id, offset_sec)
}

#[tauri::command]
pub fn device_time_apply(
    state: State<'_, AppState>,
    device_id: i64,
    offset_sec: i64,
) -> Result<String, String> {
    let mut conn = lock(&state.db);
    device_time_apply_conn(&mut conn, device_id, offset_sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{self, EFF_TIME};

    fn seed(dir: &tempfile::TempDir) -> Connection {
        let conn = db::init(&dir.path().join("devtime.db")).unwrap();
        // db::init 会建默认设备 id=1；再加一台设备 id=2
        conn.execute(
            "INSERT INTO devices(id, name, created_at) VALUES (2, '爸爸的手机', 0)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO media(id, path, filename, ext, kind, size_bytes, mtime, content_hash,
                               base_time, time_source, scanned_at, device_id)
             VALUES (1, '/tmp/a.jpg', 'a.jpg', 'jpg', 'image', 10, 1, 'h1', 1700000000, 'EXIF 拍摄时间', 0, 1),
                    (2, '/tmp/b.jpg', 'b.jpg', 'jpg', 'image', 20, 2, 'h2', 1700010000, 'EXIF 拍摄时间', 0, 1),
                    (3, '/tmp/c.jpg', 'c.jpg', 'jpg', 'image', 30, 3, 'h3', 1700020000, 'EXIF 拍摄时间', 0, 2);",
        )
        .unwrap();
        // 给 media 2 一条生效的时间修正（模拟手工修过，应被跳过）
        conn.execute_batch(
            "INSERT INTO actions(id, kind, label, created_at) VALUES (1, 'batch_time', '手工修时间', 0);
             INSERT INTO time_overrides(action_id, media_id, new_time, note)
             VALUES (1, 2, 1700015000, '手工');",
        )
        .unwrap();
        conn
    }

    fn eff(conn: &Connection, id: i64) -> i64 {
        let sql = format!("SELECT COALESCE(ot.eff, m.base_time) FROM media m {EFF_TIME} WHERE m.id = ?1");
        conn.query_row(&sql, [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn preview_skips_existing_override_and_apply_is_undoable() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed(&dir);

        let p = device_time_preview_conn(&conn, 1, 3600).unwrap();
        assert_eq!(p.total, 2);
        assert_eq!(p.changed, 1);
        assert_eq!(p.skipped, 1);
        let r1 = p.rows.iter().find(|r| r.id == 1).unwrap();
        assert_eq!(r1.new_time, Some(1700000000 - 3600));
        assert!(r1.changed);
        assert!(r1.note.as_deref().unwrap().contains("时钟偏差"));
        let r2 = p.rows.iter().find(|r| r.id == 2).unwrap();
        assert!(!r2.changed);
        assert_eq!(r2.new_time, Some(1700015000));

        let label = device_time_apply_conn(&mut conn, 1, 3600).unwrap();
        assert!(label.contains("修正 1 张"));
        assert_eq!(eff(&conn, 1), 1700000000 - 3600);
        assert_eq!(eff(&conn, 2), 1700015000);
        assert_eq!(eff(&conn, 3), 1700020000);
        let off: i64 = conn
            .query_row("SELECT clock_offset_sec FROM devices WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(off, 3600);
        let kind: String = conn
            .query_row("SELECT kind FROM actions ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kind, "device_time");

        // 再应用一次：唯一可改的照片已有修正 → 拒绝而不是叠加
        assert!(device_time_apply_conn(&mut conn, 1, 3600).is_err());

        // 撤销该动作后，时间回到原值
        conn.execute("UPDATE actions SET undone = 1 WHERE kind = 'device_time'", [])
            .unwrap();
        assert_eq!(eff(&conn, 1), 1700000000);
    }

    #[test]
    fn preview_zero_offset_and_carrier_association_and_limits() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed(&dir);
        let p0 = device_time_preview_conn(&conn, 1, 0).unwrap();
        assert_eq!(p0.changed, 0);
        assert_eq!(p0.total, 2);

        // 通过副本关联到设备 2 的照片也进入预览
        conn.execute("UPDATE media SET device_id = NULL WHERE id = 3", [])
            .unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (1, 'folder', '相册', 0)",
            [],
        )
        .unwrap();
        let asset = crate::asset::upsert_asset(&conn, "h3", "image", "").unwrap();
        crate::asset::upsert_carrier(
            &conn,
            &crate::asset::CarrierInput {
                asset_id: asset,
                source_id: Some(1),
                media_id: 3,
                locator: "/tmp/c.jpg",
                locator_kind: "path",
                cached_path: "/tmp/c.jpg",
                size_bytes: 30,
                mtime: Some(3),
                etag: None,
                availability: "local",
                device_id: Some(2),
                batch_id: None,
                meta_json: "{}",
            },
        )
        .unwrap();
        let p = device_time_preview_conn(&conn, 2, -1800).unwrap();
        assert_eq!(p.total, 1);
        assert_eq!(p.changed, 1);
        assert_eq!(p.rows[0].new_time, Some(1700020000 + 1800));

        assert!(device_time_preview_conn(&conn, 999, 60).is_err());
        assert!(set_device_clock_offset_conn(&conn, 1, MAX_OFFSET_SEC + 1).is_err());
        set_device_clock_offset_conn(&conn, 1, -5400).unwrap();
        let stored: i64 = conn
            .query_row("SELECT clock_offset_sec FROM devices WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, -5400);
        assert!(device_time_apply_conn(&mut conn, 999, 60).is_err());
    }
}
