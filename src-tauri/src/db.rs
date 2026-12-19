use rusqlite::Connection;
use std::path::Path;

/// 旁车数据库：一切决策/修正只写这里，原图永不改动。
/// 决策与时间修正都是"事件"，undo = 把事件组标记为 undone，状态查询自动忽略。
pub fn init(db_path: &Path) -> Result<Connection, rusqlite::Error> {
    let mut conn = Connection::open(db_path)?;
    conn.execute_batch("PRAGMA journal_mode=WAL;")?;
    // 扫描线程与 UI 线程各自持有连接，写写并发时等锁而不是报错
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS media(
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
        CREATE INDEX IF NOT EXISTS idx_media_hash ON media(content_hash);
        CREATE INDEX IF NOT EXISTS idx_media_dup ON media(dup_group);

        CREATE TABLE IF NOT EXISTS actions(
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            label TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            undone INTEGER NOT NULL DEFAULT 0,
            actor TEXT
        );

        CREATE TABLE IF NOT EXISTS verdicts(
            id INTEGER PRIMARY KEY,
            action_id INTEGER NOT NULL REFERENCES actions(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            decision TEXT,
            stars INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_verdicts_media ON verdicts(media_id);

        CREATE TABLE IF NOT EXISTS time_overrides(
            id INTEGER PRIMARY KEY,
            action_id INTEGER NOT NULL REFERENCES actions(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            new_time INTEGER NOT NULL,
            note TEXT
        );

        CREATE TABLE IF NOT EXISTS suggestions(
            id INTEGER PRIMARY KEY,
            media_id INTEGER NOT NULL,
            rule TEXT NOT NULL,
            reason TEXT NOT NULL,
            proposed TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_sugg_status ON suggestions(status);

        CREATE TABLE IF NOT EXISTS sources(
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

        CREATE TABLE IF NOT EXISTS albums(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            note TEXT,
            created_at INTEGER NOT NULL,
            sync_uid TEXT
        );

        CREATE TABLE IF NOT EXISTS album_members(
            album_id INTEGER NOT NULL REFERENCES albums(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            score REAL,
            PRIMARY KEY (album_id, media_id)
        );

        CREATE TABLE IF NOT EXISTS persons(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            is_family INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS faces(
            id INTEGER PRIMARY KEY,
            media_id INTEGER NOT NULL REFERENCES media(id),
            person_id INTEGER REFERENCES persons(id),
            cluster INTEGER,
            x REAL NOT NULL,
            y REAL NOT NULL,
            w REAL NOT NULL,
            h REAL NOT NULL,
            score REAL NOT NULL,
            emb BLOB NOT NULL,
            emb_model TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_faces_media ON faces(media_id);
        CREATE INDEX IF NOT EXISTS idx_faces_cluster ON faces(cluster);

        -- 标签：可跨相册/时间轴的横向分组（v0.3 批量属性）
        CREATE TABLE IF NOT EXISTS tags(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            created_at INTEGER NOT NULL
        );

        -- 打/取消标签也是事件：undo = actions.undone=1，成员关系由 tag_members 视图重算
        CREATE TABLE IF NOT EXISTS tag_ops(
            id INTEGER PRIMARY KEY,
            action_id INTEGER NOT NULL REFERENCES actions(id),
            tag_id INTEGER NOT NULL REFERENCES tags(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            added INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tag_ops_lookup ON tag_ops(tag_id, media_id);

        -- 当前成员：每个 (tag, media) 只看未撤销事件里的最后一条
        CREATE VIEW IF NOT EXISTS tag_members AS
        SELECT o.tag_id AS tag_id, o.media_id AS media_id
        FROM tag_ops o
        JOIN actions a ON a.id = o.action_id AND a.undone = 0
        WHERE o.added = 1
          AND o.id = (
            SELECT MAX(o2.id)
            FROM tag_ops o2
            JOIN actions a2 ON a2.id = o2.action_id AND a2.undone = 0
            WHERE o2.tag_id = o.tag_id AND o2.media_id = o.media_id
          );

        -- v0.3.1 统一素材池：设备 / 导入批次 / 逻辑素材 / 物理副本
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

        CREATE TABLE IF NOT EXISTS assets(
            id INTEGER PRIMARY KEY,
            content_hash TEXT NOT NULL UNIQUE,
            kind TEXT NOT NULL,
            phash TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS carriers(
            id INTEGER PRIMARY KEY,
            asset_id INTEGER NOT NULL REFERENCES assets(id),
            source_id INTEGER REFERENCES sources(id),
            media_id INTEGER REFERENCES media(id),
            locator TEXT NOT NULL,
            locator_kind TEXT NOT NULL,
            cached_path TEXT,
            size_bytes INTEGER NOT NULL DEFAULT 0,
            mtime INTEGER,
            etag TEXT,
            availability TEXT NOT NULL DEFAULT 'local',
            is_primary INTEGER NOT NULL DEFAULT 0,
            device_id INTEGER REFERENCES devices(id),
            batch_id INTEGER REFERENCES import_batches(id),
            last_seen_at INTEGER,
            meta_json TEXT NOT NULL DEFAULT '{}',
            UNIQUE(source_id, locator)
        );
        CREATE INDEX IF NOT EXISTS idx_carriers_asset ON carriers(asset_id);
        CREATE INDEX IF NOT EXISTS idx_carriers_media ON carriers(media_id);
        CREATE INDEX IF NOT EXISTS idx_carriers_source ON carriers(source_id);

        -- 项目容器：manual = 手工收进的照片；smart = 保存的筛选条件（query_json 自动汇总）
        CREATE TABLE IF NOT EXISTS projects(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            note TEXT,
            kind TEXT NOT NULL DEFAULT 'manual',
            query_json TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            sync_uid TEXT
        );

        CREATE TABLE IF NOT EXISTS project_members(
            project_id INTEGER NOT NULL REFERENCES projects(id),
            media_id INTEGER NOT NULL REFERENCES media(id),
            added_at INTEGER NOT NULL,
            PRIMARY KEY (project_id, media_id)
        );
        CREATE INDEX IF NOT EXISTS idx_project_members_media ON project_members(media_id);

        CREATE TABLE IF NOT EXISTS schema_migrations(
            name TEXT PRIMARY KEY,
            applied_at INTEGER NOT NULL
        );

        -- 跨设备同步：同步配置/状态、操作日志（CRDT 合并后落成的本地状态）、最近一次本地快照
        CREATE TABLE IF NOT EXISTS sync_meta(
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS sync_ops(
            op_id TEXT PRIMARY KEY,
            device_uid TEXT NOT NULL,
            actor TEXT NOT NULL DEFAULT '',
            ts INTEGER NOT NULL,
            lamport INTEGER NOT NULL DEFAULT 0,
            kind TEXT NOT NULL,
            subject TEXT NOT NULL,
            payload TEXT NOT NULL,
            received_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_sync_ops_device ON sync_ops(device_uid);
        CREATE INDEX IF NOT EXISTS idx_sync_ops_subject ON sync_ops(subject);
        CREATE TABLE IF NOT EXISTS sync_snapshot(
            id INTEGER PRIMARY KEY CHECK (id = 1),
            json TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
    ",
    )?;
    ensure_columns(&conn)?;
    crate::migrations::run(&mut conn, db_path)?;
    Ok(conn)
}

/// 轻量迁移：给老库补新列（PRAGMA table_info 检查后 ALTER）
fn ensure_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let cols: std::collections::HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(media)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.flatten().collect()
    };
    let alters: &[(&str, &str)] = &[
        ("sharpness", "ALTER TABLE media ADD COLUMN sharpness REAL"),
        ("exposure", "ALTER TABLE media ADD COLUMN exposure REAL"),
        ("contrast", "ALTER TABLE media ADD COLUMN contrast REAL"),
        ("colorfulness", "ALTER TABLE media ADD COLUMN colorfulness REAL"),
        ("brightness", "ALTER TABLE media ADD COLUMN brightness REAL"),
        ("quality", "ALTER TABLE media ADD COLUMN quality REAL"),
        ("scored_at", "ALTER TABLE media ADD COLUMN scored_at INTEGER"),
        ("burst_group", "ALTER TABLE media ADD COLUMN burst_group INTEGER"),
        ("burst_best", "ALTER TABLE media ADD COLUMN burst_best INTEGER"),
        ("source_id", "ALTER TABLE media ADD COLUMN source_id INTEGER"),
        ("face_count", "ALTER TABLE media ADD COLUMN face_count INTEGER"),
        ("emb", "ALTER TABLE media ADD COLUMN emb BLOB"),
        ("emb_model", "ALTER TABLE media ADD COLUMN emb_model TEXT"),
        ("scene_group", "ALTER TABLE media ADD COLUMN scene_group INTEGER"),
        ("aesthetic", "ALTER TABLE media ADD COLUMN aesthetic REAL"),
        ("quality_model", "ALTER TABLE media ADD COLUMN quality_model TEXT"),
        // v0.3.1 素材池
        ("asset_id", "ALTER TABLE media ADD COLUMN asset_id INTEGER"),
        ("batch_id", "ALTER TABLE media ADD COLUMN batch_id INTEGER"),
        ("device_id", "ALTER TABLE media ADD COLUMN device_id INTEGER"),
        ("camera_make", "ALTER TABLE media ADD COLUMN camera_make TEXT"),
        ("camera_model", "ALTER TABLE media ADD COLUMN camera_model TEXT"),
        ("software", "ALTER TABLE media ADD COLUMN software TEXT"),
        ("exif_offset_min", "ALTER TABLE media ADD COLUMN exif_offset_min INTEGER"),
        ("gps_lat", "ALTER TABLE media ADD COLUMN gps_lat REAL"),
        ("gps_lon", "ALTER TABLE media ADD COLUMN gps_lon REAL"),
    ];
    for (name, sql) in alters {
        if !cols.contains(*name) {
            conn.execute(sql, [])?;
        }
    }
    let source_cols: std::collections::HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(sources)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.flatten().collect()
    };
    let source_alters: &[(&str, &str)] = &[
        ("fingerprint", "ALTER TABLE sources ADD COLUMN fingerprint TEXT"),
        ("capabilities", "ALTER TABLE sources ADD COLUMN capabilities TEXT NOT NULL DEFAULT 'list,reference'"),
        ("cursor", "ALTER TABLE sources ADD COLUMN cursor TEXT"),
        ("device_id", "ALTER TABLE sources ADD COLUMN device_id INTEGER"),
        ("timezone_hint", "ALTER TABLE sources ADD COLUMN timezone_hint TEXT"),
        ("meta_json", "ALTER TABLE sources ADD COLUMN meta_json TEXT NOT NULL DEFAULT '{}'"),
    ];
    for (name, sql) in source_alters {
        if !source_cols.contains(*name) {
            conn.execute(sql, [])?;
        }
    }
    let action_cols: std::collections::HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(actions)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.flatten().collect()
    };
    if !action_cols.contains("actor") {
        conn.execute("ALTER TABLE actions ADD COLUMN actor TEXT", [])?;
    }
    let album_cols: std::collections::HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(albums)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.flatten().collect()
    };
    if !album_cols.contains("sync_uid") {
        conn.execute("ALTER TABLE albums ADD COLUMN sync_uid TEXT", [])?;
    }
    let project_cols: std::collections::HashSet<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(projects)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        rows.flatten().collect()
    };
    if !project_cols.contains("sync_uid") {
        conn.execute("ALTER TABLE projects ADD COLUMN sync_uid TEXT", [])?;
    }
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_albums_sync_uid
         ON albums(sync_uid) WHERE sync_uid IS NOT NULL",
        [],
    )?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_projects_sync_uid
         ON projects(sync_uid) WHERE sync_uid IS NOT NULL",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_source ON media(source_id)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_emb ON media(emb_model)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_scene ON media(scene_group)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_asset ON media(asset_id)",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_media_batch ON media(batch_id)",
        [],
    )?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_sources_fingerprint
         ON sources(fingerprint) WHERE fingerprint IS NOT NULL",
        [],
    )?;
    Ok(())
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// —— 有效状态查询片段（排除已撤销 action 的最新事件）——
pub const EFF_DECISION: &str = "LEFT JOIN (
    SELECT v.media_id AS mid, NULLIF(v.decision, '') AS decision
    FROM verdicts v
    JOIN (SELECT v2.media_id AS mm, MAX(v2.id) AS mx
          FROM verdicts v2 JOIN actions a2 ON a2.id = v2.action_id AND a2.undone = 0
          WHERE v2.decision IS NOT NULL GROUP BY v2.media_id) lm ON lm.mx = v.id
) vd ON vd.mid = m.id";

pub const EFF_STARS: &str = "LEFT JOIN (
    SELECT v.media_id AS mid3,
           CASE WHEN v.stars < 0 THEN NULL ELSE v.stars END AS stars
    FROM verdicts v
    JOIN (SELECT v2.media_id AS mm3, MAX(v2.id) AS mx3
          FROM verdicts v2 JOIN actions a2 ON a2.id = v2.action_id AND a2.undone = 0
          WHERE v2.stars IS NOT NULL GROUP BY v2.media_id) lm3 ON lm3.mx3 = v.id
) vs ON vs.mid3 = m.id";

pub const EFF_TIME: &str = "LEFT JOIN (
    SELECT t.media_id AS mid4,
           CASE WHEN t.new_time < 0 THEN NULL ELSE t.new_time END AS eff
    FROM time_overrides t
    JOIN (SELECT t2.media_id AS mm4, MAX(t2.id) AS mx4
          FROM time_overrides t2 JOIN actions a3 ON a3.id = t2.action_id AND a3.undone = 0
          GROUP BY t2.media_id) lt ON lt.mx4 = t.id
) ot ON ot.mid4 = m.id";
