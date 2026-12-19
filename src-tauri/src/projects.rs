//! 项目容器：手工项目（project_members）与智能项目（保存的筛选条件，按需汇总）。
//! 原图与既有决策/标签/精选集不受影响；删除项目只删容器与成员关系。

use crate::commands::{list_media_conn, push_media_filters, ListQuery};
use crate::state::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard};
use tauri::State;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 智能项目保存的筛选条件（与 ListQuery 的过滤字段对应，不含排序/分页）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectQuery {
    pub decision: Option<String>,
    pub dup_only: Option<bool>,
    pub tag_id: Option<i64>,
    pub album_id: Option<i64>,
    pub person_id: Option<i64>,
    pub source_id: Option<i64>,
    pub device_id: Option<i64>,
    pub favorite_only: Option<bool>,
    pub photos_album: Option<String>,
    pub photos_keyword: Option<String>,
    pub photos_person: Option<String>,
}

impl ProjectQuery {
    pub fn is_empty(&self) -> bool {
        self.decision.is_none()
            && !self.dup_only.unwrap_or(false)
            && self.tag_id.is_none()
            && self.album_id.is_none()
            && self.person_id.is_none()
            && self.source_id.is_none()
            && self.device_id.is_none()
            && !self.favorite_only.unwrap_or(false)
            && self.photos_album.is_none()
            && self.photos_keyword.is_none()
            && self.photos_person.is_none()
    }

    fn validate(&self) -> Result<(), String> {
        if self.is_empty() {
            return Err("智能项目至少要有一个筛选条件".into());
        }
        if let Some(d) = self.decision.as_deref() {
            if !["unreviewed", "keep", "reject", "pending"].contains(&d) {
                return Err(format!("未知筛选: {d}"));
            }
        }
        Ok(())
    }

    pub(crate) fn push_where(&self, where_clauses: &mut Vec<String>) {
        push_media_filters(
            where_clauses,
            self.decision.as_deref(),
            self.dup_only.unwrap_or(false),
            self.tag_id,
            self.album_id,
            self.person_id,
            self.source_id,
            self.device_id,
        );
        crate::commands::push_favorite_filter(where_clauses, self.favorite_only.unwrap_or(false));
        crate::commands::push_photos_meta_filters(
            where_clauses,
            self.photos_album.as_deref(),
            self.photos_keyword.as_deref(),
            self.photos_person.as_deref(),
        );
    }

    fn to_list_query(&self) -> ListQuery {
        ListQuery {
            decision: self.decision.clone(),
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: self.dup_only,
            tag_id: self.tag_id,
            album_id: self.album_id,
            person_id: self.person_id,
            source_id: self.source_id,
            device_id: self.device_id,
            project_id: None,
            favorite_only: self.favorite_only,
            photos_album: self.photos_album.clone(),
            photos_keyword: self.photos_keyword.clone(),
            photos_person: self.photos_person.clone(),
            collapse_duplicates: None,
            offset: None,
            limit: Some(1),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItem {
    pub id: i64,
    pub name: String,
    pub note: Option<String>,
    pub kind: String,
    pub query: Option<ProjectQuery>,
    pub count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("给项目起个名字".into());
    }
    if name.chars().count() > 80 {
        return Err("项目名称太长了（最多 80 个字）".into());
    }
    Ok(name.to_string())
}

fn clean_note(note: Option<&str>) -> Option<String> {
    note.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 把 project_id 展开成 list_media 的 WHERE 片段。
/// 项目不存在或智能项目数据损坏时返回恒假条件，避免误显示全库。
pub(crate) fn project_where_clauses(
    conn: &Connection,
    project_id: i64,
) -> rusqlite::Result<Vec<String>> {
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT kind, query_json FROM projects WHERE id = ?1",
            [project_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((kind, raw)) = row else {
        return Ok(vec!["1=0".into()]);
    };
    if kind == "smart" {
        let q: ProjectQuery = raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        if q.is_empty() {
            return Ok(vec!["1=0".into()]);
        }
        let mut clauses = Vec::new();
        q.push_where(&mut clauses);
        Ok(clauses)
    } else {
        Ok(vec![format!(
            "EXISTS (SELECT 1 FROM project_members pm WHERE pm.project_id = {project_id} AND pm.media_id = m.id)"
        )])
    }
}

pub(crate) fn list_projects_conn(conn: &Connection) -> rusqlite::Result<Vec<ProjectItem>> {
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, p.note, p.kind, p.query_json, p.created_at, p.updated_at,
                (SELECT COUNT(*) FROM project_members pm WHERE pm.project_id = p.id)
         FROM projects p ORDER BY p.id DESC",
    )?;
    let rows: Vec<(i64, String, Option<String>, String, Option<String>, i64, i64, i64)> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut items = Vec::with_capacity(rows.len());
    for (id, name, note, kind, raw, created_at, updated_at, manual_count) in rows {
        let (query, count) = if kind == "smart" {
            let q: ProjectQuery = raw
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            let count = if q.is_empty() {
                0
            } else {
                list_media_conn(conn, &q.to_list_query())?.total
            };
            (Some(q), count)
        } else {
            (None, manual_count)
        };
        items.push(ProjectItem {
            id,
            name,
            note,
            kind,
            query,
            count,
            created_at,
            updated_at,
        });
    }
    Ok(items)
}

pub(crate) fn create_project_conn(
    conn: &Connection,
    name: &str,
    note: Option<&str>,
    query: Option<ProjectQuery>,
) -> Result<i64, String> {
    let name = clean_name(name)?;
    if let Some(q) = &query {
        q.validate()?;
    }
    let kind = if query.is_some() { "smart" } else { "manual" };
    let query_json = match &query {
        Some(q) => Some(serde_json::to_string(q).map_err(|e| e.to_string())?),
        None => None,
    };
    let now = crate::db::now_secs();
    conn.execute(
        "INSERT INTO projects(name, note, kind, query_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![name, clean_note(note), kind, query_json, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn update_project_conn(
    conn: &Connection,
    id: i64,
    name: &str,
    note: Option<&str>,
) -> Result<(), String> {
    let name = clean_name(name)?;
    let changed = conn
        .execute(
            "UPDATE projects SET name = ?1, note = ?2, updated_at = ?3 WHERE id = ?4",
            params![name, clean_note(note), crate::db::now_secs(), id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("项目不存在".into());
    }
    Ok(())
}

pub(crate) fn delete_project_conn(conn: &mut Connection, id: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM project_members WHERE project_id = ?1", [id])
        .map_err(|e| e.to_string())?;
    let changed = tx
        .execute("DELETE FROM projects WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("项目不存在".into());
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

fn project_kind(conn: &Connection, project_id: i64) -> Result<String, String> {
    conn.query_row(
        "SELECT kind FROM projects WHERE id = ?1",
        [project_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "项目不存在".to_string())
}

pub(crate) fn add_to_project_conn(
    conn: &mut Connection,
    project_id: i64,
    ids: &[i64],
) -> Result<usize, String> {
    if ids.is_empty() {
        return Err("先选中照片".into());
    }
    let kind = project_kind(conn, project_id)?;
    if kind != "manual" {
        return Err("智能项目按筛选条件自动汇总，不能手工加入".into());
    }
    let now = crate::db::now_secs();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut added = 0usize;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR IGNORE INTO project_members(project_id, media_id, added_at)
                 VALUES (?1, ?2, ?3)",
            )
            .map_err(|e| e.to_string())?;
        for id in ids {
            added += stmt
                .execute(params![project_id, id, now])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(added)
}

pub(crate) fn remove_from_project_conn(
    conn: &mut Connection,
    project_id: i64,
    ids: &[i64],
) -> Result<usize, String> {
    if ids.is_empty() {
        return Err("先选中照片".into());
    }
    let kind = project_kind(conn, project_id)?;
    if kind != "manual" {
        return Err("智能项目按筛选条件自动汇总，不能手工移出".into());
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let mut removed = 0usize;
    {
        let mut stmt = tx
            .prepare("DELETE FROM project_members WHERE project_id = ?1 AND media_id = ?2")
            .map_err(|e| e.to_string())?;
        for id in ids {
            removed += stmt
                .execute(params![project_id, id])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(removed)
}

#[tauri::command]
pub fn list_projects(state: State<'_, AppState>) -> Result<Vec<ProjectItem>, String> {
    let conn = lock(&state.db);
    list_projects_conn(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_project(
    state: State<'_, AppState>,
    name: String,
    note: Option<String>,
    query: Option<ProjectQuery>,
) -> Result<i64, String> {
    let conn = lock(&state.db);
    create_project_conn(&conn, &name, note.as_deref(), query)
}

#[tauri::command]
pub fn update_project(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    note: Option<String>,
) -> Result<(), String> {
    let conn = lock(&state.db);
    update_project_conn(&conn, id, &name, note.as_deref())
}

#[tauri::command]
pub fn delete_project(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let mut conn = lock(&state.db);
    delete_project_conn(&mut conn, id)
}

#[tauri::command]
pub fn add_to_project(
    state: State<'_, AppState>,
    project_id: i64,
    ids: Vec<i64>,
) -> Result<usize, String> {
    let mut conn = lock(&state.db);
    add_to_project_conn(&mut conn, project_id, &ids)
}

#[tauri::command]
pub fn remove_from_project(
    state: State<'_, AppState>,
    project_id: i64,
    ids: Vec<i64>,
) -> Result<usize, String> {
    let mut conn = lock(&state.db);
    remove_from_project_conn(&mut conn, project_id, &ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn seed_conn(dir: &tempfile::TempDir) -> Connection {
        let conn = db::init(&dir.path().join("projects.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                               base_time, time_source, scanned_at)
             VALUES ('/tmp/a.jpg', 'a.jpg', 'jpg', 'image', 10, 1, 'h1', 100, 'exif', 0),
                    ('/tmp/b.jpg', 'b.jpg', 'jpg', 'image', 20, 2, 'h2', 200, 'exif', 0),
                    ('/tmp/c.jpg', 'c.jpg', 'jpg', 'image', 30, 3, 'h3', 300, 'exif', 0);
             INSERT INTO actions(id, kind, label, created_at) VALUES (1, 'decide', '保留', 0);
             INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (1, 1, 'keep', NULL);",
        )
        .unwrap();
        conn
    }

    fn media_ids(conn: &Connection) -> Vec<i64> {
        let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect()
    }

    #[test]
    fn manual_project_membership_filter_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed_conn(&dir);
        let ids = media_ids(&conn);
        assert_eq!(ids.len(), 3);

        let pid = create_project_conn(&conn, " 周岁 ", Some(" 夏天 "), None).unwrap();
        assert!(create_project_conn(&conn, "  ", None, None).is_err());
        assert_eq!(add_to_project_conn(&mut conn, pid, &[ids[0], ids[1]]).unwrap(), 2);
        assert_eq!(add_to_project_conn(&mut conn, pid, &[ids[1]]).unwrap(), 0);

        let projects = list_projects_conn(&conn).unwrap();
        let p = projects.iter().find(|p| p.id == pid).unwrap();
        assert_eq!(p.name, "周岁");
        assert_eq!(p.note.as_deref(), Some("夏天"));
        assert_eq!(p.kind, "manual");
        assert_eq!(p.count, 2);
        assert!(p.query.is_none());

        let q = ListQuery {
            decision: None,
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: None,
            tag_id: None,
            album_id: None,
            person_id: None,
            source_id: None,
            device_id: None,
            project_id: Some(pid),
            favorite_only: None,
            photos_album: None,
            photos_keyword: None,
            photos_person: None,
            collapse_duplicates: None,
            offset: None,
            limit: Some(50),
        };
        let inside = list_media_conn(&conn, &q).unwrap();
        assert_eq!(inside.total, 2);
        assert!(inside.items.iter().all(|m| m.id != ids[2]));

        update_project_conn(&conn, pid, "两岁", Some("更新")).unwrap();
        let renamed = list_projects_conn(&conn).unwrap();
        assert_eq!(renamed[0].name, "两岁");
        update_project_conn(&conn, 999, "x", None).unwrap_err();

        assert_eq!(
            remove_from_project_conn(&mut conn, pid, &[ids[0]]).unwrap(),
            1
        );
        let after = list_media_conn(&conn, &q).unwrap();
        assert_eq!(after.total, 1);
        assert_eq!(after.items[0].id, ids[1]);

        delete_project_conn(&mut conn, pid).unwrap();
        assert!(list_projects_conn(&conn).unwrap().is_empty());
        let members: i64 = conn
            .query_row("SELECT COUNT(*) FROM project_members", [], |r| r.get(0))
            .unwrap();
        assert_eq!(members, 0);
        delete_project_conn(&mut conn, pid).unwrap_err();
        assert_eq!(list_media_conn(&conn, &q).unwrap().total, 0);
    }

    #[test]
    fn smart_project_uses_saved_query_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed_conn(&dir);
        let ids = media_ids(&conn);
        conn.execute(
            "INSERT INTO persons(id, name, is_family, created_at) VALUES (1, '糖糖', 1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO faces(media_id, person_id, x, y, w, h, score, emb, emb_model)
             VALUES (?1, 1, 0, 0, 1, 1, 0.9, X'00', 'test')",
            [ids[0]],
        )
        .unwrap();

        let empty = ProjectQuery::default();
        assert!(create_project_conn(&conn, "空的", None, Some(empty)).is_err());
        let bad = ProjectQuery {
            decision: Some("bogus".into()),
            ..Default::default()
        };
        assert!(create_project_conn(&conn, "坏条件", None, Some(bad)).is_err());

        let keep = ProjectQuery {
            decision: Some("keep".into()),
            ..Default::default()
        };
        let pid = create_project_conn(&conn, "留下的", None, Some(keep)).unwrap();
        let person = ProjectQuery {
            person_id: Some(1),
            ..Default::default()
        };
        let pid2 = create_project_conn(&conn, "糖糖", Some("全家"), Some(person)).unwrap();

        let projects = list_projects_conn(&conn).unwrap();
        let p1 = projects.iter().find(|p| p.id == pid).unwrap();
        assert_eq!(p1.kind, "smart");
        assert_eq!(p1.count, 1);
        assert_eq!(p1.query.as_ref().unwrap().decision.as_deref(), Some("keep"));
        let p2 = projects.iter().find(|p| p.id == pid2).unwrap();
        assert_eq!(p2.count, 1);

        let q = ListQuery {
            decision: None,
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: None,
            tag_id: None,
            album_id: None,
            person_id: None,
            source_id: None,
            device_id: None,
            project_id: Some(pid),
            favorite_only: None,
            photos_album: None,
            photos_keyword: None,
            photos_person: None,
            collapse_duplicates: None,
            offset: None,
            limit: Some(50),
        };
        let res = list_media_conn(&conn, &q).unwrap();
        assert_eq!(res.total, 1);
        assert_eq!(res.items[0].id, ids[0]);

        assert!(add_to_project_conn(&mut conn, pid, &[ids[1]]).is_err());
        assert!(remove_from_project_conn(&mut conn, pid, &[ids[0]]).is_err());
        assert!(add_to_project_conn(&mut conn, 999, &[ids[0]]).is_err());
        assert!(add_to_project_conn(&mut conn, pid, &[]).is_err());

        // 智能项目随决策变化自动更新数量
        conn.execute(
            "INSERT INTO actions(id, kind, label, created_at) VALUES (2, 'decide', '保留', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (2, 2, 'keep', NULL)",
            [],
        )
        .unwrap();
        let refreshed = list_projects_conn(&conn).unwrap();
        assert_eq!(refreshed.iter().find(|p| p.id == pid).unwrap().count, 2);
    }
}
