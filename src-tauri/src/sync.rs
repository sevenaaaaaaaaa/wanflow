//! 跨设备同步与协作：把「工程文件」里的取舍/星级/时间修正/标签/精选集/项目
//! 记录成可合并的操作日志，经网盘同步目录、WebDAV(NAS/Alist) 或云服务中转。
//!
//! 设计要点：
//! - 原图永不传输、不改写；只同步旁车元数据，且媒体身份用 content_hash 对齐。
//! - 每个设备只写自己的日志文件；合并是确定性的 LWW（HLC 时间 → Lamport → 设备 → op id）。
//! - 本地既有表仍是界面/导出读取的唯一真相；拉取后由 materialize 把合并结果写回本地事件表。
//! - 本地未同步的修改通过「上次快照 vs 当前本地状态」的 diff 自动生成操作，不侵入每个业务命令。
//! - 同步合并写入的 action 标记 kind='sync'，不进入本地撤销栈，避免误撤别人的决定。

use crate::db;
use crate::projects::ProjectQuery;
use crate::state::AppState;
use crate::webdav::DavClient;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

pub const SYNC_FORMAT: &str = "wanflow-sync";
pub const SYNC_VERSION: u32 = 1;
const MANIFEST_FILE: &str = "wanflow-sync.json";
const DEVICES_DIR: &str = "devices";
const META_CONFIG: &str = "config";
const META_DEVICE_UID: &str = "device_uid";
const META_OP_SEQ: &str = "op_seq";
const META_LAST_TS: &str = "last_ts";
const META_WORKSPACE: &str = "workspace_id";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn random_hex(bytes: usize) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h = Sha256::new();
    h.update(nanos.to_le_bytes());
    h.update(n.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update((&n as *const u64 as usize).to_le_bytes());
    let digest = h.finalize();
    let mut out = String::with_capacity(bytes * 2);
    for b in digest.iter().take(bytes) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn default_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else {
        "linux"
    }
}

fn default_device_name() -> String {
    match default_platform() {
        "macos" => "Mac".into(),
        "windows" => "Windows 电脑".into(),
        "android" => "Android 手机".into(),
        "ios" => "iPhone".into(),
        _ => "Linux 电脑".into(),
    }
}

fn default_actor() -> String {
    "我的设备".into()
}

fn validate_id(raw: &str, label: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(format!("{label}不能为空"));
    }
    if s.len() > 128 {
        return Err(format!("{label}太长了"));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("{label}只能包含字母、数字、短横线、下划线和点"));
    }
    Ok(s.to_string())
}

fn clean_actor(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("").trim();
    let out: String = s.chars().take(40).collect();
    if out.is_empty() {
        default_actor()
    } else {
        out
    }
}

// ============ 文件格式与传输 ============

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    pub workspace_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub created_by: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SyncOp {
    pub id: String,
    pub device: String,
    #[serde(default)]
    pub actor: String,
    pub ts: i64,
    #[serde(default)]
    pub lamport: u64,
    pub kind: String,
    pub subject: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDoc {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub workspace_id: String,
    pub device: String,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub ops: Vec<SyncOp>,
}

trait SyncStore: Send + Sync {
    fn load_manifest(&self) -> Result<Option<Manifest>, String>;
    fn save_manifest(&self, manifest: &Manifest) -> Result<(), String>;
    fn list_devices(&self) -> Result<Vec<String>, String>;
    fn load_device(&self, uid: &str) -> Result<Option<DeviceDoc>, String>;
    fn save_device(&self, uid: &str, doc: &DeviceDoc) -> Result<(), String>;
}

fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let m: Manifest =
        serde_json::from_slice(bytes).map_err(|e| format!("同步清单格式损坏: {e}"))?;
    if m.format != SYNC_FORMAT {
        return Err("不是 WanFlow 同步空间（格式不匹配）".into());
    }
    if m.version > SYNC_VERSION {
        return Err(format!(
            "同步空间由更新版本的 WanFlow 创建（v{}），当前只支持 v{SYNC_VERSION}",
            m.version
        ));
    }
    validate_id(&m.workspace_id, "同步空间 ID")?;
    Ok(m)
}

fn parse_device_doc(bytes: &[u8]) -> Result<DeviceDoc, String> {
    let doc: DeviceDoc =
        serde_json::from_slice(bytes).map_err(|e| format!("设备日志格式损坏: {e}"))?;
    if doc.format != SYNC_FORMAT {
        return Err("设备日志格式不匹配".into());
    }
    if doc.version > SYNC_VERSION {
        return Err("设备日志来自更新版本，请先升级 WanFlow".into());
    }
    validate_id(&doc.device, "设备 ID")?;
    Ok(doc)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("wanflow-sync");
    let tmp = path.with_file_name(format!("{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("写文件失败: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("替换文件失败: {e}"))?;
    Ok(())
}

struct FolderStore {
    root: PathBuf,
}

impl FolderStore {
    fn new(root: PathBuf) -> Result<Self, String> {
        if root.as_os_str().is_empty() {
            return Err("请选择同步目录".into());
        }
        std::fs::create_dir_all(&root).map_err(|e| format!("打不开同步目录: {e}"))?;
        Ok(Self { root })
    }
}

impl SyncStore for FolderStore {
    fn load_manifest(&self) -> Result<Option<Manifest>, String> {
        let path = self.root.join(MANIFEST_FILE);
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读取同步清单失败: {e}"))?;
        parse_manifest(&bytes).map(Some)
    }

    fn save_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?;
        write_atomic(&self.root.join(MANIFEST_FILE), &bytes)
    }

    fn list_devices(&self) -> Result<Vec<String>, String> {
        let dir = self.root.join(DEVICES_DIR);
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let rd = std::fs::read_dir(&dir).map_err(|e| format!("读取设备目录失败: {e}"))?;
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if validate_id(stem, "设备 ID").is_ok() {
                out.push(stem.to_string());
            }
        }
        out.sort();
        Ok(out)
    }

    fn load_device(&self, uid: &str) -> Result<Option<DeviceDoc>, String> {
        let uid = validate_id(uid, "设备 ID")?;
        let path = self.root.join(DEVICES_DIR).join(format!("{uid}.json"));
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读取设备日志失败: {e}"))?;
        parse_device_doc(&bytes).map(Some)
    }

    fn save_device(&self, uid: &str, doc: &DeviceDoc) -> Result<(), String> {
        let uid = validate_id(uid, "设备 ID")?;
        let bytes = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
        write_atomic(
            &self.root.join(DEVICES_DIR).join(format!("{uid}.json")),
            &bytes,
        )
    }
}

struct WebdavStore {
    client: DavClient,
    root: String,
}

impl WebdavStore {
    fn new(client: DavClient, remote_path: &str) -> Self {
        Self {
            client,
            root: remote_path.trim().trim_matches('/').to_string(),
        }
    }

    fn key(&self, rel: &str) -> String {
        let rel = rel.trim_start_matches('/');
        if self.root.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.root)
        }
    }
}

impl SyncStore for WebdavStore {
    fn load_manifest(&self) -> Result<Option<Manifest>, String> {
        let path = self.key(MANIFEST_FILE);
        match self.client.get_bytes(&path)? {
            Some(bytes) => parse_manifest(&bytes).map(Some),
            None => Ok(None),
        }
    }

    fn save_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?;
        self.client.put_bytes(&self.key(MANIFEST_FILE), &bytes)
    }

    fn list_devices(&self) -> Result<Vec<String>, String> {
        let dir = self.key(&format!("{DEVICES_DIR}/"));
        let entries = self.client.list_or_empty(&dir)?;
        let mut out = Vec::new();
        for e in entries {
            if e.is_dir {
                continue;
            }
            let Some(name) = e.rel.rsplit('/').next() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            if validate_id(stem, "设备 ID").is_ok() {
                out.push(stem.to_string());
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    fn load_device(&self, uid: &str) -> Result<Option<DeviceDoc>, String> {
        let uid = validate_id(uid, "设备 ID")?;
        let path = self.key(&format!("{DEVICES_DIR}/{uid}.json"));
        match self.client.get_bytes(&path)? {
            Some(bytes) => parse_device_doc(&bytes).map(Some),
            None => Ok(None),
        }
    }

    fn save_device(&self, uid: &str, doc: &DeviceDoc) -> Result<(), String> {
        let uid = validate_id(uid, "设备 ID")?;
        let bytes = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
        self.client
            .put_bytes(&self.key(&format!("{DEVICES_DIR}/{uid}.json")), &bytes)
    }
}

struct CloudStore {
    base: String,
    token: String,
    workspace_id: String,
    client: reqwest::blocking::Client,
}

#[derive(Deserialize)]
struct DeviceListResponse {
    #[serde(default)]
    devices: Vec<String>,
}

impl CloudStore {
    fn new(base: &str, token: &str, workspace_id: &str) -> Result<Self, String> {
        let base = base.trim().trim_end_matches('/').to_string();
        if !base.starts_with("http://") && !base.starts_with("https://") {
            return Err("云服务地址必须以 http:// 或 https:// 开头".into());
        }
        let workspace_id = validate_id(workspace_id, "同步空间 ID")?;
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            base,
            token: token.trim().to_string(),
            workspace_id,
            client,
        })
    }

    fn url(&self, suffix: &str) -> String {
        format!(
            "{}/v1/workspaces/{}/{}",
            self.base, self.workspace_id, suffix
        )
    }

    fn req(&self, method: reqwest::Method, url: &str) -> reqwest::blocking::RequestBuilder {
        let mut r = self.client.request(method, url);
        if !self.token.is_empty() {
            r = r.bearer_auth(&self.token);
        }
        r
    }

    fn check_common(&self, status: reqwest::StatusCode) -> Result<(), String> {
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err("云服务访问令牌不对或没有权限".into());
        }
        Ok(())
    }
}

impl SyncStore for CloudStore {
    fn load_manifest(&self) -> Result<Option<Manifest>, String> {
        let resp = self
            .req(reqwest::Method::GET, &self.url("manifest"))
            .send()
            .map_err(|e| format!("连接云服务失败: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_common(resp.status())?;
        if !resp.status().is_success() {
            return Err(format!("云服务返回 {}", resp.status()));
        }
        let bytes = resp.bytes().map_err(|e| e.to_string())?;
        parse_manifest(&bytes).map(Some)
    }

    fn save_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        let resp = self
            .req(reqwest::Method::PUT, &self.url("manifest"))
            .json(manifest)
            .send()
            .map_err(|e| format!("连接云服务失败: {e}"))?;
        self.check_common(resp.status())?;
        if !resp.status().is_success() {
            return Err(format!("上传同步清单失败：云服务返回 {}", resp.status()));
        }
        Ok(())
    }

    fn list_devices(&self) -> Result<Vec<String>, String> {
        let resp = self
            .req(reqwest::Method::GET, &self.url("devices"))
            .send()
            .map_err(|e| format!("连接云服务失败: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        self.check_common(resp.status())?;
        if !resp.status().is_success() {
            return Err(format!("云服务返回 {}", resp.status()));
        }
        let list: DeviceListResponse = resp
            .json()
            .map_err(|e| format!("云服务返回格式异常: {e}"))?;
        let mut out: Vec<String> = list
            .devices
            .into_iter()
            .filter(|d| validate_id(d, "设备 ID").is_ok())
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    fn load_device(&self, uid: &str) -> Result<Option<DeviceDoc>, String> {
        let uid = validate_id(uid, "设备 ID")?;
        let resp = self
            .req(reqwest::Method::GET, &self.url(&format!("devices/{uid}")))
            .send()
            .map_err(|e| format!("连接云服务失败: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.check_common(resp.status())?;
        if !resp.status().is_success() {
            return Err(format!("云服务返回 {}", resp.status()));
        }
        let bytes = resp.bytes().map_err(|e| e.to_string())?;
        parse_device_doc(&bytes).map(Some)
    }

    fn save_device(&self, uid: &str, doc: &DeviceDoc) -> Result<(), String> {
        let uid = validate_id(uid, "设备 ID")?;
        let resp = self
            .req(reqwest::Method::PUT, &self.url(&format!("devices/{uid}")))
            .json(doc)
            .send()
            .map_err(|e| format!("连接云服务失败: {e}"))?;
        self.check_common(resp.status())?;
        if !resp.status().is_success() {
            return Err(format!("上传设备日志失败：云服务返回 {}", resp.status()));
        }
        Ok(())
    }
}

// ============ 配置与状态 ============

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct StoredConfig {
    transport: String,
    actor: String,
    device_name: String,
    folder_path: Option<String>,
    url: Option<String>,
    username: Option<String>,
    password: Option<String>,
    remote_path: Option<String>,
    cloud_url: Option<String>,
    token: Option<String>,
    workspace_id: String,
    workspace_name: String,
    last_sync_at: Option<i64>,
    last_report: Option<SyncReport>,
    peers: Vec<PeerInfo>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PeerInfo {
    pub device_uid: String,
    pub actor: String,
    pub device_name: String,
    pub platform: String,
    pub updated_at: i64,
    pub op_count: usize,
    pub is_self: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AppliedCounts {
    pub decisions: usize,
    pub stars: usize,
    pub times: usize,
    pub tags: usize,
    pub albums: usize,
    pub projects: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncReport {
    pub at: i64,
    pub transport: String,
    /// 本次本地新生成并上传的操作数
    pub pushed: usize,
    /// 本次从其他设备新拉取的操作数
    pub pulled: usize,
    /// 合并后实际写回本地数据的变更数
    pub applied: AppliedCounts,
    pub skipped: usize,
    pub peers: usize,
    pub message: String,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub configured: bool,
    pub transport: Option<String>,
    pub actor: String,
    pub device_uid: String,
    pub device_name: String,
    pub platform: String,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub folder_path: Option<String>,
    pub url: Option<String>,
    pub username: Option<String>,
    pub remote_path: Option<String>,
    pub cloud_url: Option<String>,
    pub has_secret: bool,
    pub last_sync_at: Option<i64>,
    pub last_report: Option<SyncReport>,
    pub peers: Vec<PeerInfo>,
    pub op_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfigInput {
    pub transport: String,
    pub actor: Option<String>,
    pub device_name: Option<String>,
    pub folder_path: Option<String>,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub remote_path: Option<String>,
    pub cloud_url: Option<String>,
    pub token: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
}

fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM sync_meta WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
    .map_err(|e| e.to_string())
}

fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO sync_meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn load_config(conn: &Connection) -> Result<Option<StoredConfig>, String> {
    match meta_get(conn, META_CONFIG)? {
        Some(raw) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(|e| format!("同步配置损坏：{e}")),
        None => Ok(None),
    }
}

fn save_config(conn: &Connection, cfg: &StoredConfig) -> Result<(), String> {
    let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    meta_set(conn, META_CONFIG, &raw)
}

fn get_device_uid(conn: &Connection) -> Result<Option<String>, String> {
    meta_get(conn, META_DEVICE_UID)
}

fn ensure_device_uid(conn: &Connection) -> Result<String, String> {
    if let Some(uid) = get_device_uid(conn)? {
        if validate_id(&uid, "设备 ID").is_ok() {
            return Ok(uid);
        }
    }
    let uid = format!("dev-{}", random_hex(12));
    meta_set(conn, META_DEVICE_UID, &uid)?;
    Ok(uid)
}

fn build_store(cfg: &StoredConfig) -> Result<Box<dyn SyncStore>, String> {
    match cfg.transport.as_str() {
        "folder" => {
            let path = cfg.folder_path.as_deref().unwrap_or("").trim();
            if path.is_empty() {
                return Err("请填写或选择同步目录".into());
            }
            Ok(Box::new(FolderStore::new(PathBuf::from(path))?))
        }
        "webdav" => {
            let url = cfg.url.as_deref().unwrap_or("").trim();
            if url.is_empty() {
                return Err("请填写 WebDAV 地址".into());
            }
            let client = DavClient::new(
                url,
                cfg.username.as_deref().unwrap_or(""),
                cfg.password.as_deref().unwrap_or(""),
            )?;
            Ok(Box::new(WebdavStore::new(
                client,
                cfg.remote_path.as_deref().unwrap_or(""),
            )))
        }
        "cloud" => {
            let url = cfg.cloud_url.as_deref().unwrap_or("").trim();
            if url.is_empty() {
                return Err("请填写云服务地址".into());
            }
            let ws = if cfg.workspace_id.trim().is_empty() {
                return Err("缺少同步空间 ID".into());
            } else {
                cfg.workspace_id.as_str()
            };
            Ok(Box::new(CloudStore::new(
                url,
                cfg.token.as_deref().unwrap_or(""),
                ws,
            )?))
        }
        other => Err(format!("未知同步方式: {other}")),
    }
}

fn status_conn(conn: &Connection) -> Result<SyncStatus, String> {
    let cfg = load_config(conn)?;
    let op_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sync_ops", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let device_uid = get_device_uid(conn)?.unwrap_or_default();
    let platform = default_platform().to_string();
    match cfg {
        Some(c) => {
            let has_secret = !c.password.as_deref().unwrap_or("").is_empty()
                || !c.token.as_deref().unwrap_or("").is_empty();
            Ok(SyncStatus {
                configured: true,
                transport: Some(c.transport),
                actor: c.actor,
                device_uid,
                device_name: c.device_name,
                platform,
                workspace_id: if c.workspace_id.is_empty() {
                    None
                } else {
                    Some(c.workspace_id)
                },
                workspace_name: if c.workspace_name.is_empty() {
                    None
                } else {
                    Some(c.workspace_name)
                },
                folder_path: c.folder_path,
                url: c.url,
                username: c.username,
                remote_path: c.remote_path,
                cloud_url: c.cloud_url,
                has_secret,
                last_sync_at: c.last_sync_at,
                last_report: c.last_report,
                peers: c.peers,
                op_count,
            })
        }
        None => Ok(SyncStatus {
            configured: false,
            actor: default_actor(),
            device_uid,
            device_name: default_device_name(),
            platform,
            op_count,
            ..Default::default()
        }),
    }
}

fn configure_conn(conn: &mut Connection, input: SyncConfigInput) -> Result<SyncStatus, String> {
    let transport = input.transport.trim().to_string();
    if !matches!(transport.as_str(), "folder" | "webdav" | "cloud") {
        return Err(format!("未知同步方式: {transport}"));
    }
    let old = load_config(conn)?;
    let old_same = old.as_ref().filter(|c| c.transport == transport);
    let actor = clean_actor(input.actor.as_deref());
    let device_name = input
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(60).collect::<String>())
        .unwrap_or_else(|| {
            old_same
                .map(|c| c.device_name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(default_device_name)
        });
    let workspace_id_input = input
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| validate_id(s, "同步空间 ID"))
        .transpose()?
        .unwrap_or_default();
    let mut cfg = StoredConfig {
        transport: transport.clone(),
        actor,
        device_name,
        folder_path: input
            .folder_path
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        url: input
            .url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        username: input.username.map(|s| s.trim().to_string()),
        password: input
            .password
            .filter(|s| !s.is_empty())
            .or_else(|| old_same.and_then(|c| c.password.clone())),
        remote_path: input
            .remote_path
            .map(|s| s.trim().trim_matches('/').to_string()),
        cloud_url: input
            .cloud_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        token: input
            .token
            .filter(|s| !s.is_empty())
            .or_else(|| old_same.and_then(|c| c.token.clone())),
        workspace_id: if transport == "cloud" {
            if workspace_id_input.is_empty() {
                format!("ws-{}", random_hex(10))
            } else {
                workspace_id_input.clone()
            }
        } else {
            String::new()
        },
        workspace_name: String::new(),
        last_sync_at: old_same.and_then(|c| c.last_sync_at),
        last_report: old_same.and_then(|c| c.last_report.clone()),
        peers: Vec::new(),
    };

    let store = build_store(&cfg)?;
    let manifest = match store.load_manifest()? {
        Some(m) => m,
        None => {
            let ws_id = if !cfg.workspace_id.is_empty() {
                cfg.workspace_id.clone()
            } else if !workspace_id_input.is_empty() {
                workspace_id_input.clone()
            } else {
                format!("ws-{}", random_hex(10))
            };
            let name = input
                .workspace_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(60).collect::<String>())
                .unwrap_or_else(|| "家庭照片协作空间".into());
            let m = Manifest {
                format: SYNC_FORMAT.into(),
                version: SYNC_VERSION,
                workspace_id: ws_id.clone(),
                name,
                created_at: db::now_secs(),
                created_by: cfg.actor.clone(),
            };
            store.save_manifest(&m)?;
            m
        }
    };
    if cfg.transport == "cloud"
        && !cfg.workspace_id.is_empty()
        && cfg.workspace_id != manifest.workspace_id
    {
        return Err("这个云服务空间 ID 与服务器上的清单不一致，请检查空间 ID".into());
    }
    cfg.workspace_id = manifest.workspace_id.clone();
    cfg.workspace_name = manifest.name.clone();

    // 换了一个同步空间：清掉上一个空间的本地日志/快照，重新从当前本地状态建立基线。
    let last_ws = meta_get(conn, META_WORKSPACE)?.unwrap_or_default();
    if !last_ws.is_empty() && last_ws != manifest.workspace_id {
        conn.execute_batch("DELETE FROM sync_ops; DELETE FROM sync_snapshot;")
            .map_err(|e| e.to_string())?;
        let _ = meta_set(conn, META_OP_SEQ, "0");
        let _ = meta_set(conn, META_LAST_TS, "0");
    }
    meta_set(conn, META_WORKSPACE, &manifest.workspace_id)?;
    ensure_device_uid(conn)?;
    save_config(conn, &cfg)?;
    status_conn(conn)
}

// ============ 本地状态（工程文件快照）============

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct PortableQuery {
    decision: Option<String>,
    dup_only: Option<bool>,
    favorite_only: Option<bool>,
    photos_album: Option<String>,
    photos_keyword: Option<String>,
    photos_person: Option<String>,
    tag: Option<String>,
    album_uid: Option<String>,
    source_fingerprint: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct EntityState {
    name: String,
    note: Option<String>,
    created_at: i64,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    query: Option<PortableQuery>,
    #[serde(default)]
    members: BTreeSet<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct LocalState {
    decisions: BTreeMap<String, String>,
    stars: BTreeMap<String, i64>,
    times: BTreeMap<String, i64>,
    tags: BTreeMap<String, BTreeSet<String>>,
    albums: BTreeMap<String, EntityState>,
    projects: BTreeMap<String, EntityState>,
}

fn ensure_sync_uids(conn: &Connection) -> Result<(), String> {
    for (table, prefix) in [("albums", "al"), ("projects", "pj")] {
        let ids: Vec<i64> = {
            let sql = format!(
                "SELECT id FROM {table} WHERE sync_uid IS NULL OR TRIM(sync_uid) = '' ORDER BY id"
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };
        for id in ids {
            let mut done = false;
            for _ in 0..5 {
                let uid = format!("{prefix}-{}", random_hex(10));
                let sql = format!("UPDATE {table} SET sync_uid = ?1 WHERE id = ?2");
                match conn.execute(&sql, params![uid, id]) {
                    Ok(_) => {
                        done = true;
                        break;
                    }
                    Err(_) => continue,
                }
            }
            if !done {
                return Err(format!("无法为 {table} #{id} 分配同步标识"));
            }
        }
    }
    Ok(())
}

fn portable_from_query(
    q: &ProjectQuery,
    tag_names: &HashMap<i64, String>,
    album_uids: &HashMap<i64, String>,
    source_fps: &HashMap<i64, String>,
) -> Option<PortableQuery> {
    // 人物/设备是本机聚类或设备表里的数字 ID，无法可靠对齐到另一台设备，含这些条件的智能项目先保持本机。
    if q.person_id.is_some() || q.device_id.is_some() {
        return None;
    }
    let tag = match q.tag_id {
        Some(id) => Some(tag_names.get(&id)?.clone()),
        None => None,
    };
    let album_uid = match q.album_id {
        Some(id) => Some(album_uids.get(&id)?.clone()),
        None => None,
    };
    let source_fingerprint = match q.source_id {
        Some(id) => Some(source_fps.get(&id)?.clone()),
        None => None,
    };
    Some(PortableQuery {
        decision: q.decision.clone(),
        dup_only: q.dup_only,
        favorite_only: q.favorite_only,
        photos_album: q.photos_album.clone(),
        photos_keyword: q.photos_keyword.clone(),
        photos_person: q.photos_person.clone(),
        tag,
        album_uid,
        source_fingerprint,
    })
}

fn portable_to_query(
    conn: &Connection,
    pq: &PortableQuery,
) -> Result<Option<ProjectQuery>, String> {
    let album_id = match &pq.album_uid {
        Some(uid) => {
            let id: Option<i64> = conn
                .query_row("SELECT id FROM albums WHERE sync_uid = ?1", [uid], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| e.to_string())?;
            match id {
                Some(id) => Some(id),
                None => return Ok(None),
            }
        }
        None => None,
    };
    let source_id = match &pq.source_fingerprint {
        Some(fp) => {
            let id: Option<i64> = conn
                .query_row("SELECT id FROM sources WHERE fingerprint = ?1", [fp], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(|e| e.to_string())?;
            match id {
                Some(id) => Some(id),
                None => return Ok(None),
            }
        }
        None => None,
    };
    let tag_id = match &pq.tag {
        Some(name) => {
            let name = name.trim();
            if name.is_empty() {
                None
            } else {
                conn.execute(
                    "INSERT OR IGNORE INTO tags(name, created_at) VALUES (?1, ?2)",
                    params![name, db::now_secs()],
                )
                .map_err(|e| e.to_string())?;
                let id: Option<i64> = conn
                    .query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))
                    .optional()
                    .map_err(|e| e.to_string())?;
                match id {
                    Some(id) => Some(id),
                    None => return Ok(None),
                }
            }
        }
        None => None,
    };
    let q = ProjectQuery {
        decision: pq.decision.clone(),
        dup_only: pq.dup_only,
        tag_id,
        album_id,
        person_id: None,
        source_id,
        device_id: None,
        favorite_only: pq.favorite_only,
        photos_album: pq.photos_album.clone(),
        photos_keyword: pq.photos_keyword.clone(),
        photos_person: pq.photos_person.clone(),
    };
    if q.is_empty() {
        return Ok(None);
    }
    Ok(Some(q))
}

fn compute_local_state(conn: &Connection) -> Result<LocalState, String> {
    ensure_sync_uids(conn)?;
    let mut state = LocalState::default();

    // media_id -> content_hash（空 hash 的旧素材没有跨设备身份，跳过）
    let mut hash_by_media: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, content_hash FROM media WHERE content_hash <> '' ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            hash_by_media.insert(row.0, row.1);
        }
    }

    // 取舍 / 星级：按事件 id 顺序重放未撤销动作，和 EFF_DECISION/EFF_STARS 口径一致。
    {
        let mut stmt = conn
            .prepare(
                "SELECT v.media_id, v.decision, v.stars
                 FROM verdicts v JOIN actions a ON a.id = v.action_id AND a.undone = 0
                 ORDER BY v.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let Some(hash) = hash_by_media.get(&row.0) else {
                continue;
            };
            if let Some(d) = row.1 {
                if d.is_empty() {
                    state.decisions.remove(hash);
                } else {
                    state.decisions.insert(hash.clone(), d);
                }
            }
            if let Some(s) = row.2 {
                if s < 0 {
                    state.stars.remove(hash);
                } else {
                    state.stars.insert(hash.clone(), s);
                }
            }
        }
    }

    // 时间修正
    {
        let mut stmt = conn
            .prepare(
                "SELECT t.media_id, t.new_time
                 FROM time_overrides t JOIN actions a ON a.id = t.action_id AND a.undone = 0
                 ORDER BY t.id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let Some(hash) = hash_by_media.get(&row.0) else {
                continue;
            };
            if row.1 < 0 {
                state.times.remove(hash);
            } else {
                state.times.insert(hash.clone(), row.1);
            }
        }
    }

    // 标签成员
    {
        let mut stmt = conn
            .prepare(
                "SELECT tm.media_id, t.name
                 FROM tag_members tm JOIN tags t ON t.id = tm.tag_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Some(hash) = hash_by_media.get(&row.0) {
                state.tags.entry(hash.clone()).or_default().insert(row.1);
            }
        }
    }

    // 精选集
    let mut album_uid_by_id: HashMap<i64, String> = HashMap::new();
    let mut album_id_by_uid: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, sync_uid, name, note, created_at FROM albums ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let Some(uid) = row.1 else { continue };
            album_uid_by_id.insert(row.0, uid.clone());
            album_id_by_uid.insert(uid.clone(), row.0);
            state.albums.insert(
                uid,
                EntityState {
                    name: row.2,
                    note: row.3,
                    created_at: row.4,
                    kind: "album".into(),
                    query: None,
                    members: BTreeSet::new(),
                },
            );
        }
    }
    {
        let mut stmt = conn
            .prepare(
                "SELECT am.album_id, m.content_hash
                 FROM album_members am JOIN media m ON m.id = am.media_id
                 WHERE m.content_hash <> ''",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Some(uid) = album_uid_by_id.get(&row.0) {
                if let Some(a) = state.albums.get_mut(uid) {
                    a.members.insert(row.1);
                }
            }
        }
    }

    // 标签名 / 来源指纹（给智能项目做可移植转换）
    let mut tag_names: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, name FROM tags")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for (id, name) in rows.flatten() {
            tag_names.insert(id, name);
        }
    }
    let mut source_fps: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, fingerprint FROM sources WHERE fingerprint IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for (id, fp) in rows.flatten() {
            source_fps.insert(id, fp);
        }
    }

    // 项目
    let mut project_uid_by_id: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, sync_uid, name, note, kind, query_json, created_at
                 FROM projects ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let Some(uid) = row.1 else { continue };
            let kind = row.4;
            let portable = if kind == "smart" {
                let Some(raw) = row.5 else { continue };
                let Ok(q) = serde_json::from_str::<ProjectQuery>(&raw) else {
                    continue;
                };
                match portable_from_query(&q, &tag_names, &album_uid_by_id, &source_fps) {
                    Some(pq) => Some(pq),
                    None => continue, // 含本机 person/device 等不可移植筛选，先不参与同步
                }
            } else {
                None
            };
            project_uid_by_id.insert(row.0, uid.clone());
            state.projects.insert(
                uid,
                EntityState {
                    name: row.2,
                    note: row.3,
                    created_at: row.6,
                    kind,
                    query: portable,
                    members: BTreeSet::new(),
                },
            );
        }
    }
    {
        let mut stmt = conn
            .prepare(
                "SELECT pm.project_id, m.content_hash
                 FROM project_members pm JOIN media m ON m.id = pm.media_id
                 WHERE m.content_hash <> ''",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Some(uid) = project_uid_by_id.get(&row.0) {
                if let Some(p) = state.projects.get_mut(uid) {
                    p.members.insert(row.1);
                }
            }
        }
    }

    Ok(state)
}

// ============ 快照与操作生成 ============

fn load_snapshot(conn: &Connection) -> Result<Option<LocalState>, String> {
    let raw: Option<String> = conn
        .query_row("SELECT json FROM sync_snapshot WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| e.to_string())?;
    match raw {
        Some(s) => serde_json::from_str(&s)
            .map(Some)
            .map_err(|e| format!("同步快照损坏: {e}")),
        None => Ok(None),
    }
}

fn save_snapshot(conn: &Connection, state: &LocalState) -> Result<(), String> {
    let raw = serde_json::to_string(state).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO sync_snapshot(id, json, updated_at) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
        params![raw, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

struct Draft {
    kind: &'static str,
    subject: String,
    payload: Value,
}

fn flatten_tags(map: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for (hash, tags) in map {
        for tag in tags {
            out.insert((hash.clone(), tag.clone()));
        }
    }
    out
}

fn diff_entities(
    old: &BTreeMap<String, EntityState>,
    new: &BTreeMap<String, EntityState>,
    prefix: &str,
    meta_kind: &'static str,
    member_kind: &'static str,
    is_project: bool,
    out: &mut Vec<Draft>,
) {
    for (uid, old_e) in old {
        if !new.contains_key(uid) {
            let payload = if is_project {
                json!({
                    "name": old_e.name,
                    "note": old_e.note,
                    "kind": old_e.kind,
                    "query": null,
                    "createdAt": old_e.created_at,
                    "deleted": true
                })
            } else {
                json!({
                    "name": old_e.name,
                    "note": old_e.note,
                    "createdAt": old_e.created_at,
                    "deleted": true
                })
            };
            out.push(Draft {
                kind: meta_kind,
                subject: format!("{prefix}:{uid}"),
                payload,
            });
        }
    }
    for (uid, new_e) in new {
        let old_e = old.get(uid);
        let meta_changed = match old_e {
            None => true,
            Some(o) => {
                o.name != new_e.name
                    || o.note != new_e.note
                    || o.created_at != new_e.created_at
                    || (is_project && (o.kind != new_e.kind || o.query != new_e.query))
            }
        };
        if meta_changed {
            let payload = if is_project {
                json!({
                    "name": new_e.name,
                    "note": new_e.note,
                    "kind": new_e.kind,
                    "query": new_e.query,
                    "createdAt": new_e.created_at,
                    "deleted": false
                })
            } else {
                json!({
                    "name": new_e.name,
                    "note": new_e.note,
                    "createdAt": new_e.created_at,
                    "deleted": false
                })
            };
            out.push(Draft {
                kind: meta_kind,
                subject: format!("{prefix}:{uid}"),
                payload,
            });
        }
        let old_members: &BTreeSet<String> =
            old_e.map(|o| &o.members).unwrap_or_else(|| empty_set());
        for hash in new_e.members.difference(old_members) {
            out.push(Draft {
                kind: member_kind,
                subject: format!("asset:{hash}"),
                payload: json!({ "album": uid, "project": uid, "added": true }),
            });
        }
        for hash in old_members.difference(&new_e.members) {
            out.push(Draft {
                kind: member_kind,
                subject: format!("asset:{hash}"),
                payload: json!({ "album": uid, "project": uid, "added": false }),
            });
        }
    }
}

fn empty_set() -> &'static BTreeSet<String> {
    static EMPTY: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(BTreeSet::new)
}

fn diff_state(old: &LocalState, new: &LocalState) -> Vec<Draft> {
    let mut out = Vec::new();

    for (hash, value) in &new.decisions {
        if old.decisions.get(hash) != Some(value) {
            out.push(Draft {
                kind: "decision",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": value }),
            });
        }
    }
    for hash in old.decisions.keys() {
        if !new.decisions.contains_key(hash) {
            out.push(Draft {
                kind: "decision",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": null }),
            });
        }
    }

    for (hash, value) in &new.stars {
        if old.stars.get(hash) != Some(value) {
            out.push(Draft {
                kind: "stars",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": value }),
            });
        }
    }
    for hash in old.stars.keys() {
        if !new.stars.contains_key(hash) {
            out.push(Draft {
                kind: "stars",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": null }),
            });
        }
    }

    for (hash, value) in &new.times {
        if old.times.get(hash) != Some(value) {
            out.push(Draft {
                kind: "time",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": value, "note": null }),
            });
        }
    }
    for hash in old.times.keys() {
        if !new.times.contains_key(hash) {
            out.push(Draft {
                kind: "time",
                subject: format!("asset:{hash}"),
                payload: json!({ "value": null, "note": null }),
            });
        }
    }

    let old_tags = flatten_tags(&old.tags);
    let new_tags = flatten_tags(&new.tags);
    for (hash, tag) in new_tags.difference(&old_tags) {
        out.push(Draft {
            kind: "tag",
            subject: format!("asset:{hash}"),
            payload: json!({ "tag": tag, "added": true }),
        });
    }
    for (hash, tag) in old_tags.difference(&new_tags) {
        out.push(Draft {
            kind: "tag",
            subject: format!("asset:{hash}"),
            payload: json!({ "tag": tag, "added": false }),
        });
    }

    diff_entities(
        &old.albums,
        &new.albums,
        "album",
        "album.meta",
        "album.member",
        false,
        &mut out,
    );
    diff_entities(
        &old.projects,
        &new.projects,
        "project",
        "project.meta",
        "project.member",
        true,
        &mut out,
    );
    out
}

fn drafts_to_ops(
    conn: &Connection,
    drafts: &[Draft],
    device: &str,
    actor: &str,
    ts: i64,
    lamport_start: u64,
    increasing_lamport: bool,
) -> Result<Vec<SyncOp>, String> {
    if drafts.is_empty() {
        return Ok(Vec::new());
    }
    let seq_start: u64 = meta_get(conn, META_OP_SEQ)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut ops = Vec::with_capacity(drafts.len());
    for (i, d) in drafts.iter().enumerate() {
        let seq = seq_start + 1 + i as u64;
        let op = SyncOp {
            id: format!("op-{device}-{seq}-{}", random_hex(4)),
            device: device.to_string(),
            actor: actor.to_string(),
            ts,
            lamport: if increasing_lamport {
                lamport_start + 1 + i as u64
            } else {
                0
            },
            kind: d.kind.to_string(),
            subject: d.subject.clone(),
            payload: d.payload.clone(),
        };
        insert_sync_op(conn, &op)?;
        ops.push(op);
    }
    meta_set(
        conn,
        META_OP_SEQ,
        &(seq_start + drafts.len() as u64).to_string(),
    )?;
    Ok(ops)
}

fn insert_sync_op(conn: &Connection, op: &SyncOp) -> Result<bool, String> {
    let payload = serde_json::to_string(&op.payload).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO sync_ops(
                op_id, device_uid, actor, ts, lamport, kind, subject, payload, received_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                op.id,
                op.device,
                op.actor,
                op.ts,
                op.lamport as i64,
                op.kind,
                op.subject,
                payload,
                db::now_secs()
            ],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

fn load_all_ops(conn: &Connection) -> Result<Vec<SyncOp>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT op_id, device_uid, actor, ts, lamport, kind, subject, payload
             FROM sync_ops",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut ops = Vec::new();
    for row in rows.flatten() {
        let Ok(payload) = serde_json::from_str::<Value>(&row.7) else {
            continue;
        };
        ops.push(SyncOp {
            id: row.0,
            device: row.1,
            actor: row.2,
            ts: row.3,
            lamport: row.4.max(0) as u64,
            kind: row.5,
            subject: row.6,
            payload,
        });
    }
    Ok(ops)
}

fn local_ops_for(conn: &Connection, device: &str) -> Result<Vec<SyncOp>, String> {
    let all = load_all_ops(conn)?;
    let mut mine: Vec<SyncOp> = all.into_iter().filter(|o| o.device == device).collect();
    mine.sort_by(|a, b| (a.ts, a.lamport, a.id.as_str()).cmp(&(b.ts, b.lamport, b.id.as_str())));
    Ok(mine)
}

// ============ 合并解析 ============

#[derive(Clone, Debug)]
struct OpMeta {
    actor: String,
}

#[derive(Clone, Debug)]
struct Reg<T> {
    value: T,
    meta: OpMeta,
}

#[derive(Clone, Debug)]
struct AlbumMeta {
    name: String,
    note: Option<String>,
    created_at: i64,
    deleted: bool,
}

#[derive(Clone, Debug)]
struct ProjectMeta {
    name: String,
    note: Option<String>,
    kind: String,
    query: Option<PortableQuery>,
    created_at: i64,
    deleted: bool,
}

#[derive(Default)]
struct Resolved {
    decisions: HashMap<String, Reg<Option<String>>>,
    stars: HashMap<String, Reg<Option<i64>>>,
    times: HashMap<String, Reg<(Option<i64>, Option<String>)>>,
    tags: HashMap<(String, String), Reg<bool>>,
    albums: HashMap<String, Reg<AlbumMeta>>,
    album_members: HashMap<(String, String), Reg<bool>>,
    projects: HashMap<String, Reg<ProjectMeta>>,
    project_members: HashMap<(String, String), Reg<bool>>,
}

fn op_meta(op: &SyncOp) -> OpMeta {
    let actor = {
        let a = op.actor.trim();
        if a.is_empty() {
            if op.device.trim().is_empty() {
                "其他设备".into()
            } else {
                op.device.clone()
            }
        } else {
            a.to_string()
        }
    };
    OpMeta { actor }
}

fn cmp_stamp(a: &SyncOp, b: &SyncOp) -> std::cmp::Ordering {
    (a.ts, a.lamport, a.device.as_str(), a.id.as_str()).cmp(&(
        b.ts,
        b.lamport,
        b.device.as_str(),
        b.id.as_str(),
    ))
}

fn payload_string(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn payload_opt_string(v: &Value, key: &str) -> Option<String> {
    match v.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn payload_bool(v: &Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn payload_i64(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| x.as_i64())
}

fn resolve_ops(ops: &[SyncOp]) -> Resolved {
    let mut sorted: Vec<&SyncOp> = ops.iter().collect();
    sorted.sort_by(|a, b| cmp_stamp(a, b));
    let mut res = Resolved::default();

    for op in sorted {
        let meta = op_meta(op);
        match op.kind.as_str() {
            "decision" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let value = match op.payload.get("value") {
                    Some(Value::Null) | None => None,
                    Some(Value::String(s)) => match s.as_str() {
                        "keep" | "reject" | "pending" => Some(s.clone()),
                        _ => continue,
                    },
                    _ => continue,
                };
                res.decisions.insert(hash.to_string(), Reg { value, meta });
            }
            "stars" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let value = match op.payload.get("value") {
                    Some(Value::Null) | None => None,
                    Some(Value::Number(n)) => match n.as_i64() {
                        Some(v) if (0..=5).contains(&v) => Some(v),
                        _ => continue,
                    },
                    _ => continue,
                };
                res.stars.insert(hash.to_string(), Reg { value, meta });
            }
            "time" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let value = match op.payload.get("value") {
                    Some(Value::Null) | None => None,
                    Some(Value::Number(n)) => match n.as_i64() {
                        Some(v) if v > 0 => Some(v),
                        _ => continue,
                    },
                    _ => continue,
                };
                let note = payload_opt_string(&op.payload, "note");
                res.times.insert(
                    hash.to_string(),
                    Reg {
                        value: (value, note),
                        meta,
                    },
                );
            }
            "tag" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let Some(tag) = payload_string(&op.payload, "tag")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s.chars().count() <= 24)
                else {
                    continue;
                };
                let added = payload_bool(&op.payload, "added");
                res.tags
                    .insert((hash.to_string(), tag), Reg { value: added, meta });
            }
            "album.meta" => {
                let Some(uid) = op.subject.strip_prefix("album:") else {
                    continue;
                };
                let Some(name) = payload_string(&op.payload, "name")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s.chars().count() <= 80)
                else {
                    continue;
                };
                let value = AlbumMeta {
                    name,
                    note: payload_opt_string(&op.payload, "note"),
                    created_at: payload_i64(&op.payload, "createdAt").unwrap_or(0),
                    deleted: payload_bool(&op.payload, "deleted"),
                };
                res.albums.insert(uid.to_string(), Reg { value, meta });
            }
            "album.member" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let Some(uid) = payload_string(&op.payload, "album") else {
                    continue;
                };
                let added = payload_bool(&op.payload, "added");
                res.album_members
                    .insert((uid, hash.to_string()), Reg { value: added, meta });
            }
            "project.meta" => {
                let Some(uid) = op.subject.strip_prefix("project:") else {
                    continue;
                };
                let Some(name) = payload_string(&op.payload, "name")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s.chars().count() <= 80)
                else {
                    continue;
                };
                let kind = payload_string(&op.payload, "kind").unwrap_or_else(|| "manual".into());
                if kind != "manual" && kind != "smart" {
                    continue;
                }
                let query = match op.payload.get("query") {
                    Some(Value::Null) | None => None,
                    Some(v) => match serde_json::from_value::<PortableQuery>(v.clone()) {
                        Ok(q) => Some(q),
                        Err(_) => continue,
                    },
                };
                if kind == "smart" && query.is_none() {
                    continue;
                }
                let value = ProjectMeta {
                    name,
                    note: payload_opt_string(&op.payload, "note"),
                    kind,
                    query,
                    created_at: payload_i64(&op.payload, "createdAt").unwrap_or(0),
                    deleted: payload_bool(&op.payload, "deleted"),
                };
                res.projects.insert(uid.to_string(), Reg { value, meta });
            }
            "project.member" => {
                let Some(hash) = op.subject.strip_prefix("asset:") else {
                    continue;
                };
                let Some(uid) = payload_string(&op.payload, "project") else {
                    continue;
                };
                let added = payload_bool(&op.payload, "added");
                res.project_members
                    .insert((uid, hash.to_string()), Reg { value: added, meta });
            }
            _ => {}
        }
    }
    res
}

impl Resolved {
    fn active_tags(&self) -> HashMap<String, BTreeSet<String>> {
        let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
        for ((hash, tag), reg) in &self.tags {
            if reg.value {
                out.entry(hash.clone()).or_default().insert(tag.clone());
            }
        }
        out
    }

    fn active_album_members(&self, album_uid: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for ((uid, hash), reg) in &self.album_members {
            if uid == album_uid && reg.value {
                out.insert(hash.clone());
            }
        }
        out
    }

    fn active_project_members(&self, project_uid: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for ((uid, hash), reg) in &self.project_members {
            if uid == project_uid && reg.value {
                out.insert(hash.clone());
            }
        }
        out
    }
}

// ============ 合并结果写回本地 ============

fn media_ids_by_hash(conn: &Connection) -> Result<HashMap<String, Vec<i64>>, String> {
    let mut stmt = conn
        .prepare("SELECT content_hash, id FROM media WHERE content_hash <> '' ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut out: HashMap<String, Vec<i64>> = HashMap::new();
    for (hash, id) in rows.flatten() {
        out.entry(hash).or_default().push(id);
    }
    Ok(out)
}

fn insert_sync_action(conn: &Connection, actor: &str, label: &str) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO actions(kind, label, created_at, actor) VALUES ('sync', ?1, ?2, ?3)",
        params![label, db::now_secs(), actor],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn ensure_tag(conn: &Connection, name: &str) -> Result<i64, String> {
    conn.execute(
        "INSERT OR IGNORE INTO tags(name, created_at) VALUES (?1, ?2)",
        params![name, db::now_secs()],
    )
    .map_err(|e| e.to_string())?;
    conn.query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))
        .map_err(|e| e.to_string())
}

fn materialize(
    conn: &mut Connection,
    resolved: &Resolved,
    current: &LocalState,
) -> Result<(AppliedCounts, usize), String> {
    let mut applied = AppliedCounts::default();
    let mut skipped = 0usize;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let media_by_hash = media_ids_by_hash(&tx)?;

    // ---- 取舍 ----
    {
        let mut groups: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
        for hash in media_by_hash.keys() {
            let Some(reg) = resolved.decisions.get(hash) else {
                continue;
            };
            let current_v = current.decisions.get(hash).cloned();
            if reg.value != current_v {
                groups
                    .entry(reg.meta.actor.clone())
                    .or_default()
                    .push((hash.clone(), reg.value.clone()));
            }
        }
        for (actor, items) in groups {
            let label = format!("同步自 {actor}：更新 {} 张照片的取舍", items.len());
            let action_id = insert_sync_action(&tx, &actor, &label)?;
            for (hash, desired) in &items {
                let Some(ids) = media_by_hash.get(hash) else {
                    continue;
                };
                for id in ids {
                    tx.execute(
                        "INSERT INTO verdicts(action_id, media_id, decision, stars)
                         VALUES (?1, ?2, ?3, NULL)",
                        params![action_id, id, desired.clone().unwrap_or_default()],
                    )
                    .map_err(|e| e.to_string())?;
                }
                applied.decisions += 1;
            }
        }
    }

    // ---- 星级 ----
    {
        let mut groups: BTreeMap<String, Vec<(String, Option<i64>)>> = BTreeMap::new();
        for hash in media_by_hash.keys() {
            let Some(reg) = resolved.stars.get(hash) else {
                continue;
            };
            let current_v = current.stars.get(hash).copied();
            if reg.value != current_v {
                groups
                    .entry(reg.meta.actor.clone())
                    .or_default()
                    .push((hash.clone(), reg.value));
            }
        }
        for (actor, items) in groups {
            let label = format!("同步自 {actor}：更新 {} 张照片的星级", items.len());
            let action_id = insert_sync_action(&tx, &actor, &label)?;
            for (hash, desired) in &items {
                let Some(ids) = media_by_hash.get(hash) else {
                    continue;
                };
                let stars = desired.unwrap_or(-1);
                for id in ids {
                    tx.execute(
                        "INSERT INTO verdicts(action_id, media_id, decision, stars)
                         VALUES (?1, ?2, NULL, ?3)",
                        params![action_id, id, stars],
                    )
                    .map_err(|e| e.to_string())?;
                }
                applied.stars += 1;
            }
        }
    }

    // ---- 时间修正 ----
    {
        let mut groups: BTreeMap<String, Vec<(String, Option<i64>, Option<String>)>> =
            BTreeMap::new();
        for hash in media_by_hash.keys() {
            let Some(reg) = resolved.times.get(hash) else {
                continue;
            };
            let current_v = current.times.get(hash).copied();
            if reg.value.0 != current_v {
                groups.entry(reg.meta.actor.clone()).or_default().push((
                    hash.clone(),
                    reg.value.0,
                    reg.value.1.clone(),
                ));
            }
        }
        for (actor, items) in groups {
            let label = format!("同步自 {actor}：修正 {} 张拍摄时间", items.len());
            let action_id = insert_sync_action(&tx, &actor, &label)?;
            for (hash, desired, note) in &items {
                let Some(ids) = media_by_hash.get(hash) else {
                    continue;
                };
                let new_time = desired.unwrap_or(-1);
                for id in ids {
                    tx.execute(
                        "INSERT INTO time_overrides(action_id, media_id, new_time, note)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![action_id, id, new_time, note],
                    )
                    .map_err(|e| e.to_string())?;
                }
                applied.times += 1;
            }
        }
    }

    // ---- 标签 ----
    {
        let active = resolved.active_tags();
        let mut groups: BTreeMap<String, Vec<(String, String, bool)>> = BTreeMap::new();
        for hash in media_by_hash.keys() {
            let desired = active.get(hash).cloned().unwrap_or_default();
            let cur = current.tags.get(hash).cloned().unwrap_or_default();
            for tag in desired.difference(&cur) {
                let actor = resolved
                    .tags
                    .get(&(hash.clone(), tag.clone()))
                    .map(|r| r.meta.actor.clone())
                    .unwrap_or_else(|| "其他设备".into());
                groups
                    .entry(actor)
                    .or_default()
                    .push((hash.clone(), tag.clone(), true));
            }
            for tag in cur.difference(&desired) {
                let actor = resolved
                    .tags
                    .get(&(hash.clone(), tag.clone()))
                    .map(|r| r.meta.actor.clone())
                    .unwrap_or_else(|| "其他设备".into());
                groups
                    .entry(actor)
                    .or_default()
                    .push((hash.clone(), tag.clone(), false));
            }
        }
        for (actor, items) in groups {
            let label = format!("同步自 {actor}：更新 {} 个标签标记", items.len());
            let action_id = insert_sync_action(&tx, &actor, &label)?;
            for (hash, tag, added) in &items {
                let tag_id = ensure_tag(&tx, tag)?;
                let Some(ids) = media_by_hash.get(hash) else {
                    continue;
                };
                for id in ids {
                    tx.execute(
                        "INSERT INTO tag_ops(action_id, tag_id, media_id, added)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![action_id, tag_id, id, if *added { 1 } else { 0 }],
                    )
                    .map_err(|e| e.to_string())?;
                }
                applied.tags += 1;
            }
        }
    }

    // ---- 精选集 ----
    for (uid, reg) in &resolved.albums {
        let meta = &reg.value;
        let local_id: Option<i64> = tx
            .query_row("SELECT id FROM albums WHERE sync_uid = ?1", [uid], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        if meta.deleted {
            if let Some(id) = local_id {
                tx.execute("DELETE FROM album_members WHERE album_id = ?1", [id])
                    .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM albums WHERE id = ?1", [id])
                    .map_err(|e| e.to_string())?;
                applied.albums += 1;
            }
            continue;
        }
        let album_id = match local_id {
            Some(id) => {
                let (old_name, old_note): (String, Option<String>) = tx
                    .query_row("SELECT name, note FROM albums WHERE id = ?1", [id], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                if old_name != meta.name || old_note != meta.note {
                    tx.execute(
                        "UPDATE albums SET name = ?1, note = ?2 WHERE id = ?3",
                        params![meta.name, meta.note, id],
                    )
                    .map_err(|e| e.to_string())?;
                    applied.albums += 1;
                }
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO albums(name, note, created_at, sync_uid) VALUES (?1, ?2, ?3, ?4)",
                    params![meta.name, meta.note, meta.created_at, uid],
                )
                .map_err(|e| e.to_string())?;
                applied.albums += 1;
                tx.last_insert_rowid()
            }
        };
        let desired_set = resolved.active_album_members(uid);
        let mut current_hashes: HashMap<String, Vec<i64>> = HashMap::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT am.media_id, m.content_hash
                     FROM album_members am JOIN media m ON m.id = am.media_id
                     WHERE am.album_id = ?1 AND m.content_hash <> ''",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([album_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                current_hashes.entry(row.1).or_default().push(row.0);
            }
        }
        for (hash, ids) in &media_by_hash {
            let want = desired_set.contains(hash);
            let has = current_hashes.contains_key(hash);
            if want && !has {
                tx.execute(
                    "INSERT OR IGNORE INTO album_members(album_id, media_id, score)
                     VALUES (?1, ?2, 0)",
                    params![album_id, ids[0]],
                )
                .map_err(|e| e.to_string())?;
                applied.albums += 1;
            } else if !want && has {
                for id in ids {
                    tx.execute(
                        "DELETE FROM album_members WHERE album_id = ?1 AND media_id = ?2",
                        params![album_id, id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                applied.albums += 1;
            }
        }
    }

    // ---- 项目 ----
    for (uid, reg) in &resolved.projects {
        let meta = &reg.value;
        let local_id: Option<i64> = tx
            .query_row("SELECT id FROM projects WHERE sync_uid = ?1", [uid], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        if meta.deleted {
            if let Some(id) = local_id {
                tx.execute("DELETE FROM project_members WHERE project_id = ?1", [id])
                    .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM projects WHERE id = ?1", [id])
                    .map_err(|e| e.to_string())?;
                applied.projects += 1;
            }
            continue;
        }
        let query_json: Option<String> = if meta.kind == "smart" {
            let Some(pq) = meta.query.as_ref() else {
                skipped += 1;
                continue;
            };
            match portable_to_query(&tx, pq)? {
                Some(q) => Some(serde_json::to_string(&q).map_err(|e| e.to_string())?),
                None => {
                    skipped += 1;
                    continue;
                }
            }
        } else {
            None
        };
        let project_id = match local_id {
            Some(id) => {
                let (old_name, old_note, old_kind, old_query): (
                    String,
                    Option<String>,
                    String,
                    Option<String>,
                ) = tx
                    .query_row(
                        "SELECT name, note, kind, query_json FROM projects WHERE id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .map_err(|e| e.to_string())?;
                if old_name != meta.name
                    || old_note != meta.note
                    || old_kind != meta.kind
                    || old_query != query_json
                {
                    tx.execute(
                        "UPDATE projects SET name = ?1, note = ?2, kind = ?3, query_json = ?4,
                         updated_at = ?5 WHERE id = ?6",
                        params![
                            meta.name,
                            meta.note,
                            meta.kind,
                            query_json,
                            db::now_secs(),
                            id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                    applied.projects += 1;
                }
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO projects(name, note, kind, query_json, created_at, updated_at, sync_uid)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        meta.name,
                        meta.note,
                        meta.kind,
                        query_json,
                        meta.created_at,
                        db::now_secs(),
                        uid
                    ],
                )
                .map_err(|e| e.to_string())?;
                applied.projects += 1;
                tx.last_insert_rowid()
            }
        };
        if meta.kind == "manual" {
            let desired_set = resolved.active_project_members(uid);
            let mut current_hashes: HashMap<String, Vec<i64>> = HashMap::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT pm.media_id, m.content_hash
                         FROM project_members pm JOIN media m ON m.id = pm.media_id
                         WHERE pm.project_id = ?1 AND m.content_hash <> ''",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([project_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                for row in rows.flatten() {
                    current_hashes.entry(row.1).or_default().push(row.0);
                }
            }
            for (hash, ids) in &media_by_hash {
                let want = desired_set.contains(hash);
                let has = current_hashes.contains_key(hash);
                if want && !has {
                    tx.execute(
                        "INSERT OR IGNORE INTO project_members(project_id, media_id, added_at)
                         VALUES (?1, ?2, ?3)",
                        params![project_id, ids[0], db::now_secs()],
                    )
                    .map_err(|e| e.to_string())?;
                    applied.projects += 1;
                } else if !want && has {
                    for id in ids {
                        tx.execute(
                            "DELETE FROM project_members WHERE project_id = ?1 AND media_id = ?2",
                            params![project_id, id],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                    applied.projects += 1;
                }
            }
        }
    }

    tx.commit().map_err(|e| e.to_string())?;
    Ok((applied, skipped))
}

// ============ 同步主流程 ============

fn max_local_ts(conn: &Connection) -> Result<i64, String> {
    let op_max: i64 = conn
        .query_row("SELECT COALESCE(MAX(ts), 0) FROM sync_ops", [], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    let meta_ts: i64 = meta_get(conn, META_LAST_TS)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok(op_max.max(meta_ts))
}

fn max_lamport(conn: &Connection) -> Result<u64, String> {
    let v: i64 = conn
        .query_row("SELECT COALESCE(MAX(lamport), 0) FROM sync_ops", [], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    Ok(v.max(0) as u64)
}

fn sync_now_conn(conn: &mut Connection) -> Result<SyncReport, String> {
    let mut cfg = load_config(conn)?
        .ok_or_else(|| "还没有配置同步空间，请先选择网盘目录、WebDAV 或云服务".to_string())?;
    let store = build_store(&cfg)?;
    let device_uid = ensure_device_uid(conn)?;
    let actor = clean_actor(Some(&cfg.actor));
    let device_name = if cfg.device_name.trim().is_empty() {
        default_device_name()
    } else {
        cfg.device_name.clone()
    };

    // 1) 清单：存在则加入它，不存在则创建（正常流程在配置时已经建好，这里兜底）。
    let mut manifest = match store.load_manifest()? {
        Some(m) => m,
        None => {
            let ws_id = if cfg.workspace_id.trim().is_empty() {
                format!("ws-{}", random_hex(10))
            } else {
                cfg.workspace_id.clone()
            };
            let m = Manifest {
                format: SYNC_FORMAT.into(),
                version: SYNC_VERSION,
                workspace_id: ws_id.clone(),
                name: if cfg.workspace_name.trim().is_empty() {
                    "家庭照片协作空间".into()
                } else {
                    cfg.workspace_name.clone()
                },
                created_at: db::now_secs(),
                created_by: actor.clone(),
            };
            store.save_manifest(&m)?;
            m
        }
    };
    if cfg.transport == "cloud"
        && !cfg.workspace_id.is_empty()
        && cfg.workspace_id != manifest.workspace_id
    {
        return Err("这个云服务空间 ID 与服务器上的清单不一致".into());
    }
    let last_ws = meta_get(conn, META_WORKSPACE)?.unwrap_or_default();
    if !last_ws.is_empty() && last_ws != manifest.workspace_id {
        conn.execute_batch("DELETE FROM sync_ops; DELETE FROM sync_snapshot;")
            .map_err(|e| e.to_string())?;
        let _ = meta_set(conn, META_OP_SEQ, "0");
        let _ = meta_set(conn, META_LAST_TS, "0");
    }
    let _ = meta_set(conn, META_WORKSPACE, &manifest.workspace_id);

    // 2) 拉取其他设备日志，并入 sync_ops。
    let mut peers: Vec<PeerInfo> = Vec::new();
    let mut pulled_new = 0usize;
    for uid in store.list_devices()? {
        if uid == device_uid {
            continue;
        }
        let Some(doc) = store.load_device(&uid)? else {
            continue;
        };
        if !doc.workspace_id.is_empty() && doc.workspace_id != manifest.workspace_id {
            continue;
        }
        let mut op_count = 0usize;
        for op in &doc.ops {
            if op.device != uid {
                // 设备日志里只应出现自己的操作；不合规的跳过，避免冒名覆盖。
                continue;
            }
            let inserted = insert_sync_op(conn, op)?;
            if inserted {
                pulled_new += 1;
            }
            op_count += 1;
        }
        peers.push(PeerInfo {
            device_uid: uid.clone(),
            actor: clean_actor(Some(&doc.actor)),
            device_name: if doc.device_name.trim().is_empty() {
                uid.clone()
            } else {
                doc.device_name.clone()
            },
            platform: doc.platform.clone(),
            updated_at: doc.updated_at,
            op_count,
            is_self: false,
        });
    }

    // 3) 本地状态 vs 上次快照 → 生成新的本地操作。
    let snapshot = load_snapshot(conn)?;
    let current = compute_local_state(conn)?;
    let bootstrap = snapshot.is_none();
    let old = snapshot.unwrap_or_default();
    let drafts = diff_state(&old, &current);
    let remote_max_ts = max_local_ts(conn)?;
    let pushed_ops = if drafts.is_empty() {
        Vec::new()
    } else if bootstrap {
        drafts_to_ops(conn, &drafts, &device_uid, &actor, 1, 0, false)?
    } else {
        let base_ts = now_ms().max(remote_max_ts.saturating_add(1));
        let lamport = max_lamport(conn)?;
        let ops = drafts_to_ops(conn, &drafts, &device_uid, &actor, base_ts, lamport, true)?;
        meta_set(conn, META_LAST_TS, &base_ts.to_string())?;
        ops
    };
    let pushed = pushed_ops.len();
    let max_ts = max_local_ts(conn)?;

    // 4) 合并所有操作并写回本地事件表。
    let all_ops = load_all_ops(conn)?;
    let resolved = resolve_ops(&all_ops);
    let (applied, skipped) = materialize(conn, &resolved, &current)?;

    // 5) 本地状态（只含本机素材/实体）作为下一次 diff 的基线。
    let after = compute_local_state(conn)?;
    save_snapshot(conn, &after)?;
    let _ = meta_set(conn, META_LAST_TS, &max_ts.to_string());

    // 6) 把本设备的完整日志写回传输层。
    let own_ops = local_ops_for(conn, &device_uid)?;
    let now = db::now_secs();
    let doc = DeviceDoc {
        format: SYNC_FORMAT.into(),
        version: SYNC_VERSION,
        workspace_id: manifest.workspace_id.clone(),
        device: device_uid.clone(),
        actor: actor.clone(),
        device_name: device_name.clone(),
        platform: default_platform().into(),
        updated_at: now,
        ops: own_ops.clone(),
    };
    store.save_device(&device_uid, &doc)?;
    if manifest.name.is_empty() {
        manifest.name = if cfg.workspace_name.is_empty() {
            "家庭照片协作空间".into()
        } else {
            cfg.workspace_name.clone()
        };
        store.save_manifest(&manifest)?;
    }
    peers.push(PeerInfo {
        device_uid: device_uid.clone(),
        actor: actor.clone(),
        device_name: device_name.clone(),
        platform: default_platform().into(),
        updated_at: now,
        op_count: own_ops.len(),
        is_self: true,
    });
    peers.sort_by(|a, b| {
        (b.is_self, b.updated_at, a.device_uid.as_str()).cmp(&(
            a.is_self,
            a.updated_at,
            b.device_uid.as_str(),
        ))
    });

    let applied_total = applied.decisions
        + applied.stars
        + applied.times
        + applied.tags
        + applied.albums
        + applied.projects;
    let mut parts: Vec<String> = Vec::new();
    if pushed > 0 {
        parts.push(format!("上传 {pushed} 条本地修改"));
    }
    if pulled_new > 0 {
        parts.push(format!("拉取 {pulled_new} 条其他设备的修改"));
    }
    if applied_total > 0 {
        parts.push(format!("合并写入 {applied_total} 项"));
    }
    if skipped > 0 {
        parts.push(format!(
            "{skipped} 个智能项目因筛选条件无法在本机映射而跳过"
        ));
    }
    let message = if parts.is_empty() {
        "已是最新，没有需要合并的修改".into()
    } else {
        parts.join("；")
    };
    let report = SyncReport {
        at: now,
        transport: cfg.transport.clone(),
        pushed,
        pulled: pulled_new,
        applied,
        skipped,
        peers: peers.len(),
        message: message.clone(),
    };
    cfg.workspace_id = manifest.workspace_id.clone();
    cfg.workspace_name = manifest.name.clone();
    cfg.actor = actor;
    cfg.device_name = device_name;
    cfg.last_sync_at = Some(now);
    cfg.last_report = Some(report.clone());
    cfg.peers = peers;
    save_config(conn, &cfg)?;
    Ok(report)
}

// ============ Tauri 命令 ============

#[tauri::command]
pub fn sync_status(state: State<'_, AppState>) -> Result<SyncStatus, String> {
    let conn = lock(&state.db);
    status_conn(&conn)
}

#[tauri::command]
pub fn sync_configure(
    state: State<'_, AppState>,
    config: SyncConfigInput,
) -> Result<SyncStatus, String> {
    let mut conn = lock(&state.db);
    configure_conn(&mut conn, config)
}

#[tauri::command]
pub fn sync_disconnect(state: State<'_, AppState>) -> Result<SyncStatus, String> {
    let conn = lock(&state.db);
    conn.execute("DELETE FROM sync_meta WHERE key = ?1", [META_CONFIG])
        .map_err(|e| e.to_string())?;
    status_conn(&conn)
}

#[tauri::command]
pub async fn sync_now(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<SyncReport, String> {
    if state.sync_busy.swap(true, Ordering::SeqCst) {
        return Err("正在同步中，请稍候".into());
    }
    let cache = state.cache_dir.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut conn =
            db::init(&cache.join("wanflow.db")).map_err(|e| format!("数据库打开失败: {e}"))?;
        sync_now_conn(&mut conn)
    })
    .await;
    state.sync_busy.store(false, Ordering::SeqCst);
    let out = match result {
        Ok(inner) => inner,
        Err(e) => Err(format!("同步任务意外中断：{e}")),
    };
    if let Ok(report) = &out {
        use tauri::Emitter;
        let _ = app.emit("sync://done", report);
    }
    out
}

// ============ 测试 ============

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_media(conn: &Connection, hashes: &[&str]) -> Vec<i64> {
        let mut ids = Vec::new();
        for (i, h) in hashes.iter().enumerate() {
            conn.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES (?1, ?2, 'jpg', 'image', 10, 1, ?3, 100, 'exif', 0)",
                params![format!("/tmp/m{i}.jpg"), format!("m{i}.jpg"), h],
            )
            .unwrap();
            ids.push(conn.last_insert_rowid());
        }
        ids
    }

    fn decide(conn: &Connection, media_id: i64, decision: &str) {
        conn.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('decide', 'test', 0)",
            [],
        )
        .unwrap();
        let aid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, ?3, NULL)",
            params![aid, media_id, decision],
        )
        .unwrap();
    }

    fn current_decision(conn: &Connection, media_id: i64) -> Option<String> {
        let sql = format!(
            "SELECT vd.decision FROM media m {EFF_DECISION} WHERE m.id = ?1",
            EFF_DECISION = db::EFF_DECISION
        );
        conn.query_row(&sql, [media_id], |r| r.get(0)).unwrap()
    }

    fn current_stars(conn: &Connection, media_id: i64) -> Option<i64> {
        let sql = format!(
            "SELECT vs.stars FROM media m {EFF_STARS} WHERE m.id = ?1",
            EFF_STARS = db::EFF_STARS
        );
        conn.query_row(&sql, [media_id], |r| r.get(0)).unwrap()
    }

    fn seed_config(conn: &mut Connection, root: &Path) {
        configure_conn(
            conn,
            SyncConfigInput {
                transport: "folder".into(),
                actor: Some("爸爸".into()),
                device_name: Some("测试机".into()),
                folder_path: Some(root.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: Some("测试空间".into()),
            },
        )
        .unwrap();
    }

    #[test]
    fn folder_sync_merges_decisions_tags_albums_projects_between_devices() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("share");
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1", "h2"]);
        let ids_b = seed_media(&b, &["h1", "h2"]);

        // 设备 A 先建立空间并做一组本地修改
        seed_config(&mut a, &shared);
        decide(&a, ids_a[0], "keep");
        a.execute("INSERT INTO tags(name, created_at) VALUES ('旅行', 0)", [])
            .unwrap();
        let tag_id = a.last_insert_rowid();
        a.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('tag', '打标签', 0)",
            [],
        )
        .unwrap();
        let act = a.last_insert_rowid();
        a.execute(
            "INSERT INTO tag_ops(action_id, tag_id, media_id, added) VALUES (?1, ?2, ?3, 1)",
            params![act, tag_id, ids_a[0]],
        )
        .unwrap();
        a.execute(
            "INSERT INTO albums(name, created_at) VALUES ('周岁', 0)",
            [],
        )
        .unwrap();
        let album_id = a.last_insert_rowid();
        a.execute(
            "INSERT INTO album_members(album_id, media_id, score) VALUES (?1, ?2, 0)",
            params![album_id, ids_a[1]],
        )
        .unwrap();
        a.execute(
            "INSERT INTO projects(name, note, kind, created_at, updated_at) VALUES ('精选', NULL, 'manual', 0, 0)",
            [],
        )
        .unwrap();
        let project_id = a.last_insert_rowid();
        a.execute(
            "INSERT INTO project_members(project_id, media_id, added_at) VALUES (?1, ?2, 0)",
            params![project_id, ids_a[1]],
        )
        .unwrap();
        let rep_a = sync_now_conn(&mut a).unwrap();
        assert!(rep_a.pushed > 0);

        // 设备 B 加入同一个目录（复用清单），同步后应拿到 A 的全部工程状态
        {
            let input = SyncConfigInput {
                transport: "folder".into(),
                actor: Some("妈妈".into()),
                device_name: Some("另一台".into()),
                folder_path: Some(shared.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: None,
            };
            configure_conn(&mut b, input).unwrap();
            let rep_b = sync_now_conn(&mut b).unwrap();
            assert!(rep_b.pulled > 0, "B 应拉取 A 的操作");
        }
        assert_eq!(current_decision(&b, ids_b[0]).as_deref(), Some("keep"));
        let tag_count: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM tag_members tm JOIN tags t ON t.id = tm.tag_id
                 WHERE t.name = '旅行' AND tm.media_id = ?1",
                [ids_b[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tag_count, 1);
        let album_count: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM album_members am JOIN albums al ON al.id = am.album_id
                 WHERE al.name = '周岁' AND am.media_id = ?1",
                [ids_b[1]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(album_count, 1);
        let project_count: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM project_members pm JOIN projects p ON p.id = pm.project_id
                 WHERE p.name = '精选' AND pm.media_id = ?1",
                [ids_b[1]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(project_count, 1);

        // 反向：B 给另一个媒体加星并改标签，A 同步后也能拿到
        b.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('decide', 'star', 0)",
            [],
        )
        .unwrap();
        let aid = b.last_insert_rowid();
        b.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, NULL, 4)",
            params![aid, ids_b[1]],
        )
        .unwrap();
        let rep_b2 = sync_now_conn(&mut b).unwrap();
        assert!(rep_b2.pushed > 0);
        let _ = sync_now_conn(&mut a).unwrap();
        assert_eq!(current_stars(&a, ids_a[1]), Some(4));
    }

    #[test]
    fn concurrent_edits_converge_with_later_writer_winning() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("share");
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1"]);
        let ids_b = seed_media(&b, &["h1"]);
        seed_config(&mut a, &shared);
        configure_conn(
            &mut b,
            SyncConfigInput {
                transport: "folder".into(),
                actor: Some("妈妈".into()),
                device_name: None,
                folder_path: Some(shared.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: None,
            },
        )
        .unwrap();
        // 先建立一个共同基线
        decide(&a, ids_a[0], "keep");
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        assert_eq!(current_decision(&b, ids_b[0]).as_deref(), Some("keep"));

        // 两边离线同时改，A 先同步，B 后同步：B 的修改应胜出并最终让 A 收敛
        decide(&a, ids_a[0], "reject");
        decide(&b, ids_b[0], "pending");
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        assert_eq!(current_decision(&b, ids_b[0]).as_deref(), Some("pending"));
        sync_now_conn(&mut a).unwrap();
        assert_eq!(current_decision(&a, ids_a[0]).as_deref(), Some("pending"));
    }

    #[test]
    fn clearing_decision_and_removing_membership_syncs_across_devices() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("share");
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1"]);
        let ids_b = seed_media(&b, &["h1"]);
        seed_config(&mut a, &shared);
        configure_conn(
            &mut b,
            SyncConfigInput {
                transport: "folder".into(),
                actor: Some("妈妈".into()),
                device_name: None,
                folder_path: Some(shared.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: None,
            },
        )
        .unwrap();
        // 打标签并同步
        a.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('tag', 'tag', 0)",
            [],
        )
        .unwrap();
        let act = a.last_insert_rowid();
        a.execute("INSERT INTO tags(name, created_at) VALUES ('海', 0)", [])
            .unwrap();
        let tid = a.last_insert_rowid();
        a.execute(
            "INSERT INTO tag_ops(action_id, tag_id, media_id, added) VALUES (?1, ?2, ?3, 1)",
            params![act, tid, ids_a[0]],
        )
        .unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        let count = |conn: &Connection| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM tag_members", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count(&b), 1);

        // A 撤销标签动作（undo = actions.undone=1），再同步 → B 的标签也应消失
        a.execute("UPDATE actions SET undone = 1", []).unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        assert_eq!(count(&b), 0);

        // A 设置星级后清除（-1 哨兵），同步后 B 也为空
        a.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('decide', 's', 0)",
            [],
        )
        .unwrap();
        let aid = a.last_insert_rowid();
        a.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, NULL, 5)",
            params![aid, ids_a[0]],
        )
        .unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        assert_eq!(current_stars(&b, ids_b[0]), Some(5));
        a.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('decide', 'clear', 0)",
            [],
        )
        .unwrap();
        let aid2 = a.last_insert_rowid();
        a.execute(
            "INSERT INTO verdicts(action_id, media_id, decision, stars) VALUES (?1, ?2, NULL, -1)",
            params![aid2, ids_a[0]],
        )
        .unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        assert_eq!(current_stars(&b, ids_b[0]), None);
    }

    #[test]
    fn sync_actions_stay_out_of_local_undo_stack() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("share");
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1"]);
        let _ids_b = seed_media(&b, &["h1"]);
        seed_config(&mut a, &shared);
        configure_conn(
            &mut b,
            SyncConfigInput {
                transport: "folder".into(),
                actor: Some("妈妈".into()),
                device_name: None,
                folder_path: Some(shared.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: None,
            },
        )
        .unwrap();
        decide(&a, ids_a[0], "keep");
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        // B 里同步落了一条 kind='sync' 的 action
        let sync_actions: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM actions WHERE kind = 'sync'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sync_actions > 0);
        // 但本地撤销栈只看非 sync 动作：此时没有可撤销的本地动作
        let undoable: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM actions WHERE undone = 0 AND kind <> 'sync'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(undoable, 0);
    }

    // ---- 传输层集成测试：用进程内极简 HTTP 桩验证 WebDAV 与云服务 ----

    use std::collections::{HashMap, HashSet};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct StubState {
        files: HashMap<String, Vec<u8>>,
        dirs: HashSet<String>,
        token: Option<String>,
    }

    struct StubServer {
        addr: String,
        state: Arc<Mutex<StubState>>,
        stop: Arc<AtomicBool>,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl StubServer {
        fn start(token: Option<&str>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let state = Arc::new(Mutex::new(StubState {
                token: token.map(|s| s.to_string()),
                ..Default::default()
            }));
            let stop = Arc::new(AtomicBool::new(false));
            let state2 = state.clone();
            let stop2 = stop.clone();
            let join = std::thread::spawn(move || {
                while !stop2.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = handle_stub_conn(stream, &state2);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            // 测试进程里可能收到信号打断 accept；不要因此关掉监听 socket。
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                    }
                }
            });
            Self {
                addr: format!("http://{}", addr),
                state,
                stop,
                join: Some(join),
            }
        }
    }

    impl Drop for StubServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    fn send_stub(stream: &mut std::net::TcpStream, status: u16, reason: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn handle_stub_conn(
        mut stream: std::net::TcpStream,
        state: &Arc<Mutex<StubState>>,
    ) -> std::io::Result<()> {
        // 监听 socket 设为非阻塞；部分平台 accept 出来的连接会继承该模式，
        // 导致 Windows 上 read_line 偶发 WouldBlock 而直接断开连接。
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let parts: Vec<&str> = line.trim().split(' ').collect();
        if parts.len() < 2 {
            send_stub(&mut stream, 400, "Bad Request", b"{\"error\":\"bad\"}");
            return Ok(());
        }
        let method = parts[0].to_string();
        let path = parts[1].split('?').next().unwrap_or("").to_string();
        let mut headers: HashMap<String, String> = HashMap::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h)? == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0u8; len];
        if len > 0 {
            reader.read_exact(&mut body)?;
        }
        let mut st = state.lock().unwrap();

        // 云端 REST
        if path.starts_with("/v1/") {
            if let Some(expected) = &st.token {
                let ok = headers
                    .get("authorization")
                    .map(|h| h == &format!("Bearer {expected}"))
                    .unwrap_or(false);
                if !ok {
                    drop(st);
                    send_stub(
                        &mut stream,
                        401,
                        "Unauthorized",
                        b"{\"error\":\"unauthorized\"}",
                    );
                    return Ok(());
                }
            }
            let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
            if segs.len() < 4 || segs[0] != "v1" || segs[1] != "workspaces" {
                drop(st);
                send_stub(&mut stream, 404, "Not Found", b"{\"error\":\"not found\"}");
                return Ok(());
            }
            let ws = segs[2];
            let rest = &segs[3..];
            let mut status = (404u16, "Not Found");
            let mut out: Vec<u8> = b"{\"error\":\"not found\"}".to_vec();
            if rest == ["manifest"] {
                let key = format!("/v1/workspaces/{ws}/manifest");
                match method.as_str() {
                    "GET" => {
                        if let Some(v) = st.files.get(&key) {
                            status = (200, "OK");
                            out = v.clone();
                        }
                    }
                    "PUT" => {
                        drop(st);
                        state.lock().unwrap().files.insert(key, body);
                        send_stub(&mut stream, 200, "OK", b"{\"ok\":true}");
                        return Ok(());
                    }
                    _ => status = (405, "Method Not Allowed"),
                }
            } else if rest == ["devices"] && method == "GET" {
                let prefix = format!("/v1/workspaces/{ws}/devices/");
                let mut names: Vec<String> = st
                    .files
                    .keys()
                    .filter_map(|k| k.strip_prefix(&prefix))
                    .filter(|n| !n.contains('/'))
                    .map(|n| n.trim_end_matches(".json").to_string())
                    .collect();
                names.sort();
                status = (200, "OK");
                out = format!("{{\"devices\":{:?}}}", names).into_bytes();
            } else if rest.len() == 2 && rest[0] == "devices" {
                let key = format!("/v1/workspaces/{ws}/devices/{}", rest[1]);
                match method.as_str() {
                    "GET" => {
                        if let Some(v) = st.files.get(&key) {
                            status = (200, "OK");
                            out = v.clone();
                        }
                    }
                    "PUT" => {
                        drop(st);
                        state.lock().unwrap().files.insert(key, body);
                        send_stub(&mut stream, 200, "OK", b"{\"ok\":true}");
                        return Ok(());
                    }
                    _ => status = (405, "Method Not Allowed"),
                }
            }
            drop(st);
            send_stub(&mut stream, status.0, status.1, &out);
            return Ok(());
        }

        // WebDAV
        match method.as_str() {
            "MKCOL" => {
                let key = path.trim_end_matches('/').to_string() + "/";
                let existed = !st.dirs.insert(key.clone());
                drop(st);
                if existed {
                    send_stub(&mut stream, 405, "Method Not Allowed", b"");
                } else {
                    send_stub(&mut stream, 201, "Created", b"");
                }
            }
            "PUT" => {
                drop(st);
                state.lock().unwrap().files.insert(path, body);
                send_stub(&mut stream, 201, "Created", b"");
            }
            "GET" => {
                let data = st.files.get(&path).cloned();
                drop(st);
                match data {
                    Some(v) => send_stub(&mut stream, 200, "OK", &v),
                    None => send_stub(&mut stream, 404, "Not Found", b"{\"error\":\"not found\"}"),
                }
            }
            "PROPFIND" => {
                let exists = st.dirs.contains(&path)
                    || st.files.contains_key(&path)
                    || st.files.keys().any(|k| k.starts_with(&path));
                if !exists {
                    drop(st);
                    send_stub(&mut stream, 404, "Not Found", b"");
                    return Ok(());
                }
                let mut xml =
                    String::from("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">");
                xml.push_str(&format!(
                    "<D:response><D:href>{path}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>"
                ));
                let mut dirs: Vec<&String> = st
                    .dirs
                    .iter()
                    .filter(|d| d.starts_with(&path) && *d != &path)
                    .filter(|d| !d[path.len()..].trim_end_matches('/').contains('/'))
                    .collect();
                dirs.sort();
                for d in dirs {
                    xml.push_str(&format!(
                        "<D:response><D:href>{d}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>"
                    ));
                }
                let mut files: Vec<&String> = st
                    .files
                    .keys()
                    .filter(|k| k.starts_with(&path) && !k[path.len()..].contains('/'))
                    .collect();
                files.sort();
                for k in files {
                    let len = st.files.get(k).map(|v| v.len()).unwrap_or(0);
                    xml.push_str(&format!(
                        "<D:response><D:href>{k}</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>{len}</D:getcontentlength></D:prop></D:propstat></D:response>"
                    ));
                }
                xml.push_str("</D:multistatus>");
                drop(st);
                send_stub(&mut stream, 207, "Multi-Status", xml.as_bytes());
            }
            _ => {
                drop(st);
                send_stub(&mut stream, 405, "Method Not Allowed", b"");
            }
        }
        let _ = std::fs::metadata("/nonexistent");
        Ok(())
    }

    fn cloud_input(
        url: &str,
        token: &str,
        actor: &str,
        workspace_id: Option<&str>,
    ) -> SyncConfigInput {
        SyncConfigInput {
            transport: "cloud".into(),
            actor: Some(actor.into()),
            device_name: Some(actor.into()),
            folder_path: None,
            url: None,
            username: None,
            password: None,
            remote_path: None,
            cloud_url: Some(url.into()),
            token: Some(token.into()),
            workspace_id: workspace_id.map(|s| s.to_string()),
            workspace_name: Some("云端测试".into()),
        }
    }

    #[test]
    fn cloud_transport_roundtrip_between_two_devices() {
        let stub = StubServer::start(Some("tok"));
        let dir = tempfile::tempdir().unwrap();
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1"]);
        let ids_b = seed_media(&b, &["h1"]);

        let st = configure_conn(&mut a, cloud_input(&stub.addr, "tok", "爸爸", None)).unwrap();
        let ws = st.workspace_id.expect("应创建空间 ID");
        decide(&a, ids_a[0], "keep");
        let rep_a = sync_now_conn(&mut a).unwrap();
        assert!(rep_a.pushed > 0, "A 应上传本地基线");

        // 错误令牌在配置时就要报错
        let err = configure_conn(&mut b, cloud_input(&stub.addr, "wrong", "妈妈", Some(&ws)))
            .unwrap_err();
        assert!(err.contains("令牌"), "错误令牌应被拒绝: {err}");

        configure_conn(&mut b, cloud_input(&stub.addr, "tok", "妈妈", Some(&ws))).unwrap();
        let rep_b = sync_now_conn(&mut b).unwrap();
        assert!(rep_b.pulled > 0, "B 应拉取 A 的云端日志");
        assert_eq!(current_decision(&b, ids_b[1 - 1]).as_deref(), Some("keep"));
        // B 再改一次并同步，A 也能看到
        decide(&b, ids_b[0], "reject");
        sync_now_conn(&mut b).unwrap();
        sync_now_conn(&mut a).unwrap();
        assert_eq!(current_decision(&a, ids_a[0]).as_deref(), Some("reject"));
        let files = stub.state.lock().unwrap().files.clone();
        assert!(files.keys().any(|k| k.contains("/devices/")));
        assert!(files
            .keys()
            .all(|k| k.ends_with("manifest") || k.contains("/devices/")));
    }

    #[test]
    fn webdav_transport_roundtrip_between_two_devices() {
        let stub = StubServer::start(None);
        let dir = tempfile::tempdir().unwrap();
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1"]);
        let ids_b = seed_media(&b, &["h1"]);

        let make = |actor: &str| SyncConfigInput {
            transport: "webdav".into(),
            actor: Some(actor.into()),
            device_name: Some(actor.into()),
            folder_path: None,
            url: Some(format!("{}/dav/", stub.addr)),
            username: Some("u".into()),
            password: Some("p".into()),
            remote_path: Some("WanFlow".into()),
            cloud_url: None,
            token: None,
            workspace_id: None,
            workspace_name: Some("NAS 测试".into()),
        };
        let st = configure_conn(&mut a, make("爸爸")).unwrap();
        assert!(st.configured);
        decide(&a, ids_a[0], "keep");
        sync_now_conn(&mut a).unwrap();

        configure_conn(&mut b, make("妈妈")).unwrap();
        let rep_b = sync_now_conn(&mut b).unwrap();
        assert!(rep_b.pulled > 0, "B 应通过 WebDAV 拉取 A 的日志");
        assert_eq!(current_decision(&b, ids_b[0]).as_deref(), Some("keep"));
        sync_now_conn(&mut b).unwrap();
        assert_eq!(current_decision(&a, ids_a[0]).as_deref(), Some("keep"));
    }

    #[test]
    fn time_fixes_and_album_membership_removal_sync_and_converge() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("share");
        let mut a = db::init(&dir.path().join("a.db")).unwrap();
        let mut b = db::init(&dir.path().join("b.db")).unwrap();
        let ids_a = seed_media(&a, &["h1", "h2"]);
        let ids_b = seed_media(&b, &["h1", "h2"]);
        seed_config(&mut a, &shared);
        configure_conn(
            &mut b,
            SyncConfigInput {
                transport: "folder".into(),
                actor: Some("妈妈".into()),
                device_name: None,
                folder_path: Some(shared.to_string_lossy().to_string()),
                url: None,
                username: None,
                password: None,
                remote_path: None,
                cloud_url: None,
                token: None,
                workspace_id: None,
                workspace_name: None,
            },
        )
        .unwrap();

        // A 修正时间并建精选集
        a.execute(
            "INSERT INTO actions(kind, label, created_at) VALUES ('time', 'fix', 0)",
            [],
        )
        .unwrap();
        let aid = a.last_insert_rowid();
        a.execute(
            "INSERT INTO time_overrides(action_id, media_id, new_time, note) VALUES (?1, ?2, 1700000000, '校时')",
            params![aid, ids_a[0]],
        )
        .unwrap();
        a.execute(
            "INSERT INTO albums(name, created_at) VALUES ('册子', 0)",
            [],
        )
        .unwrap();
        let album_a = a.last_insert_rowid();
        a.execute(
            "INSERT INTO album_members(album_id, media_id, score) VALUES (?1, ?2, 0)",
            params![album_a, ids_a[0]],
        )
        .unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();

        let eff_time = |conn: &Connection, media_id: i64| -> Option<i64> {
            let sql = format!(
                "SELECT ot.eff FROM media m {EFF_TIME} WHERE m.id = ?1",
                EFF_TIME = db::EFF_TIME
            );
            conn.query_row(&sql, [media_id], |r| r.get(0)).unwrap()
        };
        assert_eq!(eff_time(&b, ids_b[0]), Some(1700000000));

        // B 把照片移出精选集 → A 同步后成员移除，但册子保留
        let album_b: i64 = b
            .query_row("SELECT id FROM albums WHERE name = '册子'", [], |r| {
                r.get(0)
            })
            .unwrap();
        b.execute(
            "DELETE FROM album_members WHERE album_id = ?1 AND media_id = ?2",
            params![album_b, ids_b[0]],
        )
        .unwrap();
        sync_now_conn(&mut b).unwrap();
        sync_now_conn(&mut a).unwrap();
        let member_count = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM album_members am JOIN albums al ON al.id = am.album_id WHERE al.name = '册子'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(member_count(&a), 0);
        assert_eq!(member_count(&b), 0);

        // A 删除精选集 → B 同步后也删掉
        a.execute("DELETE FROM albums WHERE name = '册子'", [])
            .unwrap();
        sync_now_conn(&mut a).unwrap();
        sync_now_conn(&mut b).unwrap();
        let album_left: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM albums WHERE name = '册子'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(album_left, 0);
    }
}
