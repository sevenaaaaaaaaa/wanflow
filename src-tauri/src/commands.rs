//! Tauri 命令层：前端 ↔ 旁车库。所有命令同步、快速返回；
//! 扫描在后台线程跑，进度用事件推送。

use crate::db::{EFF_DECISION, EFF_STARS, EFF_TIME};
use crate::source::{self, ImportOptions, ImportStage, SourceProvider};
use crate::{db, state::{AppState, ScanStatus, ScanSummary}, timefix};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager, State};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ============ 扫描与导入 ============

pub(crate) fn guard_scan(state: &State<'_, AppState>) -> Result<(), String> {
    let mut s = lock(&state.scan);
    if s.running {
        return Err("已有导入/扫描在进行中".into());
    }
    *s = ScanStatus { running: true, phase: "准备中".into(), ..Default::default() };
    // 上一轮如果被取消过，取消位还留着；每次开始前清零，否则新任务会立刻「被停止」
    state.cancel_scan.store(false, Ordering::Relaxed);
    Ok(())
}

/// 把导入阶段的进度映射成界面上的阶段文案（文案口径基本沿用旧版）。
fn make_import_progress(
    app: AppHandle,
    kind: String,
) -> impl Fn(ImportStage, usize, usize, &str) {
    move |stage, done, total, current| {
        let phase = match (kind.as_str(), stage) {
            ("webdav", ImportStage::List) => "发现文件",
            ("webdav", ImportStage::Materialize) => "下载中",
            ("webdav", ImportStage::Process) => "扫描中",
            ("photos", ImportStage::List) => "导入图库",
            ("photos", ImportStage::Materialize) => "导入图库",
            ("photos", ImportStage::Process) => "导入图库",
            ("mobile", _) => "导入手机相册",
            _ => "扫描中",
        };
        let status = ScanStatus {
            running: true,
            phase: phase.into(),
            done,
            total,
            current: current.into(),
        };
        let _ = app.emit("scan://progress", &status);
        // 前端轮询 get_scan_status：状态同步写入共享状态，导入进度条才不会一直停在「准备中」。
        if let Some(state) = app.try_state::<AppState>() {
            *lock(&state.scan) = status;
        }
    }
}

/// 文件夹类导入（本地文件夹 / QQ·微信导出目录）
#[tauri::command]
pub fn import_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    kind: String,
    label: String,
) -> Result<(), String> {
    let root = PathBuf::from(&path);
    if !root.is_dir() {
        return Err(format!("文件夹不存在: {path}"));
    }
    if !["folder", "qq"].contains(&kind.as_str()) {
        return Err(format!("未知来源类型: {kind}"));
    }
    guard_scan(&state)?;
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app2 = app.clone();
        let cache2 = cache.clone();
        let run = move |conn: &mut Connection| -> Result<ScanSummary, String> {
            let provider = source::folder::FolderProvider::new(&kind, root.clone(), label.clone())?;
            let progress = make_import_progress(app2, kind.clone());
            let should_stop = || cancel.load(Ordering::Relaxed);
            source::import_from_source(
                conn,
                &cache2,
                &provider,
                ImportOptions {
                    source_id: None,
                    label: Some(label.clone()),
                    progress: &progress,
                    should_stop: &should_stop,
                },
            )
        };
        with_scan_conn(app, cache, run);
    });
    Ok(())
}

/// 移动端系统相册选择器返回的临时路径 / content URI：
/// 复制到 App 私有导入区后走统一的文件夹 Provider 扫描入库。
#[tauri::command]
pub fn import_mobile_media(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有选择照片或视频".into());
    }
    guard_scan(&state)?;
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app2 = app.clone();
        let cache2 = cache.clone();
        let run = move |conn: &mut Connection| -> Result<ScanSummary, String> {
            let staged = crate::mobile::stage_picked(&app2, &cache2, &paths)?;
            if staged.copied == 0 {
                return Err(if staged.failed > 0 {
                    format!("所选 {} 个文件都没能复制，请重试", staged.failed)
                } else {
                    "没有可导入的照片或视频".into()
                });
            }
            let provider = source::folder::FolderProvider::new(
                "mobile",
                staged.batch_dir.clone(),
                staged.label.clone(),
            )?;
            let progress = make_import_progress(app2, "mobile".into());
            let should_stop = || cancel.load(Ordering::Relaxed);
            source::import_from_source(
                conn,
                &cache2,
                &provider,
                ImportOptions {
                    source_id: None,
                    label: Some(staged.label.clone()),
                    progress: &progress,
                    should_stop: &should_stop,
                },
            )
        };
        with_scan_conn(app, cache, run);
    });
    Ok(())
}

/// 当前运行平台（macos / windows / linux / ios / android），前端据此隐藏或提示平台专属入口。
#[tauri::command]
pub fn app_platform() -> &'static str {
    std::env::consts::OS
}

/// 同步系统状态栏/导航栏图标明暗（目前 Android 生效，其他平台为空操作）。
#[tauri::command]
pub async fn set_system_bars(app: AppHandle, dark: bool) {
    crate::mobile::set_system_bars(&app, dark);
}

/// macOS 照片图库导入（默认路径）
#[tauri::command]
pub fn import_photos_library(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    start_photos_import(app, state, source::photos::default_library_path())
}

/// macOS 照片图库导入（指定图库路径）
#[tauri::command]
pub fn import_photos_library_at(
    app: AppHandle,
    state: State<'_, AppState>,
    library_path: String,
) -> Result<(), String> {
    let trimmed = library_path.trim();
    if trimmed.is_empty() {
        return Err("请选择照片图库".into());
    }
    start_photos_import(app, state, PathBuf::from(trimmed))
}

fn start_photos_import(
    app: AppHandle,
    state: State<'_, AppState>,
    library: PathBuf,
) -> Result<(), String> {
    // 与原实现一致：先在命令调用线程检查图库是否存在，错误直接回给弹窗。
    source::photos::PhotosProvider::new(library.clone()).test()?;
    guard_scan(&state)?;
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app2 = app.clone();
        let cache2 = cache.clone();
        let run = move |conn: &mut Connection| -> Result<ScanSummary, String> {
            let provider = source::photos::PhotosProvider::new(library);
            let progress = make_import_progress(app2, "photos".into());
            let should_stop = || cancel.load(Ordering::Relaxed);
            source::import_from_source(
                conn,
                &cache2,
                &provider,
                ImportOptions {
                    source_id: None,
                    label: None,
                    progress: &progress,
                    should_stop: &should_stop,
                },
            )
        };
        with_scan_conn(app, cache, run);
    });
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebdavConfig {
    pub url: String,
    pub username: String,
    pub password: String,
    pub remote_path: String,
}

#[tauri::command]
pub fn import_webdav(app: AppHandle, state: State<'_, AppState>, config: WebdavConfig) -> Result<(), String> {
    guard_scan(&state)?;
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app2 = app.clone();
        let cache2 = cache.clone();
        let run = move |conn: &mut Connection| -> Result<ScanSummary, String> {
            let provider = source::webdav_provider::WebdavProvider::new(
                &config.url,
                &config.username,
                &config.password,
                &config.remote_path,
            )?;
            let progress = make_import_progress(app2, "webdav".into());
            let should_stop = || cancel.load(Ordering::Relaxed);
            source::import_from_source(
                conn,
                &cache2,
                &provider,
                ImportOptions {
                    source_id: None,
                    label: None,
                    progress: &progress,
                    should_stop: &should_stop,
                },
            )
        };
        with_scan_conn(app, cache, run);
    });
    Ok(())
}

/// 重新扫描某个来源（增量）
#[tauri::command]
pub fn rescan_source(app: AppHandle, state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let (kind, label, root, url, username, remote, meta_json): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = {
        let conn = lock(&state.db);
        conn.query_row(
            "SELECT kind, label, root_path, url, username, remote_path, meta_json
             FROM sources WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(|_| "来源不存在".to_string())?
    };
    guard_scan(&state)?;
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_scan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let app2 = app.clone();
        let cache2 = cache.clone();
        let run = move |conn: &mut Connection| -> Result<ScanSummary, String> {
            let progress = make_import_progress(app2, kind.clone());
            let should_stop = || cancel.load(Ordering::Relaxed);
            let make_opts = || ImportOptions {
                source_id: Some(id),
                label: None,
                progress: &progress,
                should_stop: &should_stop,
            };
            match kind.as_str() {
                "folder" | "qq" | "mobile" => {
                    let root = root.ok_or("来源缺少路径")?;
                    let provider = source::folder::FolderProvider::new(&kind, PathBuf::from(root), label)?;
                    source::import_from_source(conn, &cache2, &provider, make_opts())
                }
                "photos" => {
                    let library = photos_library_from_source(root.as_deref(), meta_json.as_deref());
                    let provider = source::photos::PhotosProvider::new(library);
                    source::import_from_source(conn, &cache2, &provider, make_opts())
                }
                "webdav" => {
                    let url = url.ok_or("来源缺少地址")?;
                    let username = username.ok_or("来源缺少用户名")?;
                    let kr = keyring::Entry::new("wanflow-webdav", &format!("source-{id}"))
                        .map_err(|e| e.to_string())?;
                    let password = kr
                        .get_password()
                        .map_err(|_| "钥匙串里找不到密码，请删除来源后重新导入".to_string())?;
                    let provider = source::webdav_provider::WebdavProvider::new(
                        &url,
                        &username,
                        &password,
                        &remote.unwrap_or_default(),
                    )?;
                    source::import_from_source(conn, &cache2, &provider, make_opts())
                }
                other => Err(format!("未知来源类型: {other}")),
            }
        };
        with_scan_conn(app, cache, run);
    });
    Ok(())
}

fn photos_library_from_source(root_path: Option<&str>, meta_json: Option<&str>) -> PathBuf {
    if let Some(meta) = meta_json.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()) {
        if let Some(lib) = meta
            .get("library")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            return PathBuf::from(lib);
        }
    }
    if let Some(root) = root_path {
        let p = Path::new(root);
        if p.file_name().and_then(|n| n.to_str()) == Some("originals") {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    return parent.to_path_buf();
                }
            }
        }
    }
    source::photos::default_library_path()
}

/// 解除来源关联（文件与决策保留，仅把 media/carriers 的来源关联断开）
#[tauri::command]
pub fn unlink_source(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let mut conn = lock(&state.db);
    unlink_source_conn(&mut conn, id)
}

fn unlink_source_conn(conn: &mut Connection, id: i64) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("UPDATE carriers SET source_id = NULL, batch_id = NULL WHERE source_id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.execute("UPDATE media SET source_id = NULL, batch_id = NULL WHERE source_id = ?1", [id])
        .map_err(|e| e.to_string())?;
    // import_batches.source_id 是 NOT NULL 外键；先断开 media/carriers 的 batch_id，再删批次。
    tx.execute("DELETE FROM import_batches WHERE source_id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM sources WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceItem {
    pub id: i64,
    pub kind: String,
    pub label: String,
    pub root_path: Option<String>,
    pub url: Option<String>,
    pub last_scanned: Option<i64>,
    pub media_count: i64,
    pub capabilities: Vec<String>,
    pub device_id: Option<i64>,
    pub device_name: Option<String>,
    /// 旧版本重复导入留下的同指纹来源：指向最早那条（只提示，不自动删除）
    pub duplicate_of: Option<i64>,
}

#[tauri::command]
pub fn list_sources(state: State<'_, AppState>) -> Result<Vec<SourceItem>, String> {
    let conn = lock(&state.db);
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.kind, s.label, s.root_path, s.url, s.last_scanned,
                    CASE WHEN EXISTS(SELECT 1 FROM carriers c WHERE c.source_id = s.id)
                         THEN (SELECT COUNT(*) FROM carriers c WHERE c.source_id = s.id)
                         ELSE (SELECT COUNT(*) FROM media m WHERE m.source_id = s.id) END,
                    s.capabilities,
                    COALESCE(s.device_id, (SELECT id FROM devices ORDER BY id LIMIT 1)),
                    COALESCE(d.name, (SELECT name FROM devices ORDER BY id LIMIT 1)),
                    s.username, s.remote_path
             FROM sources s
             LEFT JOIN devices d ON d.id = s.device_id
             ORDER BY s.id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(SourceItem, String)> = stmt
        .query_map([], |r| {
            let caps: String = r.get(7)?;
            let item = SourceItem {
                id: r.get(0)?,
                kind: r.get(1)?,
                label: r.get(2)?,
                root_path: r.get(3)?,
                url: r.get(4)?,
                last_scanned: r.get(5)?,
                media_count: r.get(6)?,
                capabilities: source::parse_capabilities(&caps),
                device_id: r.get(8)?,
                device_name: r.get(9)?,
                duplicate_of: None,
            };
            let username: Option<String> = r.get(10)?;
            let remote: Option<String> = r.get(11)?;
            let fp = crate::migrations::source_fingerprint(
                &item.kind,
                item.root_path.as_deref(),
                item.url.as_deref(),
                username.as_deref(),
                remote.as_deref(),
            );
            Ok((item, fp))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    let mut earliest: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for (item, fp) in &rows {
        earliest
            .entry(fp.clone())
            .and_modify(|v| *v = (*v).min(item.id))
            .or_insert(item.id);
    }
    let mut items = Vec::with_capacity(rows.len());
    for (mut item, fp) in rows {
        let min = earliest[&fp];
        if min != item.id {
            item.duplicate_of = Some(min);
        }
        items.push(item);
    }
    Ok(items)
}

// ============ 设备 ============

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceItem {
    pub id: i64,
    pub name: String,
    pub owner_person_id: Option<i64>,
    pub owner_name: Option<String>,
    pub platform: Option<String>,
    pub timezone: Option<String>,
    pub clock_offset_sec: i64,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
}

#[tauri::command]
pub fn list_devices(state: State<'_, AppState>) -> Result<Vec<DeviceItem>, String> {
    let conn = lock(&state.db);
    let mut stmt = conn
        .prepare(
            "SELECT d.id, d.name, d.owner_person_id, p.name, d.platform, d.timezone,
                    d.clock_offset_sec, d.created_at, d.last_seen_at
             FROM devices d LEFT JOIN persons p ON p.id = d.owner_person_id
             ORDER BY d.id",
        )
        .map_err(|e| e.to_string())?;
    let items = stmt
        .query_map([], |r| {
            Ok(DeviceItem {
                id: r.get(0)?,
                name: r.get(1)?,
                owner_person_id: r.get(2)?,
                owner_name: r.get(3)?,
                platform: r.get(4)?,
                timezone: r.get(5)?,
                clock_offset_sec: r.get(6)?,
                created_at: r.get(7)?,
                last_seen_at: r.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    Ok(items)
}

fn validate_owner(conn: &Connection, owner: Option<i64>) -> Result<(), String> {
    if let Some(pid) = owner {
        let exists: i64 = conn
            .query_row("SELECT COUNT(*) FROM persons WHERE id = ?1", [pid], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if exists == 0 {
            return Err("家人不存在".into());
        }
    }
    Ok(())
}

pub(crate) fn create_device_conn(
    conn: &Connection,
    name: &str,
    owner_person_id: Option<i64>,
) -> Result<i64, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("设备名不能为空".into());
    }
    validate_owner(conn, owner_person_id)?;
    conn.execute(
        "INSERT INTO devices(name, owner_person_id, created_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![name, owner_person_id, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

#[tauri::command]
pub fn create_device(
    state: State<'_, AppState>,
    name: String,
    owner_person_id: Option<i64>,
) -> Result<i64, String> {
    let conn = lock(&state.db);
    create_device_conn(&conn, &name, owner_person_id)
}

pub(crate) fn set_device_owner_conn(
    conn: &Connection,
    id: i64,
    owner_person_id: Option<i64>,
) -> Result<(), String> {
    validate_owner(conn, owner_person_id)?;
    let changed = conn
        .execute(
            "UPDATE devices SET owner_person_id = ?1 WHERE id = ?2",
            rusqlite::params![owner_person_id, id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("设备不存在".into());
    }
    Ok(())
}

#[tauri::command]
pub fn set_device_owner(
    state: State<'_, AppState>,
    id: i64,
    owner_person_id: Option<i64>,
) -> Result<(), String> {
    let conn = lock(&state.db);
    set_device_owner_conn(&conn, id, owner_person_id)
}

#[tauri::command]
pub fn set_device_name(state: State<'_, AppState>, id: i64, name: String) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("设备名不能为空".into());
    }
    let conn = lock(&state.db);
    let changed = conn
        .execute("UPDATE devices SET name = ?1 WHERE id = ?2", rusqlite::params![name, id])
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err("设备不存在".into());
    }
    Ok(())
}

/// 把来源归属到某台设备：同时更新该来源下已有照片与副本的设备标记。
pub(crate) fn set_source_device_conn(
    conn: &mut Connection,
    source_id: i64,
    device_id: i64,
) -> Result<(), String> {
    let src_exists: i64 = conn
        .query_row("SELECT COUNT(*) FROM sources WHERE id = ?1", [source_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if src_exists == 0 {
        return Err("来源不存在".into());
    }
    let dev_exists: i64 = conn
        .query_row("SELECT COUNT(*) FROM devices WHERE id = ?1", [device_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if dev_exists == 0 {
        return Err("设备不存在".into());
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE sources SET device_id = ?1 WHERE id = ?2",
        rusqlite::params![device_id, source_id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE carriers SET device_id = ?1 WHERE source_id = ?2",
        rusqlite::params![device_id, source_id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE media SET device_id = ?1 WHERE source_id = ?2",
        rusqlite::params![device_id, source_id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn set_source_device(
    state: State<'_, AppState>,
    source_id: i64,
    device_id: i64,
) -> Result<(), String> {
    let mut conn = lock(&state.db);
    set_source_device_conn(&mut conn, source_id, device_id)
}

// —— 导入流程辅助 ——

/// 后台线程统一入口：独立连接跑任务，结束时收尾发事件
fn with_scan_conn(
    app: AppHandle,
    cache: PathBuf,
    run: impl FnOnce(&mut Connection) -> Result<ScanSummary, String> + Send + 'static,
) {
    let mut conn = match db::init(&cache.join("wanflow.db")) {
        Ok(c) => c,
        Err(e) => {
            finish_scan(&app, ScanSummary::default(), format!("数据库打开失败: {e}"));
            return;
        }
    };
    // 扫描线程里有多处 expect()（磁盘满、库被锁时会炸）。一旦 panic 逃出去，
    // finish_scan 就不会执行，running 永远为 true —— 之后每次导入都被
    // 「已有导入/扫描在进行中」拒绝，用户只能强杀 App。这里兜住 panic 并必定收尾。
    match run_guarded(|| run(&mut conn)) {
        Ok(summary) => finish_scan(&app, summary, String::new()),
        Err(e) => finish_scan(&app, ScanSummary::default(), e),
    }
}

/// 跑一个可能 panic 的任务，把 panic 变成 Err —— 保证调用方一定会走到收尾逻辑。
fn run_guarded<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(r) => r,
        Err(payload) => Err(panic_text(payload)),
    }
}

/// 把 panic 载荷转成一句能写进状态栏的话。
fn panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    let detail = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知错误".to_string()
    };
    format!("扫描中断（内部错误，已自动恢复，可以重试）：{detail}")
}

// ============ 查询 ============

fn finish_scan(app: &AppHandle, summary: ScanSummary, error: String) {
    let state = app.state::<AppState>();
    {
        let mut s = lock(&state.scan);
        *s = ScanStatus { running: false, phase: if error.is_empty() { "完成".into() } else { error.clone() }, ..Default::default() };
    }
    state.cancel_scan.store(false, Ordering::Relaxed);
    let _ = app.emit("scan://done", &summary);
}

#[tauri::command]
pub fn get_scan_status(state: State<'_, AppState>) -> ScanStatus {
    lock(&state.scan).clone()
}

/// 请求停止正在进行的导入 / 分析。
/// 真正的停止发生在下一个「块边界」（扫描 64 张、分析 50 张）：
/// 已完成的事务保留，所以停下来不会留下半条数据。
#[tauri::command]
pub fn cancel_task(kind: String, state: State<'_, AppState>) -> Result<bool, String> {
    let (flag, running) = match kind.as_str() {
        "scan" => (&state.cancel_scan, lock(&state.scan).running),
        "analyze" => (&state.cancel_analyze, lock(&state.analyze).running),
        other => return Err(format!("未知任务类型: {other}")),
    };
    if !running {
        return Ok(false);
    }
    flag.store(true, Ordering::Relaxed);
    Ok(true)
}

// ============ 查询 ============

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub decision: Option<String>,
    pub sort: Option<String>,
    pub dir: Option<String>,
    pub dup_only: Option<bool>,
    /// 只看带这个标签的照片（v0.3 批量属性）
    pub tag_id: Option<i64>,
    /// 只看某本精选集里的照片（v0.3 按相册视图浏览）
    pub album_id: Option<i64>,
    /// 只看某位家人出现的照片（faces.person_id）
    pub person_id: Option<i64>,
    /// 只看某个来源的照片（统一素材池 carriers.source_id，回退 media.source_id）
    pub source_id: Option<i64>,
    /// 只看某台设备导入的照片（media.device_id 或 carriers.device_id）
    pub device_id: Option<i64>,
    /// 只看某个项目/智能项目：手工项目按成员，智能项目展开保存的筛选条件
    pub project_id: Option<i64>,
    /// 只看照片图库（Photos）里标为收藏的照片
    pub favorite_only: Option<bool>,
    /// 照片图库相簿名 / 关键词 / 人物（来自 Photos 副本 meta_json）
    pub photos_album: Option<String>,
    pub photos_keyword: Option<String>,
    pub photos_person: Option<String>,
    /// 折叠同一素材的多个副本：每个 asset 只返回一条（默认关闭，行为不变）
    #[serde(default)]
    pub collapse_duplicates: Option<bool>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct MediaMetadata {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub software: Option<String>,
    pub exif_offset_min: Option<i64>,
    pub gps_lat: Option<f64>,
    pub gps_lon: Option<f64>,
    /// 来源系统元数据（Photos：favorite/keywords/albums/persons/title/description 等）
    pub source_meta: Option<serde_json::Value>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: i64,
    pub path: String,
    pub filename: String,
    pub kind: String,
    pub size_bytes: i64,
    pub thumb: Option<String>,
    pub preview: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub dup_group: Option<i64>,
    pub decision: Option<String>,
    pub stars: Option<i64>,
    pub eff_time: i64,
    pub time_source: String,
    pub time_confidence: i64,
    pub quality: Option<f64>,
    pub sharpness: Option<f64>,
    pub exposure: Option<f64>,
    pub burst_group: Option<i64>,
    pub burst_best: Option<i64>,
    /// 场景键（= 场景首张 media id）；未建索引时为 None
    pub scene_group: Option<i64>,
    /// 统一素材池字段（单独查询回填，不动 MEDIA_COLS 列序）
    #[serde(default)]
    pub asset_id: Option<i64>,
    #[serde(default)]
    pub source_id: Option<i64>,
    #[serde(default)]
    pub device_id: Option<i64>,
    #[serde(default)]
    pub carrier_count: i64,
    /// 当前生效的标签名列表（按名称排序）
    #[serde(default)]
    pub tags: Vec<String>,
    /// 相机 / GPS / 来源系统元数据（独立查询回填）
    #[serde(default)]
    pub metadata: Option<MediaMetadata>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListResult {
    pub items: Vec<MediaItem>,
    pub total: i64,
}

#[tauri::command]
pub fn list_media(state: State<'_, AppState>, query: ListQuery) -> Result<ListResult, String> {
    let conn = lock(&state.db);
    list_media_conn(&conn, &query).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_media_filters(
    where_clauses: &mut Vec<String>,
    decision: Option<&str>,
    dup_only: bool,
    tag_id: Option<i64>,
    album_id: Option<i64>,
    person_id: Option<i64>,
    source_id: Option<i64>,
    device_id: Option<i64>,
) {
    match decision {
        Some("unreviewed") => where_clauses.push("vd.decision IS NULL".into()),
        Some(d @ ("keep" | "reject" | "pending")) => {
            where_clauses.push(format!("vd.decision = '{d}'"));
        }
        _ => {}
    }
    if dup_only {
        where_clauses.push("m.dup_group IS NOT NULL".into());
    }
    if let Some(tag) = tag_id {
        where_clauses.push(format!(
            "EXISTS (SELECT 1 FROM tag_members tm WHERE tm.media_id = m.id AND tm.tag_id = {tag})"
        ));
    }
    if let Some(album) = album_id {
        where_clauses.push(format!(
            "EXISTS (SELECT 1 FROM album_members am WHERE am.media_id = m.id AND am.album_id = {album})"
        ));
    }
    if let Some(person) = person_id {
        where_clauses.push(format!(
            "EXISTS (SELECT 1 FROM faces f WHERE f.media_id = m.id AND f.person_id = {person})"
        ));
    }
    if let Some(source) = source_id {
        where_clauses.push(format!(
            "(m.source_id = {source} OR EXISTS (SELECT 1 FROM carriers c WHERE c.media_id = m.id AND c.source_id = {source}))"
        ));
    }
    if let Some(device) = device_id {
        where_clauses.push(format!(
            "(m.device_id = {device} OR EXISTS (SELECT 1 FROM carriers c WHERE c.media_id = m.id AND c.device_id = {device}))"
        ));
    }
}

pub(crate) fn push_favorite_filter(where_clauses: &mut Vec<String>, favorite_only: bool) {
    if favorite_only {
        where_clauses.push(
            "EXISTS (SELECT 1 FROM carriers c WHERE c.media_id = m.id AND json_valid(c.meta_json) AND json_extract(c.meta_json, '$.favorite') = 1)"
                .into(),
        );
    }
}

fn sql_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn push_photos_array_filter(where_clauses: &mut Vec<String>, field: &str, value: Option<&str>) {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return;
    };
    let lit = sql_literal(value);
    where_clauses.push(format!(
        "EXISTS (
            SELECT 1 FROM carriers c,
                 json_each(CASE WHEN json_valid(c.meta_json) THEN c.meta_json ELSE '{{}}' END, '$.{field}') je
            WHERE c.media_id = m.id AND je.type = 'text' AND je.value = {lit}
        )"
    ));
}

pub(crate) fn push_photos_meta_filters(
    where_clauses: &mut Vec<String>,
    album: Option<&str>,
    keyword: Option<&str>,
    person: Option<&str>,
) {
    push_photos_array_filter(where_clauses, "albums", album);
    push_photos_array_filter(where_clauses, "keywords", keyword);
    push_photos_array_filter(where_clauses, "persons", person);
}

pub(crate) fn list_media_conn(conn: &Connection, query: &ListQuery) -> rusqlite::Result<ListResult> {
    let mut where_clauses = vec!["1=1".to_string()];
    push_media_filters(
        &mut where_clauses,
        query.decision.as_deref(),
        query.dup_only.unwrap_or(false),
        query.tag_id,
        query.album_id,
        query.person_id,
        query.source_id,
        query.device_id,
    );
    push_favorite_filter(&mut where_clauses, query.favorite_only.unwrap_or(false));
    push_photos_meta_filters(
        &mut where_clauses,
        query.photos_album.as_deref(),
        query.photos_keyword.as_deref(),
        query.photos_person.as_deref(),
    );
    if let Some(project_id) = query.project_id {
        where_clauses.extend(crate::projects::project_where_clauses(conn, project_id)?);
    }
    let where_sql = where_clauses.join(" AND ");

    let dir_sql = if query.dir.as_deref() == Some("asc") { "ASC" } else { "DESC" };

    let base_sql = format!(
        "FROM media m
         {EFF_DECISION}
         {EFF_STARS}
         {EFF_TIME}
         WHERE {where_sql}"
    );

    let collapse = query.collapse_duplicates.unwrap_or(false);
    let (sql, total) = if collapse {
        // 折叠视图：先按当前筛选得到 matched（列序与 MEDIA_COLS 一致），
        // 再按 asset 分组取最早的一条。asset_id 为空的老数据每行自成一组。
        // 折叠只是显示层开关，不改动任何 media 的决策/标签。
        let matched = format!("matched AS (SELECT {MEDIA_COLS}, m.asset_id AS asset_id {base_sql})");
        let total: i64 = conn.query_row(
            &format!(
                "WITH {matched} SELECT COUNT(*) FROM (
                     SELECT 1 FROM matched GROUP BY COALESCE(asset_id, -id)
                 )"
            ),
            [],
            |r| r.get(0),
        )?;
        let order_outer = match query.sort.as_deref().unwrap_or("added") {
            "time" => "eff",
            "name" => "LOWER(filename)",
            "size" => "size_bytes",
            "stars" => "(stars IS NULL), stars",
            "quality" => "COALESCE(quality, -1)",
            _ => "id",
        };
        let sql = format!(
            "WITH {matched},
             ranked AS (
                 SELECT matched.*,
                        ROW_NUMBER() OVER (PARTITION BY COALESCE(asset_id, -id) ORDER BY id ASC) AS rn
                 FROM matched
             )
             SELECT * FROM ranked WHERE rn = 1
             ORDER BY {order_outer} {dir_sql}, id {dir_sql}
             LIMIT ?1 OFFSET ?2"
        );
        (sql, total)
    } else {
        let order = match query.sort.as_deref().unwrap_or("added") {
            "time" => "eff",
            "name" => "LOWER(m.filename)",
            "size" => "m.size_bytes",
            "stars" => "(vs.stars IS NULL), vs.stars",
            "quality" => "COALESCE(m.quality, -1)",
            _ => "m.id",
        };
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) {base_sql}"),
            [],
            |r| r.get(0),
        )?;
        let sql = format!(
            "SELECT {MEDIA_COLS}
             {base_sql}
             ORDER BY {order} {dir_sql}, m.id {dir_sql}
             LIMIT ?1 OFFSET ?2"
        );
        (sql, total)
    };

    let mut stmt = conn.prepare(&sql)?;
    let mut items: Vec<MediaItem> = stmt
        .query_map(
            rusqlite::params![query.limit.unwrap_or(200), query.offset.unwrap_or(0)],
            map_media_item,
        )?
        .flatten()
        .collect();
    attach_media_pool(conn, &mut items)?;
    attach_tags(conn, &mut items)?;
    attach_media_metadata(conn, &mut items)?;

    Ok(ListResult { items, total })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CarrierItem {
    pub id: i64,
    pub asset_id: i64,
    pub media_id: Option<i64>,
    pub source_id: Option<i64>,
    pub source_label: Option<String>,
    pub source_kind: Option<String>,
    pub device_id: Option<i64>,
    pub device_name: Option<String>,
    pub locator: String,
    pub locator_kind: String,
    pub cached_path: Option<String>,
    pub size_bytes: i64,
    pub mtime: Option<i64>,
    pub etag: Option<String>,
    pub availability: String,
    pub is_primary: bool,
    pub batch_id: Option<i64>,
    pub last_seen_at: Option<i64>,
    pub media_path: Option<String>,
}

/// 同一个逻辑素材（asset）的所有物理副本与来源。
#[tauri::command]
pub fn asset_carriers(state: State<'_, AppState>, asset_id: i64) -> Result<Vec<CarrierItem>, String> {
    let conn = lock(&state.db);
    asset_carriers_conn(&conn, asset_id).map_err(|e| e.to_string())
}

pub(crate) fn asset_carriers_conn(conn: &Connection, asset_id: i64) -> rusqlite::Result<Vec<CarrierItem>> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.asset_id, c.media_id, c.source_id,
                s.label, s.kind,
                COALESCE(c.device_id, s.device_id),
                d.name,
                c.locator, c.locator_kind, c.cached_path, c.size_bytes, c.mtime, c.etag,
                c.availability, c.is_primary, c.batch_id, c.last_seen_at, m.path
         FROM carriers c
         LEFT JOIN sources s ON s.id = c.source_id
         LEFT JOIN devices d ON d.id = COALESCE(c.device_id, s.device_id)
         LEFT JOIN media m ON m.id = c.media_id
         WHERE c.asset_id = ?1
         ORDER BY c.is_primary DESC, c.id ASC",
    )?;
    let rows = stmt.query_map([asset_id], |r| {
        Ok(CarrierItem {
            id: r.get(0)?,
            asset_id: r.get(1)?,
            media_id: r.get(2)?,
            source_id: r.get(3)?,
            source_label: r.get(4)?,
            source_kind: r.get(5)?,
            device_id: r.get(6)?,
            device_name: r.get(7)?,
            locator: r.get(8)?,
            locator_kind: r.get(9)?,
            cached_path: r.get(10)?,
            size_bytes: r.get(11)?,
            mtime: r.get(12)?,
            etag: r.get(13)?,
            availability: r.get(14)?,
            is_primary: r.get::<_, i64>(15)? != 0,
            batch_id: r.get(16)?,
            last_seen_at: r.get(17)?,
            media_path: r.get(18)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MediaPoolInfo {
    pub asset_id: Option<i64>,
    pub source_id: Option<i64>,
    pub device_id: Option<i64>,
    pub carrier_count: i64,
}

pub(crate) fn media_pool_map(
    conn: &Connection,
    ids: &[i64],
) -> rusqlite::Result<std::collections::HashMap<i64, MediaPoolInfo>> {
    let mut map = std::collections::HashMap::new();
    if ids.is_empty() {
        return Ok(map);
    }
    let id_list = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT m.id, m.asset_id, m.source_id, m.device_id,
                CASE WHEN m.asset_id IS NOT NULL
                     THEN (SELECT COUNT(*) FROM carriers c WHERE c.asset_id = m.asset_id)
                     ELSE (SELECT COUNT(*) FROM carriers c WHERE c.media_id = m.id)
                END
         FROM media m WHERE m.id IN ({id_list})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            MediaPoolInfo {
                asset_id: r.get(1)?,
                source_id: r.get(2)?,
                device_id: r.get(3)?,
                carrier_count: r.get(4)?,
            },
        ))
    })?;
    for row in rows.flatten() {
        map.insert(row.0, row.1);
    }
    Ok(map)
}

pub(crate) fn apply_media_pool(item: &mut MediaItem, info: &MediaPoolInfo) {
    item.asset_id = info.asset_id;
    item.source_id = info.source_id;
    item.device_id = info.device_id;
    item.carrier_count = info.carrier_count;
}

/// 批量回填当前页照片的素材池字段（asset/source/device/carrierCount）。
fn attach_media_pool(conn: &Connection, items: &mut [MediaItem]) -> rusqlite::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = items.iter().map(|it| it.id).collect();
    let map = media_pool_map(conn, &ids)?;
    for it in items {
        if let Some(info) = map.get(&it.id) {
            apply_media_pool(it, info);
        }
    }
    Ok(())
}

/// 批量回填当前页照片的标签名列表，不动 MEDIA_COLS 列序，避免影响按列下标读的查询。
fn attach_tags(conn: &Connection, items: &mut [MediaItem]) -> rusqlite::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let id_list = items
        .iter()
        .map(|it| it.id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT tm.media_id, t.name
         FROM tag_members tm
         JOIN tags t ON t.id = tm.tag_id
         WHERE tm.media_id IN ({id_list})
         ORDER BY t.name COLLATE NOCASE"
    );
    let mut by_media: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows.flatten() {
        by_media.entry(row.0).or_default().push(row.1);
    }
    for it in items {
        if let Some(names) = by_media.remove(&it.id) {
            it.tags = names;
        }
    }
    Ok(())
}

/// 批量回填相机 / GPS / 来源系统元数据（Photos 等），同样不动 MEDIA_COLS 列序。
fn attach_media_metadata(conn: &Connection, items: &mut [MediaItem]) -> rusqlite::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let id_list = items
        .iter()
        .map(|it| it.id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut by_id: std::collections::HashMap<i64, MediaMetadata> = std::collections::HashMap::new();
    {
        let sql = format!(
            "SELECT id, camera_make, camera_model, software, exif_offset_min, gps_lat, gps_lon
             FROM media WHERE id IN ({id_list})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                MediaMetadata {
                    camera_make: r.get(1)?,
                    camera_model: r.get(2)?,
                    software: r.get(3)?,
                    exif_offset_min: r.get(4)?,
                    gps_lat: r.get(5)?,
                    gps_lon: r.get(6)?,
                    source_meta: None,
                },
            ))
        })?;
        for row in rows.flatten() {
            by_id.insert(row.0, row.1);
        }
    }
    {
        let sql = format!(
            "SELECT c.media_id, c.meta_json
             FROM carriers c
             LEFT JOIN sources s ON s.id = c.source_id
             WHERE c.media_id IN ({id_list})
             ORDER BY CASE WHEN s.kind = 'photos' THEN 0 ELSE 1 END, c.is_primary DESC, c.id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for (media_id, raw) in rows.flatten() {
            let Some(meta) = by_id.get_mut(&media_id) else {
                continue;
            };
            if meta.source_meta.is_some() {
                continue;
            }
            let parsed: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let has_value = parsed
                .as_object()
                .map(|m| m.values().any(|v| !v.is_null()))
                .unwrap_or(false);
            if has_value {
                meta.source_meta = Some(parsed);
            }
        }
    }
    for it in items {
        if let Some(meta) = by_id.remove(&it.id) {
            let empty = meta.camera_make.is_none()
                && meta.camera_model.is_none()
                && meta.software.is_none()
                && meta.exif_offset_min.is_none()
                && meta.gps_lat.is_none()
                && meta.gps_lon.is_none()
                && meta.source_meta.is_none();
            if !empty {
                it.metadata = Some(meta);
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetaFacet {
    pub name: String,
    pub count: i64,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PhotosMetaFacets {
    pub albums: Vec<MetaFacet>,
    pub keywords: Vec<MetaFacet>,
    pub persons: Vec<MetaFacet>,
}

fn photos_facets_for(conn: &Connection, field: &str) -> rusqlite::Result<Vec<MetaFacet>> {
    let sql = format!(
        "SELECT TRIM(CAST(je.value AS TEXT)) AS name, COUNT(DISTINCT c.media_id) AS n
         FROM carriers c,
              json_each(CASE WHEN json_valid(c.meta_json) THEN c.meta_json ELSE '{{}}' END, '$.{field}') je
         WHERE c.media_id IS NOT NULL
           AND je.type = 'text'
           AND TRIM(CAST(je.value AS TEXT)) <> ''
         GROUP BY TRIM(CAST(je.value AS TEXT))
         ORDER BY n DESC, name COLLATE NOCASE
         LIMIT 200"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(MetaFacet {
            name: r.get(0)?,
            count: r.get(1)?,
        })
    })?;
    rows.collect()
}

#[tauri::command]
pub fn photos_meta_facets(state: State<'_, AppState>) -> Result<PhotosMetaFacets, String> {
    let conn = lock(&state.db);
    photos_meta_facets_conn(&conn).map_err(|e| e.to_string())
}

pub(crate) fn photos_meta_facets_conn(conn: &Connection) -> rusqlite::Result<PhotosMetaFacets> {
    Ok(PhotosMetaFacets {
        albums: photos_facets_for(conn, "albums")?,
        keywords: photos_facets_for(conn, "keywords")?,
        persons: photos_facets_for(conn, "persons")?,
    })
}

#[tauri::command]
pub fn dup_members(state: State<'_, AppState>, group: i64) -> Result<Vec<MediaItem>, String> {
    group_members(&state, group, "dup_group")
}

#[tauri::command]
pub fn burst_members(state: State<'_, AppState>, group: i64) -> Result<Vec<MediaItem>, String> {
    group_members(&state, group, "burst_group")
}

fn group_members(state: &State<'_, AppState>, group: i64, col: &str) -> Result<Vec<MediaItem>, String> {
    let conn = lock(&state.db);
    let sql = format!(
        "SELECT {MEDIA_COLS}
         FROM media m
         {EFF_DECISION} {EFF_STARS} {EFF_TIME}
         WHERE m.{col} = ?1
         ORDER BY eff ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut items = stmt
        .query_map([group], map_media_item)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect::<Vec<_>>();
    attach_media_pool(&conn, &mut items).map_err(|e| e.to_string())?;
    Ok(items)
}

pub(crate) fn map_media_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<MediaItem> {
    Ok(MediaItem {
        id: r.get(0)?,
        path: r.get(1)?,
        filename: r.get(2)?,
        kind: r.get(3)?,
        size_bytes: r.get(4)?,
        thumb: r.get(5)?,
        preview: r.get(6)?,
        width: r.get(7)?,
        height: r.get(8)?,
        dup_group: r.get(9)?,
        time_source: r.get(10)?,
        time_confidence: r.get(11)?,
        eff_time: r.get(12)?,
        decision: r.get(13)?,
        stars: r.get(14)?,
        quality: r.get(15)?,
        sharpness: r.get(16)?,
        exposure: r.get(17)?,
        burst_group: r.get(18)?,
        burst_best: r.get(19)?,
        scene_group: r.get(20)?,
        asset_id: None,
        source_id: None,
        device_id: None,
        carrier_count: 0,
        tags: Vec::new(),
        metadata: None,
    })
}

/// 媒体查询的公共 SELECT 列（含 M2 质量/连拍字段）
pub(crate) const MEDIA_COLS: &str =
    "m.id, m.path, m.filename, m.kind, m.size_bytes, m.thumb, m.preview, m.width, m.height,
     m.dup_group, m.time_source, m.time_confidence,
     COALESCE(ot.eff, m.base_time) AS eff, vd.decision, vs.stars,
     m.quality, m.sharpness, m.exposure, m.burst_group, m.burst_best, m.scene_group";

// ============ 决策（可撤销事件） ============

#[tauri::command]
pub fn set_decision(
    state: State<'_, AppState>,
    ids: Vec<i64>,
    decision: Option<String>,
    stars: Option<i64>,
) -> Result<String, String> {
    if ids.is_empty() {
        return Err("没有选中任何照片".into());
    }
    if decision.is_none() && stars.is_none() {
        return Err("没有任何操作".into());
    }
    if let Some(d) = &decision {
        if !["keep", "reject", "pending"].contains(&d.as_str()) {
            return Err(format!("未知决定: {d}"));
        }
    }
    if let Some(s) = stars {
        if !(0..=5).contains(&s) {
            return Err("星级范围 0-5".into());
        }
    }
    let mut parts: Vec<String> = Vec::new();
    match decision.as_deref() {
        Some("keep") => parts.push("保留".into()),
        Some("reject") => parts.push("淘汰".into()),
        Some("pending") => parts.push("待定".into()),
        _ => {}
    }
    if let Some(s) = stars {
        parts.push(format!("{s} 星"));
    }
    let label = format!("{} 张：{}", ids.len(), parts.join(" + "));

    let mut conn = lock(&state.db);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO actions(kind, label, created_at) VALUES ('decide', ?1, ?2)",
        rusqlite::params![label, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    let action_id = tx.last_insert_rowid();
    {
        let mut stmt = tx
            .prepare("INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        for id in &ids {
            stmt.execute(rusqlite::params![action_id, id, decision, stars])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(label)
}

/// 「显影一页」：保留 + 其余转待定，合成一个可撤销动作。
/// 分成两次 set_decision 会在撤销时只回退一半，所以这里一次事务写完整组。
#[tauri::command]
pub fn develop_page(
    state: State<'_, AppState>,
    keep_ids: Vec<i64>,
    rest_ids: Vec<i64>,
) -> Result<String, String> {
    if keep_ids.is_empty() {
        return Err("这一页至少留一张".into());
    }
    let mut keep_seen = std::collections::HashSet::new();
    let keep: Vec<i64> = keep_ids.into_iter().filter(|id| keep_seen.insert(*id)).collect();
    let keep_set: std::collections::HashSet<i64> = keep.iter().copied().collect();
    let mut rest_seen = std::collections::HashSet::new();
    let rest: Vec<i64> = rest_ids
        .into_iter()
        .filter(|id| !keep_set.contains(id) && rest_seen.insert(*id))
        .collect();
    let label = if rest.is_empty() {
        format!("显影 {} 张", keep.len())
    } else {
        format!("显影 {} 张 · 其余 {} 张转待定", keep.len(), rest.len())
    };

    let mut conn = lock(&state.db);
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO actions(kind, label, created_at) VALUES ('decide', ?1, ?2)",
        rusqlite::params![label, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    let action_id = tx.last_insert_rowid();
    {
        let mut stmt = tx
            .prepare("INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        for id in &keep {
            stmt.execute(rusqlite::params![action_id, id, "keep", None::<i64>])
                .map_err(|e| e.to_string())?;
        }
        for id in &rest {
            stmt.execute(rusqlite::params![action_id, id, "pending", None::<i64>])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(label)
}

/// 撤销单条动作：决策 / 时间修正 / 标签都是事件式的，标记 undone 后视图自动重算。
///
/// 例外是「智能初筛」：它额外写了 `suggestions.status = 'applied'`，那一步不在事件流里。
/// 只翻转 actions.undone 的话，历史抽屉说「已撤销」，建议却再也不会出现——
/// 所以这里显式把它放回待处理；但只要这张照片身上还有别的有效决策，就不动它
/// （否则会把用户后来自己做的选择又变回一条待处理建议）。
fn mark_undone_conn(conn: &Connection, id: i64, kind: &str) -> Result<(), String> {
    conn.execute("UPDATE actions SET undone = 1 WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    if kind == "suggestion_apply" {
        conn.execute(
            "UPDATE suggestions SET status = 'pending'
             WHERE status = 'applied'
               AND media_id IN (SELECT media_id FROM verdicts WHERE action_id = ?1)
               AND media_id NOT IN (
                   SELECT v.media_id FROM verdicts v
                   JOIN actions a ON a.id = v.action_id AND a.undone = 0
               )",
            [id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn mark_redone_conn(conn: &Connection, id: i64, kind: &str) -> Result<(), String> {
    conn.execute("UPDATE actions SET undone = 0 WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    if kind == "suggestion_apply" {
        conn.execute(
            "UPDATE suggestions SET status = 'applied'
             WHERE status = 'pending'
               AND media_id IN (SELECT media_id FROM verdicts WHERE action_id = ?1)",
            [id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn undo_last_conn(conn: &Connection) -> Result<Option<String>, String> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, label, kind FROM actions WHERE undone = 0 AND kind <> 'sync' ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    match row {
        Some((id, label, kind)) => {
            mark_undone_conn(conn, id, &kind)?;
            Ok(Some(label))
        }
        None => Ok(None),
    }
}

fn redo_last_conn(conn: &Connection) -> Result<Option<String>, String> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, label, kind FROM actions
             WHERE undone = 1 AND kind <> 'sync'
               AND id > COALESCE((SELECT MAX(id) FROM actions WHERE undone = 0 AND kind <> 'sync'), 0)
             ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    match row {
        Some((id, label, kind)) => {
            mark_redone_conn(conn, id, &kind)?;
            Ok(Some(label))
        }
        None => Ok(None),
    }
}

fn undo_to_conn(conn: &Connection, action_id: i64) -> Result<Option<String>, String> {
    let target: Option<(i64, String, i64, String)> = conn
        .query_row(
            "SELECT id, label, undone, kind FROM actions WHERE id = ?1",
            [action_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok();
    let Some((_, label, undone, kind)) = target else {
        return Ok(None);
    };
    if kind == "sync" {
        return Err("同步合并的记录是只读的；如需修改请直接重新操作照片".into());
    }
    if undone == 0 {
        // 撤销到这一条之前：它自己和它之后的所有有效动作一起回退
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare("SELECT id, kind FROM actions WHERE id >= ?1 AND undone = 0 AND kind <> 'sync' ORDER BY id")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([action_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            mapped.flatten().collect()
        };
        for (id, kind) in &rows {
            mark_undone_conn(conn, *id, kind)?;
        }
        Ok(Some(format!("撤销 {} 步（回到「{}」之前）", rows.len(), label)))
    } else {
        // 点的是已撤销的一条：重做到它为止
        let rows: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare("SELECT id, kind FROM actions WHERE id <= ?1 AND undone = 1 AND kind <> 'sync' ORDER BY id")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([action_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            mapped.flatten().collect()
        };
        for (id, kind) in &rows {
            mark_redone_conn(conn, *id, kind)?;
        }
        Ok(Some(format!("重做 {} 步（回到「{}」）", rows.len(), label)))
    }
}

#[tauri::command]
pub fn undo_last(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let conn = lock(&state.db);
    undo_last_conn(&conn)
}

#[tauri::command]
pub fn redo_last(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let conn = lock(&state.db);
    redo_last_conn(&conn)
}

/// 历史抽屉里点某一条：撤销到这条之前，或重做到这一条。
#[tauri::command]
pub fn undo_to(state: State<'_, AppState>, action_id: i64) -> Result<Option<String>, String> {
    let conn = lock(&state.db);
    undo_to_conn(&conn, action_id)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: i64,
    pub label: String,
    pub kind: String,
    pub undone: bool,
    pub created_at: i64,
    pub actor: Option<String>,
}

#[tauri::command]
pub fn history(state: State<'_, AppState>, limit: Option<i64>) -> Result<Vec<HistoryEntry>, String> {
    let conn = lock(&state.db);
    let mut stmt = conn
        .prepare(
            "SELECT id, label, kind, undone, created_at, actor FROM actions
             ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([limit.unwrap_or(50)], |r| {
            Ok(HistoryEntry {
                id: r.get(0)?,
                label: r.get(1)?,
                kind: r.get(2)?,
                undone: r.get(3)?,
                created_at: r.get(4)?,
                actor: r.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    Ok(rows)
}

// ============ 批量时间修正（dry-run → 执行） ============

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchTimeSpec {
    pub ids: Vec<i64>,
    /// offset | reparse | anchor
    pub mode: String,
    pub hours: Option<i64>,
    pub minutes: Option<i64>,
    pub anchor_media: Option<i64>,
    pub anchor_new_time: Option<i64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TimeDiffRow {
    pub id: i64,
    pub filename: String,
    pub old_time: i64,
    pub old_source: String,
    pub new_time: Option<i64>,
    pub changed: bool,
    pub note: Option<String>,
}

fn compute_time_diff(conn: &Connection, spec: &BatchTimeSpec) -> Result<Vec<TimeDiffRow>, String> {
    // 当前有效时间 + 来源
    let mut rows: Vec<(i64, String, String, i64)> = Vec::new(); // id, filename, source, eff
    {
        let sql = format!(
            "SELECT m.id, m.filename, m.time_source, COALESCE(ot.eff, m.base_time) AS eff
             FROM media m {EFF_TIME} WHERE m.id IN ({}) ORDER BY eff ASC",
            spec.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let it = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| e.to_string())?;
        for r in it.flatten() {
            rows.push(r);
        }
    }

    let anchor_delta: Option<i64> = if spec.mode == "anchor" {
        let am = spec.anchor_media.ok_or("锚点照片缺失")?;
        let an = spec.anchor_new_time.ok_or("锚点目标时间缺失")?;
        let cur: i64 = {
            let sql = format!(
                "SELECT COALESCE(ot.eff, m.base_time) FROM media m {EFF_TIME} WHERE m.id = ?1"
            );
            conn.query_row(&sql, [am], |r| r.get(0))
                .map_err(|_| "找不到锚点照片".to_string())?
        };
        Some(an - cur)
    } else {
        None
    };

    let mut out = Vec::with_capacity(rows.len());
    for (id, filename, source, old) in rows {
        let (new, note): (Option<i64>, Option<String>) = match spec.mode.as_str() {
            "offset" => {
                let delta = spec.hours.unwrap_or(0) * 3600 + spec.minutes.unwrap_or(0) * 60;
                (Some(old + delta), None)
            }
            "reparse" => match timefix::filename_time(&filename) {
                Some(t) => (Some(t.secs), Some(format!("从文件名解析（{}）", t.source))),
                None => (None, Some("文件名中没有可用时间".into())),
            },
            "anchor" => {
                let d = anchor_delta.unwrap_or(0);
                (Some(old + d), None)
            }
            other => return Err(format!("未知模式: {other}")),
        };
        let changed = new.map(|n| n != old).unwrap_or(false);
        out.push(TimeDiffRow {
            id,
            filename,
            old_time: old,
            old_source: source,
            new_time: new,
            changed,
            note,
        });
    }
    Ok(out)
}

#[tauri::command]
pub fn batch_time_preview(
    state: State<'_, AppState>,
    spec: BatchTimeSpec,
) -> Result<Vec<TimeDiffRow>, String> {
    if spec.ids.is_empty() {
        return Err("没有选中任何照片".into());
    }
    let conn = lock(&state.db);
    compute_time_diff(&conn, &spec)
}

#[tauri::command]
pub fn batch_time_apply(
    state: State<'_, AppState>,
    spec: BatchTimeSpec,
) -> Result<String, String> {
    let mut conn = lock(&state.db);
    let diffs = compute_time_diff(&conn, &spec)?;
    let changed: Vec<&TimeDiffRow> = diffs.iter().filter(|d| d.changed).collect();
    if changed.is_empty() {
        return Err("没有任何时间会发生变化".into());
    }
    let label = match spec.mode.as_str() {
        "offset" => format!("批量偏移 {} 张拍摄时间", changed.len()),
        "reparse" => format!("从文件名重解析 {} 张拍摄时间", changed.len()),
        "anchor" => format!("以锚点对齐 {} 张拍摄时间", changed.len()),
        _ => unreachable!(),
    };
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO actions(kind, label, created_at) VALUES ('batch_time', ?1, ?2)",
        rusqlite::params![label, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    let action_id = tx.last_insert_rowid();
    {
        let mut stmt = tx
            .prepare("INSERT INTO time_overrides(action_id, media_id, new_time, note) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        for d in &changed {
            stmt.execute(rusqlite::params![
                action_id,
                d.id,
                d.new_time.unwrap_or(d.old_time),
                d.note
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(label)
}

// ============ 统计 ============

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub total: i64,
    pub images: i64,
    pub videos: i64,
    pub bytes: i64,
    pub keeps: i64,
    pub rejects: i64,
    pub pendings: i64,
    pub unreviewed: i64,
    pub dup_groups: i64,
    pub last_scan: i64,
}

#[tauri::command]
pub fn stats(state: State<'_, AppState>) -> Result<Stats, String> {
    let conn = lock(&state.db);
    let sql = format!(
        "SELECT COUNT(*),
            COALESCE(SUM(m.kind='image'),0), COALESCE(SUM(m.kind='video'),0),
            COALESCE(SUM(m.size_bytes),0),
            COALESCE(SUM(vd.decision='keep'),0), COALESCE(SUM(vd.decision='reject'),0),
            COALESCE(SUM(vd.decision='pending'),0), COALESCE(SUM(vd.decision IS NULL),0),
            (SELECT COUNT(DISTINCT dup_group) FROM media WHERE dup_group IS NOT NULL),
            (SELECT COALESCE(MAX(scanned_at),0) FROM media)
         FROM media m {EFF_DECISION}"
    );
    conn.query_row(&sql, [], |r| {
        Ok(Stats {
            total: r.get(0)?,
            images: r.get(1)?,
            videos: r.get(2)?,
            bytes: r.get(3)?,
            keeps: r.get(4)?,
            rejects: r.get(5)?,
            pendings: r.get(6)?,
            unreviewed: r.get(7)?,
            dup_groups: r.get(8)?,
            last_scan: r.get(9)?,
        })
    })
    .map_err(|e| e.to_string())
}

// ============ M2：质量分析 + 智能初筛建议 ============

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeSummary {
    pub scored: usize,
    pub bursts: usize,
    pub suggestions: usize,
    pub stopped: bool,
}

#[tauri::command]
pub fn analyze_all(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut a = lock(&state.analyze);
        if a.running {
            return Err("已有分析在进行中".into());
        }
        *a = ScanStatus { running: true, phase: "准备中".into(), ..Default::default() };
    }
    let cache = state.cache_dir.clone();
    let cancel = state.cancel_analyze.clone();
    cancel.store(false, Ordering::Relaxed);
    tauri::async_runtime::spawn_blocking(move || {
        let mut conn = match db::init(&cache.join("wanflow.db")) {
            Ok(c) => c,
            Err(e) => {
                finish_analyze(&app, AnalyzeSummary::default(), format!("数据库打开失败: {e}"));
                return;
            }
        };
        // 与分析同理：panic 也必须收尾，否则 analyze.running 永远为真，
        // 前端会一直显示「分析中」且再也点不动分析按钮。
        let analyzed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::analyze::run(&mut conn, &|done, total, current| {
                let _ = app.emit(
                    "analyze://progress",
                    ScanStatus {
                        running: true,
                        phase: "分析中".into(),
                        done,
                        total,
                        current: current.into(),
                    },
                );
            }, &|| cancel.load(Ordering::Relaxed))
        }));
        match analyzed {
            Ok(s) => match s {
                Ok(s) => finish_analyze(
                    &app,
                    AnalyzeSummary { scored: s.scored, bursts: s.bursts, suggestions: s.suggestions, stopped: s.stopped },
                    String::new(),
                ),
                Err(e) => finish_analyze(&app, AnalyzeSummary::default(), e),
            },
            Err(p) => finish_analyze(&app, AnalyzeSummary::default(), panic_text(p)),
        }
    });
    Ok(())
}

fn finish_analyze(app: &AppHandle, summary: AnalyzeSummary, error: String) {
    let state = app.state::<AppState>();
    {
        let mut a = lock(&state.analyze);
        *a = ScanStatus {
            running: false,
            phase: if error.is_empty() { "完成".into() } else { error.clone() },
            ..Default::default()
        };
    }
    state.cancel_analyze.store(false, Ordering::Relaxed);
    if !error.is_empty() {
        let _ = app.emit("analyze://error", error);
    }
    let _ = app.emit("analyze://done", &summary);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionItem {
    pub id: i64,
    pub media_id: i64,
    pub rule: String,
    pub reason: String,
    pub proposed: String,
    pub filename: String,
    pub thumb: Option<String>,
    pub quality: Option<f64>,
}

#[tauri::command]
pub fn get_suggestions(state: State<'_, AppState>) -> Result<Vec<SuggestionItem>, String> {
    let conn = lock(&state.db);
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.media_id, s.rule, s.reason, s.proposed, m.filename, m.thumb, m.quality
             FROM suggestions s JOIN media m ON m.id = s.media_id
             WHERE s.status = 'pending'
             ORDER BY s.rule, COALESCE(m.quality, -1) ASC",
        )
        .map_err(|e| e.to_string())?;
    let items = stmt
        .query_map([], |r| {
            Ok(SuggestionItem {
                id: r.get(0)?,
                media_id: r.get(1)?,
                rule: r.get(2)?,
                reason: r.get(3)?,
                proposed: r.get(4)?,
                filename: r.get(5)?,
                thumb: r.get(6)?,
                quality: r.get(7)?,
            })
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    Ok(items)
}

/// 应用 = 写入 reject 决策（一个 action，可整体撤销）；忽略 = 永久静默该 media×rule
#[tauri::command]
pub fn resolve_suggestions(state: State<'_, AppState>, ids: Vec<i64>, apply: bool) -> Result<String, String> {
    if ids.is_empty() {
        return Err("没有选中任何建议".into());
    }
    let mut conn = lock(&state.db);
    let ids_json = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
    let rows: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, media_id FROM suggestions
                 WHERE status = 'pending' AND id IN (SELECT value FROM json_each(?1))",
            )
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([&ids_json], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        mapped.flatten().collect()
    };
    if rows.is_empty() {
        return Err("建议已失效".into());
    }

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    if apply {
        let label = format!("智能初筛：淘汰 {} 张", rows.len());
        tx.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('suggestion_apply', ?1, ?2)",
            rusqlite::params![label, db::now_secs()],
        )
        .map_err(|e| e.to_string())?;
        let action_id = tx.last_insert_rowid();
        {
            let mut vstmt = tx
                .prepare("INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, 'reject', NULL)")
                .map_err(|e| e.to_string())?;
            for (_, media_id) in &rows {
                vstmt.execute(rusqlite::params![action_id, media_id]).map_err(|e| e.to_string())?;
            }
            let mut ustmt = tx
                .prepare("UPDATE suggestions SET status = 'applied' WHERE id = ?1")
                .map_err(|e| e.to_string())?;
            for (id, _) in &rows {
                ustmt.execute([id]).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(label)
    } else {
        tx.execute(
            "UPDATE suggestions SET status = 'dismissed' WHERE id IN (SELECT value FROM json_each(?1))",
            rusqlite::params![serde_json::to_string(&ids).unwrap_or_default()],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(format!("已忽略 {} 条建议", rows.len()))
    }
}


// ============ 整库打包（.wanpack） ============
// 引擎在 wanpack.rs，这里只做薄封装：库路径取 cache_dir，版本号取 bundle。

#[tauri::command]
pub fn wanpack_plan(
    state: State<'_, AppState>,
    dest: String,
    with_media: Option<bool>,
) -> Result<crate::wanpack::PackPlan, String> {
    let db = state.cache_dir.join("wanflow.db");
    crate::wanpack::plan_with_options(&db, Path::new(&dest), with_media.unwrap_or(false))
        .map_err(|e| e.to_string())
}

/// 打包可能几百 MB：必须在阻塞线程池里跑，并且报阶段进度。
/// 以前是同步命令，直接压在主线程上——窗口整段假死、看起来像崩了。
#[tauri::command]
pub async fn wanpack_pack(
    app: AppHandle,
    state: State<'_, AppState>,
    dest: String,
    dry_run: bool,
    overwrite: bool,
    with_media: Option<bool>,
) -> Result<crate::wanpack::PackOutcome, String> {
    let db = state.cache_dir.join("wanflow.db");
    drop(state);
    let version = app.package_info().version.to_string();
    let opts = crate::wanpack::PackOptions {
        overwrite,
        with_media: with_media.unwrap_or(false),
    };
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &str| {
            let _ = app2.emit("wanpack://progress", stage.to_string());
        };
        crate::wanpack::pack_with_progress(&db, Path::new(&dest), &version, dry_run, &opts, &progress)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("打包任务异常：{e}"))?
}

#[tauri::command]
pub fn wanpack_inspect(pack: String) -> Result<crate::wanpack::Manifest, String> {
    crate::wanpack::inspect(Path::new(&pack)).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn wanpack_restore(
    app: AppHandle,
    state: State<'_, AppState>,
    pack: String,
    dest: String,
    remap: Vec<crate::wanpack::Remap>,
    dry_run: bool,
    overwrite: bool,
    media_dest: Option<String>,
) -> Result<crate::wanpack::RestoreOutcome, String> {
    let live = state.cache_dir.join("wanflow.db");
    if Path::new(&dest) == live {
        return Err("不能直接覆盖正在使用的库：请先恢复成本副本，确认无误后再替换".into());
    }
    drop(state);
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &str| {
            let _ = app2.emit("wanpack://progress", stage.to_string());
        };
        let media_path = media_dest.as_deref().filter(|s| !s.trim().is_empty()).map(Path::new);
        crate::wanpack::restore_with_media_progress(
            Path::new(&pack),
            Path::new(&dest),
            &remap,
            media_path,
            dry_run,
            overwrite,
            &progress,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("恢复任务异常：{e}"))?
}


// —— 整库替换：写 pending，下次启动交换 ——

#[tauri::command]
pub async fn wanpack_restore_live(
    app: AppHandle,
    state: State<'_, AppState>,
    pack: String,
    remap: Vec<crate::wanpack::Remap>,
    dry_run: bool,
    media_dest: Option<String>,
) -> Result<crate::wanpack::RestoreOutcome, String> {
    let cache = state.cache_dir.clone();
    drop(state);
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |stage: &str| {
            let _ = app2.emit("wanpack://progress", stage.to_string());
        };
        let media_path = media_dest.as_deref().filter(|s| !s.trim().is_empty()).map(Path::new);
        crate::wanpack::restore_to_pending_with_media_progress(
            Path::new(&pack),
            &cache,
            &remap,
            media_path,
            dry_run,
            &progress,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("恢复任务异常：{e}"))?
}

#[tauri::command]
pub fn wanpack_last_swap(state: State<'_, AppState>) -> Option<crate::wanpack::SwapReport> {
    crate::wanpack::take_swap_report(&state.cache_dir)
}

#[tauri::command]
pub fn quality_model_status() -> crate::quality_onnx::QualityModelStatus {
    crate::quality_onnx::status()
}

#[tauri::command]
pub async fn quality_model_download(
    app: AppHandle,
) -> Result<crate::quality_onnx::QualityModelStatus, String> {
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |msg: &str| {
            let _ = app2.emit("quality://progress", msg.to_string());
        };
        crate::quality_onnx::ensure_model(&progress)
    })
    .await
    .map_err(|e| format!("模型下载任务异常：{e}"))?
}

#[tauri::command]
pub async fn quality_model_import(
    path: String,
) -> Result<crate::quality_onnx::QualityModelStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::quality_onnx::import_local_model(Path::new(&path))
    })
    .await
    .map_err(|e| format!("模型导入任务异常：{e}"))?
}

#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn guarded_returns_value() {
        assert_eq!(run_guarded(|| Ok::<i32, String>(7)), Ok(7));
    }

    #[test]
    fn guarded_passes_error_through() {
        assert_eq!(
            run_guarded(|| Err::<i32, String>("原始错误".into())),
            Err("原始错误".into())
        );
    }

    /// 这是「扫描卡在 running=true」那个 bug 的回归测试：
    /// 任务 panic 时必须变成 Err，调用方才会走到 finish_scan / finish_analyze 收尾。
    #[test]
    fn guarded_turns_panic_into_error() {
        let r = run_guarded::<i32>(|| panic!("模拟磁盘满"));
        let e = r.expect_err("panic 必须变成 Err，否则 running 永远不复位");
        assert!(e.contains("扫描中断"), "缺少可读前缀：{e}");
        assert!(e.contains("模拟磁盘满"), "缺少原因：{e}");
    }

    // —— 撤销模型：单步 / 回退到某一步 / 智能初筛的建议要跟着回来 ——

    fn seed_conn(dir: &tempfile::TempDir) -> Connection {
        let conn = db::init(&dir.path().join("undo.db")).unwrap();
        for i in 1..=3 {
            conn.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES (?1, ?2, 'jpg', 'image', 0, 0, ?3, 0, 'exif', 0)",
                rusqlite::params![format!("/tmp/u{i}.jpg"), format!("u{i}.jpg"), format!("uh{i}")],
            )
            .unwrap();
        }
        conn
    }

    fn decide_conn(conn: &Connection, label: &str) -> i64 {
        conn.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('decide', ?1, 0)",
            [label],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn live_actions(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM actions WHERE undone = 0", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn undo_to_steps_back_through_a_range() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let first = decide_conn(&conn, "第一步");
        decide_conn(&conn, "第二步");
        decide_conn(&conn, "第三步");
        assert_eq!(live_actions(&conn), 3);
        let label = undo_to_conn(&conn, first).unwrap().expect("应当有回执");
        assert!(label.contains("3 步"), "回执没报步数：{label}");
        assert_eq!(live_actions(&conn), 0, "三条都应被标记撤销");
    }

    #[test]
    fn undo_to_on_an_undone_entry_redoes_to_there() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let first = decide_conn(&conn, "第一步");
        decide_conn(&conn, "第二步");
        undo_to_conn(&conn, first).unwrap();
        assert_eq!(live_actions(&conn), 0);
        // 点最后一条 = 重做到它
        let last: i64 = conn
            .query_row("SELECT MAX(id) FROM actions", [], |r| r.get(0))
            .unwrap();
        let label = undo_to_conn(&conn, last).unwrap().expect("应当有回执");
        assert!(label.contains("重做 2 步"), "回执不对：{label}");
        assert_eq!(live_actions(&conn), 2);
    }

    /// 这是「抽屉写全部可撤销、智能初筛却回不来」的回归测试：
    /// 建议的状态不在事件流里，撤销必须显式放回 pending。
    #[test]
    fn undoing_suggestion_apply_puts_suggestions_back() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let media: i64 = conn
            .query_row("SELECT MIN(id) FROM media", [], |r| r.get(0))
            .unwrap();
        conn.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('suggestion_apply', '智能初筛：淘汰 1 张', 0)",
            [],
        )
        .unwrap();
        let action_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, 'reject', NULL)",
            rusqlite::params![action_id, media],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO suggestions(media_id, rule, reason, proposed, status, created_at)
             VALUES (?1, 'blur', '疑似模糊', 'reject', 'applied', 0)",
            [media],
        )
        .unwrap();
        undo_last_conn(&conn).unwrap();
        let status: String = conn
            .query_row("SELECT status FROM suggestions WHERE media_id = ?1", [media], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "pending", "撤销智能初筛后，建议必须回到待处理");
        // 再重做一次，要回到 applied
        redo_last_conn(&conn).unwrap();
        let again: String = conn
            .query_row("SELECT status FROM suggestions WHERE media_id = ?1", [media], |r| r.get(0))
            .unwrap();
        assert_eq!(again, "applied", "重做后建议应重新标记为已应用");
    }

    #[test]
    fn panic_text_reads_formatted_payload() {
        let p = std::panic::catch_unwind(|| panic!("字符串载荷 {}", 42)).unwrap_err();
        let t = panic_text(p);
        assert!(t.contains("字符串载荷 42"), "实际：{t}");
    }

    #[test]
    fn unlink_source_clears_links_and_removes_batches_under_fk() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = db::init(&dir.path().join("unlink.db")).unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (1, 'folder', '照片', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO import_batches(id, source_id, kind, started_at) VALUES (1, 1, 'folder', 0)",
            [],
        )
        .unwrap();
        let asset = crate::asset::upsert_asset(&conn, "h1", "image", "").unwrap();
        conn.execute(
            "INSERT INTO media(id, path, filename, ext, kind, size_bytes, mtime, content_hash,
                               base_time, time_source, scanned_at, source_id, batch_id, asset_id)
             VALUES (1, '/tmp/a.jpg', 'a.jpg', 'jpg', 'image', 10, 1, 'h1', 1, 'exif', 0, 1, 1, ?1)",
            [asset],
        )
        .unwrap();
        crate::asset::upsert_carrier(
            &conn,
            &crate::asset::CarrierInput {
                asset_id: asset,
                source_id: Some(1),
                media_id: 1,
                locator: "/tmp/a.jpg",
                locator_kind: "path",
                cached_path: "/tmp/a.jpg",
                size_bytes: 10,
                mtime: Some(1),
                etag: None,
                availability: "local",
                device_id: Some(1),
                batch_id: Some(1),
                meta_json: "{}",
            },
        )
        .unwrap();

        unlink_source_conn(&mut conn, 1).unwrap();
        let sources: i64 = conn.query_row("SELECT COUNT(*) FROM sources", [], |r| r.get(0)).unwrap();
        let batches: i64 = conn
            .query_row("SELECT COUNT(*) FROM import_batches", [], |r| r.get(0))
            .unwrap();
        let media: i64 = conn
            .query_row("SELECT COUNT(*) FROM media WHERE source_id IS NULL", [], |r| r.get(0))
            .unwrap();
        let carriers: i64 = conn
            .query_row("SELECT COUNT(*) FROM carriers WHERE source_id IS NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!((sources, batches, media, carriers), (0, 0, 1, 1));
    }

    #[test]
    fn list_media_attaches_tags_and_respects_undo() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed_conn(&dir);
        let id: i64 = conn
            .query_row("SELECT MIN(id) FROM media", [], |r| r.get(0))
            .unwrap();
        crate::tags::assign_tags_conn(&mut conn, &[id], "春天", false).unwrap();
        crate::tags::assign_tags_conn(&mut conn, &[id], "公园", false).unwrap();

        let res = list_media_conn(
            &conn,
            &ListQuery {
                decision: None,
                sort: None,
                dir: None,
                dup_only: None,
                tag_id: None,
                album_id: None,
                person_id: None,
                source_id: None,
                device_id: None,
                project_id: None,
                favorite_only: None,
                photos_album: None,
                photos_keyword: None,
                photos_person: None,
                collapse_duplicates: None,
                offset: None,
                limit: Some(50),
            },
        )
        .unwrap();
        let target = res.items.iter().find(|it| it.id == id).expect("应能查到目标照片");
        assert_eq!(target.tags.len(), 2);
        assert!(target.tags.contains(&"春天".to_string()));
        assert!(target.tags.contains(&"公园".to_string()));

        // 撤销最后一次打标签后，列表里的 tags 同步少一个
        undo_last_conn(&conn).unwrap();
        let res2 = list_media_conn(
            &conn,
            &ListQuery {
                decision: None,
                sort: None,
                dir: None,
                dup_only: None,
                tag_id: None,
                album_id: None,
                person_id: None,
                source_id: None,
                device_id: None,
                project_id: None,
                favorite_only: None,
                photos_album: None,
                photos_keyword: None,
                photos_person: None,
                collapse_duplicates: None,
                offset: None,
                limit: Some(50),
            },
        )
        .unwrap();
        let target2 = res2.items.iter().find(|it| it.id == id).unwrap();
        assert_eq!(target2.tags, vec!["春天".to_string()]);
    }

    #[test]
    fn list_media_filters_by_album_and_reflects_remove() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        assert!(ids.len() >= 2);
        let pick = vec![ids[0], ids[1]];

        conn.execute("INSERT INTO albums(name, created_at) VALUES ('周岁', 0)", [])
            .unwrap();
        let album_id = conn.last_insert_rowid();
        crate::smart::add_to_album_conn(&mut conn, album_id, &pick).unwrap();

        let in_album = list_media_conn(
            &conn,
            &ListQuery {
                decision: None,
                sort: None,
                dir: None,
                dup_only: None,
                tag_id: None,
                album_id: Some(album_id),
                person_id: None,
                source_id: None,
                device_id: None,
                project_id: None,
                favorite_only: None,
                photos_album: None,
                photos_keyword: None,
                photos_person: None,
                collapse_duplicates: None,
                offset: None,
                limit: Some(50),
            },
        )
        .unwrap();
        assert_eq!(in_album.total, 2);
        assert_eq!(in_album.items.len(), 2);

        let removed = crate::smart::remove_from_album_conn(&mut conn, album_id, &[pick[0]]).unwrap();
        assert_eq!(removed, 1);

        let after = list_media_conn(
            &conn,
            &ListQuery {
                decision: None,
                sort: None,
                dir: None,
                dup_only: None,
                tag_id: None,
                album_id: Some(album_id),
                person_id: None,
                source_id: None,
                device_id: None,
                project_id: None,
                favorite_only: None,
                photos_album: None,
                photos_keyword: None,
                photos_person: None,
                collapse_duplicates: None,
                offset: None,
                limit: Some(50),
            },
        )
        .unwrap();
        assert_eq!(after.total, 1);
        assert_eq!(after.items[0].id, pick[1]);
    }

    #[test]
    fn collapse_duplicates_groups_by_asset_and_asset_carriers_lists_sources() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (1, 'folder', '本机照片', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (2, 'webdav', '网盘', 0)",
            [],
        )
        .unwrap();
        let asset = crate::asset::upsert_asset(&conn, "same-hash", "image", "").unwrap();
        conn.execute("UPDATE media SET asset_id = ?1 WHERE id IN (?2, ?3)", rusqlite::params![asset, ids[0], ids[1]])
            .unwrap();
        for (source, media, locator) in [(1, ids[0], "/tmp/a.jpg"), (2, ids[1], "dav/a.jpg")] {
            crate::asset::upsert_carrier(
                &conn,
                &crate::asset::CarrierInput {
                    asset_id: asset,
                    source_id: Some(source),
                    media_id: media,
                    locator,
                    locator_kind: if source == 1 { "path" } else { "dav_path" },
                    cached_path: if source == 1 { "/tmp/a.jpg" } else { "" },
                    size_bytes: 10,
                    mtime: Some(1),
                    etag: None,
                    availability: "local",
                    device_id: Some(1),
                    batch_id: None,
                    meta_json: "{}",
                },
            )
            .unwrap();
        }

        let collapsed = list_media_conn(
            &conn,
            &ListQuery {
                decision: None,
                sort: Some("added".into()),
                dir: Some("asc".into()),
                dup_only: None,
                tag_id: None,
                album_id: None,
                person_id: None,
                source_id: None,
                device_id: None,
                project_id: None,
                favorite_only: None,
                photos_album: None,
                photos_keyword: None,
                photos_person: None,
                collapse_duplicates: Some(true),
                offset: None,
                limit: Some(50),
            },
        )
        .unwrap();
        assert_eq!(collapsed.total, 2, "两条同素材 + 一条独立，折叠后应剩 2 条");
        assert_eq!(collapsed.items.len(), 2);
        assert_eq!(collapsed.items.iter().filter(|m| m.id == ids[0]).count(), 1);
        assert_eq!(collapsed.items.iter().filter(|m| m.id == ids[1]).count(), 0);
        let first = collapsed.items.iter().find(|m| m.id == ids[0]).unwrap();
        assert_eq!(first.carrier_count, 2);

        let carriers = asset_carriers_conn(&conn, asset).unwrap();
        assert_eq!(carriers.len(), 2);
        assert!(carriers[0].is_primary, "主副本应排在最前");
        assert_eq!(carriers[0].source_label.as_deref(), Some("本机照片"));
        assert_eq!(carriers[1].source_label.as_deref(), Some("网盘"));
        assert_eq!(carriers[1].locator, "dav/a.jpg");
    }

    #[test]
    fn list_media_filters_by_person_and_source() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (1, 'folder', '本机', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (2, 'webdav', '网盘', 0)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE media SET source_id = 1 WHERE id IN (?1, ?2)", rusqlite::params![ids[0], ids[1]])
            .unwrap();
        conn.execute("UPDATE media SET source_id = 2 WHERE id = ?1", [ids[2]])
            .unwrap();
        conn.execute(
            "INSERT INTO persons(id, name, is_family, created_at) VALUES (1, '糖糖', 1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO faces(media_id, person_id, x, y, w, h, score, emb, emb_model)
             VALUES (?1, 1, 0, 0, 1, 1, 0.9, X'00', 'test')",
            [ids[1]],
        )
        .unwrap();

        let query = |person: Option<i64>, source: Option<i64>| ListQuery {
            decision: None,
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: None,
            tag_id: None,
            album_id: None,
            person_id: person,
            source_id: source,
            device_id: None,
            project_id: None,
            favorite_only: None,
            photos_album: None,
            photos_keyword: None,
            photos_person: None,
            collapse_duplicates: None,
            offset: None,
            limit: Some(50),
        };

        let by_person = list_media_conn(&conn, &query(Some(1), None)).unwrap();
        assert_eq!(by_person.total, 1);
        assert_eq!(by_person.items[0].id, ids[1]);

        let by_source = list_media_conn(&conn, &query(None, Some(1))).unwrap();
        assert_eq!(by_source.total, 2);
        assert!(by_source.items.iter().all(|m| m.id != ids[2]));

        let combined = list_media_conn(&conn, &query(Some(1), Some(2))).unwrap();
        assert_eq!(combined.total, 0);

        conn.execute(
            "INSERT INTO devices(id, name, created_at) VALUES (2, '爸爸的手机', 0)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE media SET device_id = 2 WHERE id = ?1", [ids[2]]).unwrap();
        let mut q = query(None, None);
        q.device_id = Some(2);
        let by_device = list_media_conn(&conn, &q).unwrap();
        assert_eq!(by_device.total, 1);
        assert_eq!(by_device.items[0].id, ids[2]);
    }

    #[test]
    fn device_management_links_source_and_media() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (1, 'folder', '照片', 0)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE media SET source_id = 1", []).unwrap();
        conn.execute(
            "INSERT INTO persons(id, name, is_family, created_at) VALUES (1, '爸爸', 1, 0)",
            [],
        )
        .unwrap();

        let device = create_device_conn(&conn, " 爸爸的 iPhone ", Some(1)).unwrap();
        assert!(create_device_conn(&conn, "   ", None).is_err());
        assert!(create_device_conn(&conn, "坏归属", Some(999)).is_err());
        set_device_owner_conn(&conn, device, None).unwrap();
        let owner_after: Option<i64> = conn
            .query_row("SELECT owner_person_id FROM devices WHERE id = ?1", [device], |r| r.get(0))
            .unwrap();
        assert_eq!(owner_after, None);
        set_device_owner_conn(&conn, device, Some(1)).unwrap();

        set_source_device_conn(&mut conn, 1, device).unwrap();
        let src_dev: Option<i64> = conn
            .query_row("SELECT device_id FROM sources WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(src_dev, Some(device));
        let media_devs: i64 = conn
            .query_row("SELECT COUNT(*) FROM media WHERE device_id = ?1", [device], |r| r.get(0))
            .unwrap();
        assert_eq!(media_devs, ids.len() as i64);
        assert!(set_source_device_conn(&mut conn, 999, device).is_err());
    }
    #[test]
    fn list_media_attaches_metadata_and_filters_photos_favorites() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        assert!(ids.len() >= 2);
        conn.execute(
            "UPDATE media SET camera_make = 'Apple', camera_model = 'iPhone 15', software = '17.1',
                    exif_offset_min = 480, gps_lat = 31.2, gps_lon = 121.5
             WHERE id = ?1",
            [ids[0]],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (10, 'photos', '照片图库', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (11, 'folder', '本地', 0)",
            [],
        )
        .unwrap();
        let asset = crate::asset::upsert_asset(&conn, "photo-meta", "image", "").unwrap();
        for (media, source, locator, meta) in [
            (
                ids[0],
                10,
                "uuid-1",
                r#"{"favorite":true,"albums":["家庭"],"keywords":["宝宝"],"title":"周岁"}"#,
            ),
            (ids[1], 11, "/tmp/b.jpg", "{}"),
        ] {
            crate::asset::upsert_carrier(
                &conn,
                &crate::asset::CarrierInput {
                    asset_id: asset,
                    source_id: Some(source),
                    media_id: media,
                    locator,
                    locator_kind: if source == 10 { "photos_uuid" } else { "path" },
                    cached_path: "/tmp/a.jpg",
                    size_bytes: 10,
                    mtime: Some(1),
                    etag: None,
                    availability: "local",
                    device_id: Some(1),
                    batch_id: None,
                    meta_json: meta,
                },
            )
            .unwrap();
        }

        let base = |favorite_only: Option<bool>| ListQuery {
            decision: None,
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: None,
            tag_id: None,
            album_id: None,
            person_id: None,
            source_id: None,
            device_id: None,
            project_id: None,
            favorite_only,
            photos_album: None,
            photos_keyword: None,
            photos_person: None,
            collapse_duplicates: None,
            offset: None,
            limit: Some(50),
        };
        let all = list_media_conn(&conn, &base(None)).unwrap();
        let first = all.items.iter().find(|m| m.id == ids[0]).unwrap();
        let meta = first.metadata.as_ref().expect("应回填元数据");
        assert_eq!(meta.camera_make.as_deref(), Some("Apple"));
        assert_eq!(meta.camera_model.as_deref(), Some("iPhone 15"));
        assert_eq!(meta.software.as_deref(), Some("17.1"));
        assert_eq!(meta.exif_offset_min, Some(480));
        assert_eq!(meta.gps_lat, Some(31.2));
        assert_eq!(meta.gps_lon, Some(121.5));
        let src = meta.source_meta.as_ref().unwrap();
        assert_eq!(src["favorite"], true);
        assert_eq!(src["title"], "周岁");
        let second = all.items.iter().find(|m| m.id == ids[1]).unwrap();
        assert!(second.metadata.is_none(), "空 meta 与无 EXIF 不应生成空元数据");

        let fav = list_media_conn(&conn, &base(Some(true))).unwrap();
        assert_eq!(fav.total, 1);
        assert_eq!(fav.items[0].id, ids[0]);
    }

    #[test]
    fn photos_meta_facets_and_array_filters() {
        let dir = tempfile::tempdir().unwrap();
        let conn = seed_conn(&dir);
        let ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT id FROM media ORDER BY id").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().flatten().collect()
        };
        assert!(ids.len() >= 2);
        conn.execute(
            "INSERT INTO sources(id, kind, label, created_at) VALUES (20, 'photos', '照片图库', 0)",
            [],
        )
        .unwrap();
        let asset = crate::asset::upsert_asset(&conn, "photos-facets", "image", "").unwrap();
        crate::asset::upsert_carrier(
            &conn,
            &crate::asset::CarrierInput {
                asset_id: asset,
                source_id: Some(20),
                media_id: ids[0],
                locator: "uuid-facet",
                locator_kind: "photos_uuid",
                cached_path: "/tmp/a.jpg",
                size_bytes: 10,
                mtime: Some(1),
                etag: None,
                availability: "local",
                device_id: Some(1),
                batch_id: None,
                meta_json: r#"{"favorite":true,"albums":["家庭","O'Brien"],"keywords":["宝宝","旅行"],"persons":["糖糖"]}"#,
            },
        )
        .unwrap();

        let facets = photos_meta_facets_conn(&conn).unwrap();
        assert_eq!(facets.albums.len(), 2);
        assert!(facets.albums.iter().any(|f| f.name == "O'Brien" && f.count == 1));
        assert!(facets.keywords.iter().any(|f| f.name == "宝宝" && f.count == 1));
        assert!(facets.persons.iter().any(|f| f.name == "糖糖" && f.count == 1));

        let base = || ListQuery {
            decision: None,
            sort: Some("added".into()),
            dir: Some("asc".into()),
            dup_only: None,
            tag_id: None,
            album_id: None,
            person_id: None,
            source_id: None,
            device_id: None,
            project_id: None,
            favorite_only: None,
            photos_album: None,
            photos_keyword: None,
            photos_person: None,
            collapse_duplicates: None,
            offset: None,
            limit: Some(50),
        };
        let mut q = base();
        q.photos_album = Some("O'Brien".into());
        let by_album = list_media_conn(&conn, &q).unwrap();
        assert_eq!(by_album.total, 1);
        assert_eq!(by_album.items[0].id, ids[0]);

        // 引号不会变成 SQL 注入
        let mut q = base();
        q.photos_album = Some("x' OR 1=1 --".into());
        assert_eq!(list_media_conn(&conn, &q).unwrap().total, 0);

        let mut q = base();
        q.photos_keyword = Some("旅行".into());
        assert_eq!(list_media_conn(&conn, &q).unwrap().total, 1);

        let mut q = base();
        q.photos_person = Some("糖糖".into());
        assert_eq!(list_media_conn(&conn, &q).unwrap().total, 1);

        let mut q = base();
        q.photos_album = Some("家庭".into());
        q.photos_keyword = Some("不存在".into());
        assert_eq!(list_media_conn(&conn, &q).unwrap().total, 0);
    }

}
