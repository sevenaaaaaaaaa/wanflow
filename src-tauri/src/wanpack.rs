//! .wanpack：整库打包 / 恢复（metadata-only 一期）。
//!
//! 目标：把一个「库」打成一个文件，换台机器能原样打开——标签、精选集、时间修正、
//! 撤销历史都在 SQLite 里，随库一起走，不需要额外序列化。
//!
//! 不变量：
//! 1. 原图零写入。打包只读源库；默认不复制媒体字节。
//! 2. 目的路径不得落在任何来源目录内（与 export.rs 同一条规矩）。
//! 3. 容器 = 标准 ZIP（store，不压缩），根目录只有 manifest.json 与 library.sqlite。
//! 4. 恢复先校验 sha256，解到临时文件，校验通过才落到目的路径；失败不留半截库。
//! 5. 绝对路径按 sources[] 重映射；映射不上的保留原值，由调用方提示「离线」。
//!
//! 为什么自己写 ZIP 读写：仓库依赖里没有 zip，现拉 zip crate 会连带降级 21 个
//! 传递依赖（jiff / wasm-bindgen 一族）。store-only 的 ZIP 写读各一百多行，
//! 换来依赖零变动，且产物仍可被系统 unzip 打开，方便排查。

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const WANPACK_VERSION: u32 = 1;
/// 打包时的库表结构版本；恢复时统一交给 db::init 幂等升级
pub const SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_NAME: &str = "manifest.json";
pub const DB_NAME: &str = "library.sqlite";

#[derive(Debug)]
pub enum PackError {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    /// 包结构不对（缺文件、版本不认、不是 zip）
    Format(String),
    /// 路径不安全（例如目的目录在来源目录里）
    Unsafe(String),
    /// 目标已存在，需要显式覆盖
    Exists(PathBuf),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io(e) => write!(f, "读写失败：{e}"),
            PackError::Sqlite(e) => write!(f, "数据库失败：{e}"),
            PackError::Json(e) => write!(f, "manifest 解析失败：{e}"),
            PackError::Format(s) => write!(f, "包格式不对：{s}"),
            PackError::Unsafe(s) => write!(f, "路径不安全：{s}"),
            PackError::Exists(p) => write!(f, "目标已存在：{}", p.display()),
        }
    }
}

impl std::error::Error for PackError {}

impl From<io::Error> for PackError {
    fn from(e: io::Error) -> Self {
        PackError::Io(e)
    }
}
impl From<rusqlite::Error> for PackError {
    fn from(e: rusqlite::Error) -> Self {
        PackError::Sqlite(e)
    }
}
impl From<serde_json::Error> for PackError {
    fn from(e: serde_json::Error) -> Self {
        PackError::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, PackError>;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackSource {
    pub id: i64,
    pub kind: String,
    pub label: String,
    /// 本地源才有；网盘源为空
    #[serde(default)]
    pub root: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PackFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackStats {
    pub media: i64,
    pub actions: i64,
    pub tags: i64,
    pub albums: i64,
    pub faces: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackMediaEntry {
    pub media_id: i64,
    /// 包内相对路径，如 media/12/IMG_001.jpg
    pub zip_path: String,
    pub orig_path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub wanpack_version: u32,
    pub app_version: String,
    pub schema_version: u32,
    pub created_at: i64,
    pub stats: PackStats,
    pub sources: Vec<PackSource>,
    pub files: Vec<PackFile>,
    #[serde(default)]
    pub includes_media: bool,
    #[serde(default)]
    pub media_bytes: u64,
    #[serde(default)]
    pub media_entries: Vec<PackMediaEntry>,
}

#[derive(Clone, Debug, Default)]
pub struct PackOptions {
    pub overwrite: bool,
    /// 二期：同时把库里引用的本地原片按流式方式打进 .wanpack
    pub with_media: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackPlan {
    pub dest: PathBuf,
    pub db_bytes: u64,
    pub stats: PackStats,
    pub sources: Vec<PackSource>,
    /// 非空表示这次打包不能做，逐条是原因
    pub blocked: Vec<String>,
    pub with_media: bool,
    /// 实际存在于磁盘、将被打包的原片数量
    pub media_count: usize,
    /// 预计打包的原片总字节数
    pub media_bytes: u64,
    /// 数据库有记录但本机已找不到文件的条数（打包时会跳过并记入结果）
    pub missing_media: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackOutcome {
    pub dest: PathBuf,
    pub pack_bytes: u64,
    pub db_bytes: u64,
    pub stats: PackStats,
    pub sha256: String,
    pub with_media: bool,
    pub media_packed: usize,
    pub media_bytes: u64,
    pub media_skipped: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreOutcome {
    pub dest: PathBuf,
    pub stats: PackStats,
    pub media_rewritten: usize,
    pub sources_rewritten: usize,
    /// 没有命中任何映射的媒体条数（源可能已不在本机）
    pub media_unmapped: usize,
    /// 二期：从带原片包中解包出的原片数量（dry_run 下为预计解包数）
    pub media_extracted: usize,
    /// 二期：解包出的原片总字节数
    pub media_extract_bytes: u64,
    pub dry_run: bool,
}

/// 一条路径映射：恢复时把 from 前缀换成 to（按目录边界匹配）
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Remap {
    pub from: String,
    pub to: String,
}

// ── 读库 ────────────────────────────────────────────────────

fn read_sources(conn: &Connection) -> Result<Vec<PackSource>> {
    let mut stmt = conn.prepare("SELECT id, kind, label, root_path FROM sources ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok(PackSource {
            id: r.get(0)?,
            kind: r.get(1)?,
            label: r.get(2)?,
            root: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn count(conn: &Connection, table: &str) -> Result<i64> {
    // 表名来自本文件内的常量，不接受外部输入
    let sql = format!("SELECT COUNT(*) FROM {table}");
    match conn.query_row(&sql, [], |r| r.get(0)) {
        Ok(n) => Ok(n),
        // 老库还没有这张表（tags / faces 是后加的），按 0 计；恢复时由 db::init 补建
        Err(rusqlite::Error::SqliteFailure(_, Some(msg))) if msg.contains("no such table") => Ok(0),
        Err(e) => Err(e.into()),
    }
}

fn read_stats(conn: &Connection) -> Result<PackStats> {
    Ok(PackStats {
        media: count(conn, "media")?,
        actions: count(conn, "actions")?,
        tags: count(conn, "tags")?,
        albums: count(conn, "albums")?,
        faces: count(conn, "faces")?,
    })
}

// ── 路径安全 ────────────────────────────────────────────────

fn canonical(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// 目标文件还不存在，不能直接 canonicalize：先把父目录规范化再拼文件名。
/// macOS 上 /var 与 /private/var 是同一处，不这样做前缀比较会漏判。
fn canonical_target(dest: &Path) -> PathBuf {
    if let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) {
        if let Ok(p) = fs::canonicalize(parent) {
            return p.join(name);
        }
    }
    dest.to_path_buf()
}

/// 目的路径是否落在任何本地来源目录内（是则返回命中的来源说明）
pub fn dest_inside_sources(dest: &Path, sources: &[PackSource]) -> Option<String> {
    let dest_c = canonical_target(dest);
    for s in sources {
        let Some(root) = &s.root else { continue };
        if root.trim().is_empty() {
            continue;
        }
        let root_c = canonical(Path::new(root));
        if dest_c.starts_with(&root_c) {
            return Some(format!("{}（来源「{}」）", root_c.display(), s.label));
        }
    }
    None
}

// ── 打包 ────────────────────────────────────────────────────

/// 只读预览（默认 metadata-only）
pub fn plan(db_path: &Path, dest: &Path) -> Result<PackPlan> {
    plan_with_options(db_path, dest, false)
}

/// 只读预览：支持估算 --with-media 的文件数、总字节数与离线缺失数
pub fn plan_with_options(db_path: &Path, dest: &Path, with_media: bool) -> Result<PackPlan> {
    let conn = open_readonly(db_path)?;
    let stats = read_stats(&conn)?;
    let sources = read_sources(&conn)?;
    let db_bytes = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);

    let (media_count, media_bytes, missing_media) = if with_media {
        scan_media_for_pack(&conn)?
    } else {
        (0, 0, 0)
    };

    let mut blocked = Vec::new();
    if let Some(hit) = dest_inside_sources(dest, &sources) {
        blocked.push(format!("目的路径在来源目录内：{hit}"));
    }
    if dest.exists() {
        blocked.push(format!("目标已存在：{}", dest.display()));
    }
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            blocked.push(format!("目标目录不存在：{}", parent.display()));
        }
    }
    if dest.extension().and_then(|e| e.to_str()) != Some("wanpack") {
        blocked.push("扩展名建议用 .wanpack".to_string());
    }
    // 32-bit ZIP 容器单包上限 4 GiB（留出目录头余量）
    const MAX_ZIP32_BYTES: u64 = 0xF800_0000;
    if with_media && db_bytes.saturating_add(media_bytes) > MAX_ZIP32_BYTES {
        blocked.push("含原片总大小超过单包 3.8 GiB 上限，建议只打整库元数据，原片用硬盘直拷".to_string());
    }

    Ok(PackPlan {
        dest: dest.to_path_buf(),
        db_bytes,
        stats,
        sources,
        blocked,
        with_media,
        media_count,
        media_bytes,
        missing_media,
    })
}

fn scan_media_for_pack(conn: &Connection) -> Result<(usize, u64, usize)> {
    let mut stmt = conn.prepare("SELECT id, path, filename FROM media ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut count = 0usize;
    let mut bytes = 0u64;
    let mut missing = 0usize;
    for row in rows.flatten() {
        match fs::metadata(&row.1) {
            Ok(meta) if meta.is_file() => {
                count += 1;
                bytes = bytes.saturating_add(meta.len());
            }
            _ => missing += 1,
        }
    }
    Ok((count, bytes, missing))
}

fn safe_zip_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let clean: String = base
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "file".to_string()
    } else {
        clean
    }
}

fn open_readonly(db_path: &Path) -> Result<Connection> {
    use rusqlite::OpenFlags;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    Ok(Connection::open_with_flags(db_path, flags)?)
}

/// 打包。dry_run 只返回计划，不落盘。
pub fn pack(
    db_path: &Path,
    dest: &Path,
    app_version: &str,
    dry_run: bool,
    opts: &PackOptions,
) -> Result<PackOutcome> {
    pack_with_progress(db_path, dest, app_version, dry_run, opts, &|_| {})
}

/// 带阶段回调的打包：给界面报「现在做到哪一步」，避免大库打包时窗口看起来像是卡死。
pub fn pack_with_progress(
    db_path: &Path,
    dest: &Path,
    app_version: &str,
    dry_run: bool,
    opts: &PackOptions,
    progress: &dyn Fn(&str),
) -> Result<PackOutcome> {
    progress("正在检查目标位置");
    let plan = plan_with_options(db_path, dest, opts.with_media)?;
    // 「目标已存在」在 overwrite 下不算阻塞
    let hard: Vec<&String> = plan
        .blocked
        .iter()
        .filter(|m| !(opts.overwrite && m.starts_with("目标已存在")))
        .filter(|m| !m.starts_with("扩展名建议"))
        .collect();
    if !hard.is_empty() {
        return Err(PackError::Unsafe(
            hard.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("；"),
        ));
    }
    if dry_run {
        return Ok(PackOutcome {
            dest: dest.to_path_buf(),
            pack_bytes: 0,
            db_bytes: plan.db_bytes,
            stats: plan.stats,
            sha256: String::new(),
            with_media: opts.with_media,
            media_packed: plan.media_count,
            media_bytes: plan.media_bytes,
            media_skipped: plan.missing_media,
        });
    }
    if dest.exists() && !opts.overwrite {
        return Err(PackError::Exists(dest.to_path_buf()));
    }
    // 不预先删除旧包：若写到一半失败（磁盘满、被中断），旧包必须还在。
    // 新包先写 .partial，成功后用 rename 原子替换（同一卷上是原子操作）。

    progress("正在创建数据库快照");
    let temp_db = dest.with_extension("wanpack.snapshot");
    let _ = fs::remove_file(&temp_db);
    // VACUUM INTO 产出一致性快照（含 WAL 里已提交的内容）
    {
        let src = open_readonly(db_path)?;
        let snapshot = temp_db
            .to_str()
            .ok_or_else(|| PackError::Unsafe("快照路径不是 UTF-8".into()))?;
        // VACUUM INTO 的表达式不能直接绑参，路径里的单引号要自己转义
        let escaped = snapshot.replace('\'', "''");
        src.execute_batch(&format!("VACUUM INTO '{escaped}'"))?;
    }

    let partial = dest.with_extension("wanpack.partial");
    let _ = fs::remove_file(&partial);

    let result = (|| -> Result<PackOutcome> {
        let mut zw = ZipStreamWriter::create(&partial)?;
        progress("正在写入数据库快照");
        let (db_len, db_sha) = zw.write_file_entry(DB_NAME, &temp_db)?;

        let mut files = vec![PackFile {
            path: DB_NAME.to_string(),
            bytes: db_len,
            sha256: db_sha.clone(),
        }];
        let mut media_entries = Vec::new();
        let mut media_bytes_total = 0u64;
        let mut media_skipped = 0usize;

        if opts.with_media {
            let conn = open_readonly(&temp_db)?;
            let mut stmt = conn.prepare("SELECT id, path, filename FROM media ORDER BY id")?;
            let rows: Vec<(i64, String, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let total = rows.len();
            for (idx, (media_id, orig_path, filename)) in rows.into_iter().enumerate() {
                if idx % 10 == 0 || idx + 1 == total {
                    progress(&format!("正在流式打包原片 ({}/{})", idx + 1, total));
                }
                let p = Path::new(&orig_path);
                let Ok(meta) = fs::metadata(p) else {
                    media_skipped += 1;
                    continue;
                };
                if !meta.is_file() {
                    media_skipped += 1;
                    continue;
                }
                let zip_path = format!("media/{media_id}/{}", safe_zip_filename(&filename));
                let (bytes, sha) = zw.write_file_entry(&zip_path, p)?;
                media_bytes_total = media_bytes_total.saturating_add(bytes);
                files.push(PackFile {
                    path: zip_path.clone(),
                    bytes,
                    sha256: sha.clone(),
                });
                media_entries.push(PackMediaEntry {
                    media_id,
                    zip_path,
                    orig_path,
                    bytes,
                    sha256: sha,
                });
            }
        }

        let manifest = Manifest {
            wanpack_version: WANPACK_VERSION,
            app_version: app_version.to_string(),
            schema_version: SCHEMA_VERSION,
            created_at: chrono::Utc::now().timestamp(),
            stats: plan.stats,
            sources: plan.sources.clone(),
            files,
            includes_media: opts.with_media,
            media_bytes: media_bytes_total,
            media_entries,
        };
        let manifest_json = serde_json::to_vec_pretty(&manifest)?;

        progress("正在写入清单并封装");
        zw.write_bytes_entry(MANIFEST_NAME, &manifest_json)?;
        zw.finish()?;

        fs::rename(&partial, dest)?;
        progress("完成");

        Ok(PackOutcome {
            dest: dest.to_path_buf(),
            pack_bytes: fs::metadata(dest).map(|m| m.len()).unwrap_or(0),
            db_bytes: db_len,
            stats: manifest.stats,
            sha256: db_sha,
            with_media: opts.with_media,
            media_packed: manifest.media_entries.len(),
            media_bytes: media_bytes_total,
            media_skipped,
        })
    })();

    let _ = fs::remove_file(&temp_db);
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

// ── 检查 / 恢复 ─────────────────────────────────────────────

/// 只读打开包，返回 manifest（恢复前的预览；只读中央目录 + manifest，不把大包整份读入内存）
pub fn inspect(pack_path: &Path) -> Result<Manifest> {
    let mut zip = ZipIndex::open(pack_path)?;
    let raw = zip.read_entry_bytes(MANIFEST_NAME)?;
    let manifest: Manifest = serde_json::from_slice(&raw)?;
    if manifest.wanpack_version > WANPACK_VERSION {
        return Err(PackError::Format(format!(
            "包版本 {} 比本机支持的 {} 新",
            manifest.wanpack_version, WANPACK_VERSION
        )));
    }
    for f in &manifest.files {
        let meta = zip
            .entries
            .get(&f.path)
            .ok_or_else(|| PackError::Format(format!("缺少文件 {}", f.path)))?;
        if meta.size != f.bytes {
            return Err(PackError::Format(format!("{} 字节数不符", f.path)));
        }
    }
    Ok(manifest)
}

/// 恢复：校验 → 解出库 → 重映射路径 → 落到目的路径（兼容一期接口）
pub fn restore(
    pack_path: &Path,
    dest_db: &Path,
    remap: &[Remap],
    dry_run: bool,
    overwrite: bool,
) -> Result<RestoreOutcome> {
    restore_with_media_progress(pack_path, dest_db, remap, None, dry_run, overwrite, &|_| {})
}

pub fn restore_with_progress(
    pack_path: &Path,
    dest_db: &Path,
    remap: &[Remap],
    dry_run: bool,
    overwrite: bool,
    progress: &dyn Fn(&str),
) -> Result<RestoreOutcome> {
    restore_with_media_progress(pack_path, dest_db, remap, None, dry_run, overwrite, progress)
}

/// 二期恢复：支持从带原片的 .wanpack 流式解包原片到 media_dest，并自动重写对应媒体路径；
/// dry_run = true 时先校验包完整性并计算真实重映射/解包数量，但不写任何文件。
pub fn restore_with_media_progress(
    pack_path: &Path,
    dest_db: &Path,
    remap: &[Remap],
    media_dest: Option<&Path>,
    dry_run: bool,
    overwrite: bool,
    progress: &dyn Fn(&str),
) -> Result<RestoreOutcome> {
    progress("正在读取整库包索引");
    let manifest = inspect(pack_path)?;
    let mut zip = ZipIndex::open(pack_path)?;

    let db_meta = manifest
        .files
        .iter()
        .find(|f| f.path == DB_NAME)
        .ok_or_else(|| PackError::Format(format!("包里没有 {DB_NAME}")))?;

    progress("正在校验数据库完整性");
    let db_bytes = zip.read_entry_bytes(DB_NAME)?;
    let got = sha256_hex(&db_bytes);
    if got != db_meta.sha256 {
        return Err(PackError::Format(format!(
            "{} 校验失败（期望 {}，实际 {}）",
            db_meta.path, db_meta.sha256, got
        )));
    }
    if db_bytes.is_empty() {
        return Err(PackError::Format(format!("包里没有 {DB_NAME}")));
    }
    if !dry_run && dest_db.exists() && !overwrite {
        return Err(PackError::Exists(dest_db.to_path_buf()));
    }

    let extract_target = if manifest.includes_media {
        media_dest.filter(|p| !p.as_os_str().is_empty())
    } else {
        None
    };

    if dry_run {
        // 精确计算重映射/未映射/解包条数，不落任何文件
        let temp_check = std::env::temp_dir().join(format!(
            "wanflow-dryrun-{}-{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = fs::write(&temp_check, &db_bytes);
        let dry_res = (|| -> Result<RestoreOutcome> {
            let conn = Connection::open(&temp_check)?;
            let mut extracted_ids = HashMap::new();
            let mut extract_bytes = 0u64;
            if let Some(dir) = extract_target {
                for me in &manifest.media_entries {
                    let target = dir.join(&me.zip_path);
                    extracted_ids.insert(me.media_id, target.to_string_lossy().to_string());
                    extract_bytes = extract_bytes.saturating_add(me.bytes);
                }
            }
            let report = preview_remap_counts(&conn, remap, &extracted_ids)?;
            Ok(RestoreOutcome {
                dest: dest_db.to_path_buf(),
                stats: manifest.stats,
                media_rewritten: report.media_rewritten,
                sources_rewritten: report.sources_rewritten,
                media_unmapped: report.media_unmapped,
                media_extracted: extracted_ids.len(),
                media_extract_bytes: extract_bytes,
                dry_run: true,
            })
        })();
        let _ = fs::remove_file(&temp_check);
        return dry_res;
    }

    // 二期：如提供 media_dest 且包内含原片，先流式解包原片并逐文件校验 sha256
    let mut extracted_map: HashMap<i64, String> = HashMap::new();
    let mut media_extract_bytes = 0u64;
    if let Some(dir) = extract_target {
        fs::create_dir_all(dir)?;
        let total = manifest.media_entries.len();
        for (idx, me) in manifest.media_entries.iter().enumerate() {
            if idx % 10 == 0 || idx + 1 == total {
                progress(&format!("正在流式解包原片 ({}/{})", idx + 1, total));
            }
            // 安全防御：zip_path 不允许目录穿越
            if me.zip_path.contains("..") || me.zip_path.starts_with('/') || me.zip_path.starts_with('\\') {
                return Err(PackError::Unsafe(format!("包内路径不安全：{}", me.zip_path)));
            }
            let out_path = dir.join(&me.zip_path);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let part = out_path.with_extension("wanpack.part");
            let (written, sha) = zip.extract_entry_to_file(&me.zip_path, &part)?;
            if written != me.bytes || sha != me.sha256 {
                let _ = fs::remove_file(&part);
                return Err(PackError::Format(format!(
                    "{} 校验失败（期望 {}，实际 {}）",
                    me.zip_path, me.sha256, sha
                )));
            }
            if out_path.exists() {
                if overwrite {
                    fs::remove_file(&out_path)?;
                    fs::rename(&part, &out_path)?;
                } else {
                    // 目标已存在且同内容则跳过覆盖；不同则保留已有文件不破坏
                    let _ = fs::remove_file(&part);
                }
            } else {
                fs::rename(&part, &out_path)?;
            }
            extracted_map.insert(me.media_id, out_path.to_string_lossy().to_string());
            media_extract_bytes = media_extract_bytes.saturating_add(written);
        }
    }

    progress("正在写入并重映射数据库");
    let tmp = dest_db.with_extension("restore.partial");
    if let Some(parent) = dest_db.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(&tmp, &db_bytes)?;

    let report = {
        let conn = Connection::open(&tmp)?;
        remap_paths_with_extracted(&conn, remap, &extracted_map, extract_target)?
    };

    if dest_db.exists() {
        fs::remove_file(dest_db)?;
    }
    fs::rename(&tmp, dest_db)?;
    // 统一交给 db::init 幂等升级（老包缺的列会补上），并收成自包含单文件：
    // 切回 DELETE 日志模式，免得 -wal / -shm 跟着恢复产物跑
    {
        let _ = crate::db::init(dest_db)?;
        let conn = Connection::open(dest_db)?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;");
    }
    progress("完成");

    Ok(RestoreOutcome {
        dest: dest_db.to_path_buf(),
        stats: manifest.stats,
        media_rewritten: report.media_rewritten,
        sources_rewritten: report.sources_rewritten,
        media_unmapped: report.media_unmapped,
        media_extracted: extracted_map.len(),
        media_extract_bytes,
        dry_run: false,
    })
}

#[derive(Default, Debug)]
struct RemapReport {
    media_rewritten: usize,
    sources_rewritten: usize,
    media_unmapped: usize,
}

fn remap_one(path: &str, map: &[Remap]) -> Option<String> {
    for m in map {
        if m.from.is_empty() {
            continue;
        }
        let Some(rest) = path.strip_prefix(m.from.as_str()) else {
            continue;
        };
        // 只在目录边界上替换：/a/b 不能吃掉 /a/bc
        if !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('\\') {
            continue;
        }
        let rest = rest.trim_start_matches(['/', '\\']);
        if rest.is_empty() {
            return Some(m.to.clone());
        }
        return Some(format!("{}/{}", m.to.trim_end_matches(['/', '\\']), rest));
    }
    None
}

fn preview_remap_counts(
    conn: &Connection,
    map: &[Remap],
    extracted: &HashMap<i64, String>,
) -> Result<RemapReport> {
    let mut report = RemapReport::default();
    {
        let mut stmt = conn.prepare("SELECT root_path FROM sources WHERE root_path IS NOT NULL")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for old in rows {
            if remap_one(&old, map).is_some() {
                report.sources_rewritten += 1;
            }
        }
    }
    {
        let mut stmt = conn.prepare("SELECT id, path FROM media")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, old) in rows {
            if extracted.contains_key(&id) || remap_one(&old, map).is_some() {
                report.media_rewritten += 1;
            } else {
                report.media_unmapped += 1;
            }
        }
    }
    Ok(report)
}

fn remap_paths_with_extracted(
    conn: &Connection,
    map: &[Remap],
    extracted: &HashMap<i64, String>,
    media_dest: Option<&Path>,
) -> Result<RemapReport> {
    let mut report = RemapReport::default();
    if map.is_empty() && extracted.is_empty() {
        report.media_unmapped = count(conn, "media")? as usize;
        return Ok(report);
    }

    let tx = conn.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare("SELECT id, root_path FROM sources WHERE root_path IS NOT NULL")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (id, old) in rows {
            if let Some(new) = remap_one(&old, map) {
                tx.execute(
                    "UPDATE sources SET root_path = ?1 WHERE id = ?2",
                    params![new, id],
                )?;
                report.sources_rewritten += 1;
            }
        }
    }
    if let Some(dir) = media_dest {
        if !extracted.is_empty() {
            let root = dir.to_string_lossy().to_string();
            let exists: i64 = tx.query_row(
                "SELECT COUNT(*) FROM sources WHERE root_path = ?1",
                params![root],
                |r| r.get(0),
            )?;
            if exists == 0 {
                tx.execute(
                    "INSERT INTO sources(kind, label, root_path, created_at) VALUES ('folder', '整库包解包原片', ?1, ?2)",
                    params![root, chrono::Utc::now().timestamp()],
                )?;
                report.sources_rewritten += 1;
            }
        }
    }
    {
        let mut stmt = tx.prepare("SELECT id, path FROM media")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (id, old) in rows {
            if let Some(new_path) = extracted.get(&id) {
                tx.execute("UPDATE media SET path = ?1 WHERE id = ?2", params![new_path, id])?;
                report.media_rewritten += 1;
            } else if let Some(new) = remap_one(&old, map) {
                tx.execute("UPDATE media SET path = ?1 WHERE id = ?2", params![new, id])?;
                report.media_rewritten += 1;
            } else {
                report.media_unmapped += 1;
            }
        }
    }
    tx.commit()?;
    Ok(report)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ── 流式 store-only ZIP（写 / 索引读）─────────────────────────
// 只支持 method=0；64 KB 分块流式读写，大照片库不 OOM，产物可被系统 unzip 打开。

fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    table
}

fn crc32_update(table: &[u32; 256], mut crc: u32, data: &[u8]) -> u32 {
    for b in data {
        crc = table[((crc ^ *b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc
}

struct ZipStreamWriter {
    w: BufWriter<File>,
    central: Vec<u8>,
    count: u16,
    table: [u32; 256],
}

impl ZipStreamWriter {
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;

    fn create(dest: &Path) -> Result<Self> {
        let f = File::create(dest)?;
        Ok(Self {
            w: BufWriter::with_capacity(64 * 1024, f),
            central: Vec::new(),
            count: 0,
            table: crc32_table(),
        })
    }

    fn write_bytes_entry(&mut self, name: &str, data: &[u8]) -> Result<(u64, String)> {
        let mut cursor = io::Cursor::new(data);
        self.write_reader_entry(name, &mut cursor)
    }

    fn write_file_entry(&mut self, name: &str, src: &Path) -> Result<(u64, String)> {
        let f = File::open(src)?;
        let mut reader = BufReader::with_capacity(64 * 1024, f);
        self.write_reader_entry(name, &mut reader)
    }

    fn write_reader_entry<R: Read>(&mut self, name: &str, reader: &mut R) -> Result<(u64, String)> {
        let offset = self.w.stream_position()?;
        if offset > u32::MAX as u64 {
            return Err(PackError::Unsafe("整库包超过 4 GiB 32 位 ZIP 上限".into()));
        }
        let name_bytes = name.as_bytes();
        // 先写占位 CRC / size，流式写完正文后回填
        self.w.write_all(&0x0403_4b50u32.to_le_bytes())?;
        self.w.write_all(&20u16.to_le_bytes())?;
        self.w.write_all(&0x0800u16.to_le_bytes())?;
        self.w.write_all(&0u16.to_le_bytes())?; // store
        self.w.write_all(&Self::DOS_TIME.to_le_bytes())?;
        self.w.write_all(&Self::DOS_DATE.to_le_bytes())?;
        self.w.write_all(&0u32.to_le_bytes())?; // crc placeholder
        self.w.write_all(&0u32.to_le_bytes())?; // csize placeholder
        self.w.write_all(&0u32.to_le_bytes())?; // usize placeholder
        self.w.write_all(&(name_bytes.len() as u16).to_le_bytes())?;
        self.w.write_all(&0u16.to_le_bytes())?; // extra len
        self.w.write_all(name_bytes)?;

        let mut buf = [0u8; 64 * 1024];
        let mut crc = 0xFFFF_FFFFu32;
        let mut sha = Sha256::new();
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            crc = crc32_update(&self.table, crc, chunk);
            sha.update(chunk);
            self.w.write_all(chunk)?;
            total = total.saturating_add(n as u64);
        }
        let crc = crc ^ 0xFFFF_FFFF;
        if total > u32::MAX as u64 {
            return Err(PackError::Unsafe(format!("{name} 超过单文件 4 GiB 上限")));
        }
        let size32 = total as u32;
        let end_pos = self.w.stream_position()?;
        if end_pos > u32::MAX as u64 {
            return Err(PackError::Unsafe("整库包超过 4 GiB 32 位 ZIP 上限".into()));
        }

        // 回填本地头的 crc + csize + usize（偏移 14..26）
        self.w.seek(SeekFrom::Start(offset + 14))?;
        self.w.write_all(&crc.to_le_bytes())?;
        self.w.write_all(&size32.to_le_bytes())?;
        self.w.write_all(&size32.to_le_bytes())?;
        self.w.seek(SeekFrom::Start(end_pos))?;

        self.central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        self.central.extend_from_slice(&20u16.to_le_bytes());
        self.central.extend_from_slice(&0x0800u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&Self::DOS_TIME.to_le_bytes());
        self.central.extend_from_slice(&Self::DOS_DATE.to_le_bytes());
        self.central.extend_from_slice(&crc.to_le_bytes());
        self.central.extend_from_slice(&size32.to_le_bytes());
        self.central.extend_from_slice(&size32.to_le_bytes());
        self.central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u16.to_le_bytes());
        self.central.extend_from_slice(&0u32.to_le_bytes());
        self.central.extend_from_slice(&(offset as u32).to_le_bytes());
        self.central.extend_from_slice(name_bytes);
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| PackError::Unsafe("整库包条目数超过 65535 上限".into()))?;

        let sha_hex: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok((total, sha_hex))
    }

    fn finish(mut self) -> Result<()> {
        let cd_offset = self.w.stream_position()?;
        if cd_offset > u32::MAX as u64 {
            return Err(PackError::Unsafe("整库包超过 4 GiB 32 位 ZIP 上限".into()));
        }
        self.w.write_all(&self.central)?;
        self.w.write_all(&0x0605_4b50u32.to_le_bytes())?;
        self.w.write_all(&0u16.to_le_bytes())?;
        self.w.write_all(&0u16.to_le_bytes())?;
        self.w.write_all(&self.count.to_le_bytes())?;
        self.w.write_all(&self.count.to_le_bytes())?;
        self.w.write_all(&(self.central.len() as u32).to_le_bytes())?;
        self.w.write_all(&(cd_offset as u32).to_le_bytes())?;
        self.w.write_all(&0u16.to_le_bytes())?;
        self.w.flush()?;
        Ok(())
    }
}

fn rd_u16(buf: &[u8], at: usize) -> Result<u16> {
    let end = at + 2;
    let s = buf.get(at..end).ok_or_else(|| PackError::Format("zip 越界".into()))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn rd_u32(buf: &[u8], at: usize) -> Result<u32> {
    let end = at + 4;
    let s = buf.get(at..end).ok_or_else(|| PackError::Format("zip 越界".into()))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[derive(Clone, Debug)]
struct ZipEntryMeta {
    crc: u32,
    size: u64,
    data_offset: u64,
}

struct ZipIndex {
    file: File,
    entries: BTreeMap<String, ZipEntryMeta>,
    table: [u32; 256],
}

impl ZipIndex {
    fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if len < 22 {
            return Err(PackError::Format("不是 zip：文件太短".into()));
        }
        // 只读末尾最多 65557 字节找 EOCD，不把整包加载到内存
        let tail_start = len.saturating_sub(22 + 0xFFFF);
        file.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; (len - tail_start) as usize];
        file.read_exact(&mut tail)?;

        let mut eocd = None;
        for i in (0..=tail.len() - 22).rev() {
            if rd_u32(&tail, i)? == 0x0605_4b50 {
                eocd = Some(i);
                break;
            }
        }
        let eocd = eocd.ok_or_else(|| PackError::Format("不是 zip：找不到目录尾".into()))?;
        let total = rd_u16(&tail, eocd + 10)? as usize;
        let cd_size = rd_u32(&tail, eocd + 12)? as usize;
        let cd_offset = rd_u32(&tail, eocd + 16)? as u64;
        if cd_offset + cd_size as u64 > len {
            return Err(PackError::Format("中央目录越界".into()));
        }

        file.seek(SeekFrom::Start(cd_offset))?;
        let mut cd = vec![0u8; cd_size];
        file.read_exact(&mut cd)?;

        let mut entries = BTreeMap::new();
        let mut p = 0usize;
        for _ in 0..total {
            if rd_u32(&cd, p)? != 0x0201_4b50 {
                return Err(PackError::Format("中央目录损坏".into()));
            }
            let method = rd_u16(&cd, p + 10)?;
            let crc = rd_u32(&cd, p + 16)?;
            let csize = rd_u32(&cd, p + 20)? as u64;
            let name_len = rd_u16(&cd, p + 28)? as usize;
            let extra_len = rd_u16(&cd, p + 30)? as usize;
            let comment_len = rd_u16(&cd, p + 32)? as usize;
            let local_offset = rd_u32(&cd, p + 42)? as u64;
            let name_start = p + 46;
            let name = String::from_utf8_lossy(
                cd.get(name_start..name_start + name_len)
                    .ok_or_else(|| PackError::Format("zip 名字越界".into()))?,
            )
            .to_string();
            if method != 0 {
                return Err(PackError::Format(format!(
                    "{name} 是压缩条目（method={method}），本实现只读 store"
                )));
            }
            // 读取 30 字节本地头确定实际 data_offset
            file.seek(SeekFrom::Start(local_offset))?;
            let mut lh = [0u8; 30];
            file.read_exact(&mut lh)?;
            if rd_u32(&lh, 0)? != 0x0403_4b50 {
                return Err(PackError::Format(format!("{name} 本地头损坏")));
            }
            let l_name_len = rd_u16(&lh, 26)? as u64;
            let l_extra_len = rd_u16(&lh, 28)? as u64;
            let data_offset = local_offset + 30 + l_name_len + l_extra_len;
            if data_offset + csize > len {
                return Err(PackError::Format(format!("{name} 数据越界")));
            }
            entries.insert(
                name,
                ZipEntryMeta {
                    crc,
                    size: csize,
                    data_offset,
                },
            );
            p = name_start + name_len + extra_len + comment_len;
        }

        Ok(Self {
            file,
            entries,
            table: crc32_table(),
        })
    }

    fn read_entry_bytes(&mut self, name: &str) -> Result<Vec<u8>> {
        let meta = self
            .entries
            .get(name)
            .ok_or_else(|| PackError::Format(format!("缺少 {name}")))?
            .clone();
        self.file.seek(SeekFrom::Start(meta.data_offset))?;
        let mut data = vec![0u8; meta.size as usize];
        self.file.read_exact(&mut data)?;
        let got_crc = crc32_update(&self.table, 0xFFFF_FFFF, &data) ^ 0xFFFF_FFFF;
        if got_crc != meta.crc {
            return Err(PackError::Format(format!("{name} CRC 校验失败")));
        }
        Ok(data)
    }

    fn extract_entry_to_file(&mut self, name: &str, dest: &Path) -> Result<(u64, String)> {
        let meta = self
            .entries
            .get(name)
            .ok_or_else(|| PackError::Format(format!("缺少 {name}")))?
            .clone();
        self.file.seek(SeekFrom::Start(meta.data_offset))?;
        let mut out = BufWriter::with_capacity(64 * 1024, File::create(dest)?);
        let mut remaining = meta.size;
        let mut buf = [0u8; 64 * 1024];
        let mut crc = 0xFFFF_FFFFu32;
        let mut sha = Sha256::new();
        while remaining > 0 {
            let want = (remaining as usize).min(buf.len());
            self.file.read_exact(&mut buf[..want])?;
            let chunk = &buf[..want];
            crc = crc32_update(&self.table, crc, chunk);
            sha.update(chunk);
            out.write_all(chunk)?;
            remaining -= want as u64;
        }
        out.flush()?;
        let got_crc = crc ^ 0xFFFF_FFFF;
        if got_crc != meta.crc {
            return Err(PackError::Format(format!("{name} CRC 校验失败")));
        }
        let sha_hex: String = sha.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok((meta.size, sha_hex))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn seed_db(dir: &Path, root: &str) -> PathBuf {
        let db = dir.join("wanflow.db");
        let conn = crate::db::init(&db).unwrap();
        conn.execute(
            "INSERT INTO sources(kind, label, root_path, created_at) VALUES ('local', '家庭照片', ?1, 0)",
            params![root],
        )
        .unwrap();
        for i in 1..=3 {
            conn.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES (?1, ?2, 'jpg', 'image', 100, 0, ?3, 0, 'exif', 0)",
                params![
                    format!("{root}/2026/photo{i}.jpg"),
                    format!("photo{i}.jpg"),
                    format!("hash{i}")
                ],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO actions(kind, label, created_at) VALUES ('tag', '打标签', 0)", [])
            .unwrap();
        conn.execute("INSERT INTO tags(name, created_at) VALUES ('外婆家', 0)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO tag_ops(action_id, tag_id, media_id, added) VALUES (1, 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO albums(name, created_at) VALUES ('2026 春节', 0)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO album_members(album_id, media_id) VALUES (1, 1)",
            [],
        )
        .unwrap();
        db
    }

    #[test]
    fn pack_then_inspect_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let pack_path = dir.path().join("family.wanpack");

        let out = pack(&db, &pack_path, "9.9.9", false, &PackOptions::default()).unwrap();
        assert_eq!(out.stats.media, 3);
        assert_eq!(out.stats.tags, 1);
        assert_eq!(out.stats.albums, 1);
        assert!(out.pack_bytes > 0);

        let m = inspect(&pack_path).unwrap();
        assert_eq!(m.app_version, "9.9.9");
        assert_eq!(m.stats, out.stats);
        assert_eq!(m.sources.len(), 1);
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].path, DB_NAME);
    }

    #[test]
    fn restore_remaps_roots_and_keeps_tags() {
        let dir = tempfile::tempdir().unwrap();
        let old_root = dir.path().join("photos");
        fs::create_dir_all(&old_root).unwrap();
        let db = seed_db(dir.path(), old_root.to_str().unwrap());
        let pack_path = dir.path().join("family.wanpack");
        pack(&db, &pack_path, "9.9.9", false, &PackOptions::default()).unwrap();

        let new_root = dir.path().join("nas").join("家庭照片");
        fs::create_dir_all(&new_root).unwrap();
        let dest = dir.path().join("restored").join("wanflow.db");
        let remap = vec![Remap {
            from: old_root.to_str().unwrap().to_string(),
            to: new_root.to_str().unwrap().to_string(),
        }];
        let out = restore(&pack_path, &dest, &remap, false, false).unwrap();
        assert_eq!(out.media_rewritten, 3);
        assert_eq!(out.sources_rewritten, 1);
        assert_eq!(out.media_unmapped, 0);

        let conn = crate::db::init(&dest).unwrap();
        let path: String = conn
            .query_row("SELECT path FROM media WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(path.starts_with(new_root.to_str().unwrap()), "{path}");
        let root: String = conn
            .query_row("SELECT root_path FROM sources WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(root, new_root.to_str().unwrap());
        // 标签与精选集随库过来
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM tag_members", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM album_members", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    /// 前端 api.ts 用的是 camelCase，边界结构体必须跟着改
    #[test]
    fn boundary_json_is_camel_case() {
        let plan = PackPlan {
            dest: PathBuf::from("/tmp/a.wanpack"),
            db_bytes: 12,
            stats: PackStats { media: 1, actions: 0, tags: 0, albums: 0, faces: 0 },
            sources: vec![],
            blocked: vec![],
            with_media: true,
            media_count: 2,
            media_bytes: 2048,
            missing_media: 0,
        };
        let json = serde_json::to_string(&plan).unwrap();
        assert!(json.contains("dbBytes"), "{json}");
        assert!(json.contains("withMedia"), "{json}");
        assert!(json.contains("mediaBytes"), "{json}");
        assert!(!json.contains("db_bytes"), "{json}");

        let manifest = Manifest {
            wanpack_version: 1,
            app_version: "1.0".into(),
            schema_version: 1,
            created_at: 0,
            stats: PackStats::default(),
            sources: vec![],
            files: vec![],
            includes_media: true,
            media_bytes: 2048,
            media_entries: vec![],
        };
        let mj = serde_json::to_string(&manifest).unwrap();
        assert!(mj.contains("wanpackVersion"), "{mj}");
        assert!(mj.contains("schemaVersion"), "{mj}");
        assert!(mj.contains("includesMedia"), "{mj}");

        // 入参也按 camelCase 收（前端传 { from, to }）
        let r: Remap = serde_json::from_str(r#"{"from":"/a","to":"/b"}"#).unwrap();
        assert_eq!(r.from, "/a");
    }

    #[test]
    fn remap_respects_directory_boundary() {
        let map = vec![Remap { from: "/a/b".into(), to: "/new".into() }];
        assert_eq!(remap_one("/a/b/x.jpg", &map).as_deref(), Some("/new/x.jpg"));
        assert_eq!(remap_one("/a/bc/x.jpg", &map), None);
        assert_eq!(remap_one("/a/b", &map).as_deref(), Some("/new"));
    }

    #[test]
    fn pack_refuses_dest_inside_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let dest = root.join("backup.wanpack");
        let err = pack(&db, &dest, "9.9.9", false, &PackOptions::default()).unwrap_err();
        assert!(matches!(err, PackError::Unsafe(_)), "{err:?}");
        assert!(!dest.exists());
    }

    #[test]
    fn restore_refuses_existing_dest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let pack_path = dir.path().join("family.wanpack");
        pack(&db, &pack_path, "9.9.9", false, &PackOptions::default()).unwrap();

        let dest = dir.path().join("taken.db");
        fs::write(&dest, b"x").unwrap();
        let err = restore(&pack_path, &dest, &[], false, false).unwrap_err();
        assert!(matches!(err, PackError::Exists(_)));
        assert_eq!(fs::read(&dest).unwrap(), b"x");
    }

    /// 手工用：生成一个真包，方便用系统 unzip 验互通
    /// cargo test dump_sample_pack -- --ignored --nocapture
    #[test]
    #[ignore]
    fn dump_sample_pack_for_manual_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let dest = PathBuf::from("/tmp/wf-sample.wanpack");
        let _ = fs::remove_file(&dest);
        let out = pack(&db, &dest, "9.9.9", false, &PackOptions::default()).unwrap();
        println!("pack={} bytes={}", dest.display(), out.pack_bytes);
    }

    /// 手工用：拿真实库跑一遍打包 + 恢复
    /// WF_LIVE_DB=~/Library/Caches/com.wanflow.app/wanflow.db cargo test live_library_smoke -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_library_smoke() {
        let Some(db) = std::env::var_os("WF_LIVE_DB") else {
            println!("WF_LIVE_DB 未设置，跳过");
            return;
        };
        let db = PathBuf::from(db);
        let dest = PathBuf::from("/tmp/wf-live.wanpack");
        let out = pack(&db, &dest, "live", false, &PackOptions { overwrite: true, with_media: false }).unwrap();
        println!("pack stats={:?} bytes={}", out.stats, out.pack_bytes);

        let m = inspect(&dest).unwrap();
        assert_eq!(m.stats, out.stats);
        let remap: Vec<Remap> = m
            .sources
            .iter()
            .filter_map(|s| s.root.as_ref())
            .map(|r| Remap { from: r.clone(), to: "/tmp/wf-live-root".to_string() })
            .collect();
        let restore_dest = PathBuf::from("/tmp/wf-live-restore/wanflow.db");
        let r = restore(&dest, &restore_dest, &remap, false, true).unwrap();
        println!(
            "restore stats={:?} media_rewritten={} sources_rewritten={} unmapped={}",
            r.stats, r.media_rewritten, r.sources_rewritten, r.media_unmapped
        );
        let conn = crate::db::init(&restore_dest).unwrap();
        let media: i64 = conn.query_row("SELECT COUNT(*) FROM media", [], |x| x.get(0)).unwrap();
        let tags: i64 = conn.query_row("SELECT COUNT(*) FROM tag_members", [], |x| x.get(0)).unwrap();
        println!("restored media={media} tag_members={tags}");
        assert_eq!(media, r.stats.media);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let dest = dir.path().join("preview.wanpack");
        let out = pack(&db, &dest, "9.9.9", true, &PackOptions::default()).unwrap();
        assert_eq!(out.pack_bytes, 0);
        assert!(!dest.exists());
    }

    fn seed_media(path: &Path, n: usize) {
        let c = crate::db::init(path).unwrap();
        for i in 0..n {
            c.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES (?1, ?2, 'jpg', 'image', 1, 0, ?3, 0, 'exif', 0)",
                params![
                    format!("{}/p{i}.jpg", path.display()),
                    format!("p{i}.jpg"),
                    format!("h{i}")
                ],
            )
            .unwrap();
        }
    }

    #[test]
    fn pending_swap_replaces_live_and_keeps_backup() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("wanflow.db");
        seed_media(&live, 1);
        // 旧库残留的 WAL 不应该被新库继承
        fs::write(dir.path().join("wanflow.db-wal"), b"stale").unwrap();

        let pending = dir.path().join(PENDING_NAME);
        seed_media(&pending, 3);

        let report = apply_pending_swap(dir.path()).unwrap().unwrap();
        assert_eq!(report.media, 3);
        assert!(PathBuf::from(&report.backup).exists());
        assert!(!dir.path().join("wanflow.db-wal").exists());
        assert!(!pending.exists());

        let conn = Connection::open(&live).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 3);

        let backup = Connection::open(&report.backup).unwrap();
        let m: i64 = backup
            .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(m, 1);

        // 标记只给界面看一次
        assert!(take_swap_report(dir.path()).is_some());
        assert!(take_swap_report(dir.path()).is_none());
    }

    #[test]
    fn pending_swap_rejects_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("wanflow.db");
        seed_media(&live, 1);
        fs::write(dir.path().join(PENDING_NAME), b"not a sqlite file").unwrap();

        let err = apply_pending_swap(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::Format(_)), "{err:?}");

        // 原库没被动过
        let conn = Connection::open(&live).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert!(dir.path().join("wanflow.db.pending.rejected").exists());
    }

    #[test]
    fn restore_to_pending_then_swap_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let pack_path = dir.path().join("family.wanpack");
        pack(&db, &pack_path, "9.9.9", false, &PackOptions::default()).unwrap();

        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let out = restore_to_pending(&pack_path, &cache, &[], false).unwrap();
        assert_eq!(out.stats.media, 3);
        let pending = cache.join(PENDING_NAME);
        assert!(pending.exists());
        // 恢复产物必须是自包含单文件
        assert!(!cache.join("wanflow.db.pending-wal").exists());

        let report = apply_pending_swap(&cache).unwrap().unwrap();
        assert_eq!(report.media, 3);
        assert!(!pending.exists());
    }
    /// 重新打包失败时，旧包必须还在（以前是先把旧包删了再写）。
    #[test]
    fn failed_repack_keeps_old_package() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let db = seed_db(dir.path(), root.to_str().unwrap());
        let dest = dir.path().join("family.wanpack");

        pack(&db, &dest, "9.9.9", false, &PackOptions { overwrite: true, with_media: false }).unwrap();
        let before = fs::read(&dest).unwrap();
        assert!(!before.is_empty());

        // 把源库弄坏：新包一定打不出来
        fs::write(&db, b"this is not a sqlite database").unwrap();
        let err = pack(&db, &dest, "9.9.9", false, &PackOptions { overwrite: true, with_media: false });
        assert!(err.is_err(), "坏库还能打包成功？");

        assert!(dest.exists(), "旧包被删了");
        assert_eq!(fs::read(&dest).unwrap(), before, "旧包内容被破坏了");
    }

    /// 换库时旧库的 WAL 要跟着备份走：里面的提交不能丢。
    #[test]
    fn swap_backup_keeps_wal_and_recent_commits() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let live = cache.join("wanflow.db");

        // 先在临时目录造一个 WAL 里有未 checkpoint 提交的库，再整组复制到 cache。
        // Windows 上打开中的文件不能被 rename / 替换，所以不能在 cache 里留着活动连接；
        // 复制后关闭源连接（只会 checkpoint 源文件），cache 里的副本保持 WAL 原样。
        let src_live = dir.path().join("src-live.db");
        {
            let c = crate::db::init(&src_live).unwrap();
            c.execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
            c.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES ('/x/wal_only.jpg', 'wal_only.jpg', 'jpg', 'image', 1, 0, 'h_wal', 0, 'exif', 0)",
                [],
            )
            .unwrap();
            fs::copy(&src_live, &live).unwrap();
            let src_wal = PathBuf::from(format!("{}-wal", src_live.display()));
            assert!(src_wal.exists(), "前提：WAL 应存在");
            fs::copy(&src_wal, cache.join("wanflow.db-wal")).unwrap();
            let src_shm = PathBuf::from(format!("{}-shm", src_live.display()));
            if src_shm.exists() {
                fs::copy(&src_shm, cache.join("wanflow.db-shm")).unwrap();
            }
        }
        assert!(cache.join("wanflow.db-wal").exists(), "前提：WAL 应存在");

        // 造一个待替换库
        let root = dir.path().join("photos");
        fs::create_dir_all(&root).unwrap();
        let src = dir.path().join("src.db");
        {
            let c = crate::db::init(&src).unwrap();
            c.execute(
                "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                                   base_time, time_source, scanned_at)
                 VALUES ('/y/new.jpg', 'new.jpg', 'jpg', 'image', 1, 0, 'h_new', 0, 'exif', 0)",
                [],
            )
            .unwrap();
        }
        fs::copy(&src, cache.join(PENDING_NAME)).unwrap();

        let report = apply_pending_swap(&cache).unwrap().unwrap();
        let backup = PathBuf::from(&report.backup);

        // 旧库连同 WAL 都在，且打开备份能看到只存在于 WAL 的那条
        assert!(backup.exists(), "备份缺失");
        assert!(
            PathBuf::from(format!("{}-wal", backup.display())).exists(),
            "备份缺少 -wal，最近的提交会丢"
        );
        let bconn = Connection::open_with_flags(
            &backup,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .unwrap();
        let n: i64 = bconn
            .query_row("SELECT COUNT(*) FROM media WHERE filename='wal_only.jpg'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "备份里丢了 WAL 中的提交");
    }

    #[test]
    fn prune_keeps_newest_backups_only() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        for i in 1..=5 {
            fs::write(cache.join(format!("wanflow.db.bak-{i:04}")), b"x").unwrap();
        }
        // 不相干文件不能被误删
        fs::write(cache.join("wanflow.db"), b"live").unwrap();
        fs::write(cache.join("notes.txt"), b"keep me").unwrap();

        let removed = prune_backups(cache, 3);
        assert_eq!(removed, 2);
        for i in 1..=2 {
            assert!(!cache.join(format!("wanflow.db.bak-{i:04}")).exists(), "旧备份 {i} 应被删");
        }
        for i in 3..=5 {
            assert!(cache.join(format!("wanflow.db.bak-{i:04}")).exists(), "新备份 {i} 应保留");
        }
        assert!(cache.join("wanflow.db").exists());
        assert!(cache.join("notes.txt").exists());
    }

    #[test]
    fn pack_with_media_roundtrip_and_dry_run_restore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(root.join("2026")).unwrap();
        let p1 = root.join("2026/photo1.jpg");
        let p2 = root.join("2026/photo2.jpg");
        // photo3 故意缺失，验证打包跳过缺失文件不崩
        fs::write(&p1, b"fake-jpeg-bytes-one-1234567890").unwrap();
        fs::write(&p2, b"fake-jpeg-bytes-two-abcdefghij").unwrap();

        let db = seed_db(dir.path(), root.to_str().unwrap());
        let pack_path = dir.path().join("with-media.wanpack");

        let plan = plan_with_options(&db, &pack_path, true).unwrap();
        assert!(plan.with_media);
        assert_eq!(plan.media_count, 2);
        assert_eq!(plan.missing_media, 1);
        assert_eq!(plan.media_bytes, 60);

        let out = pack(
            &db,
            &pack_path,
            "0.2.8",
            false,
            &PackOptions {
                overwrite: false,
                with_media: true,
            },
        )
        .unwrap();
        assert!(out.with_media);
        assert_eq!(out.media_packed, 2);
        assert_eq!(out.media_skipped, 1);
        assert_eq!(out.media_bytes, 60);

        // 原图未动一个字节
        assert_eq!(fs::read(&p1).unwrap(), b"fake-jpeg-bytes-one-1234567890");
        assert_eq!(fs::read(&p2).unwrap(), b"fake-jpeg-bytes-two-abcdefghij");

        let manifest = inspect(&pack_path).unwrap();
        assert!(manifest.includes_media);
        assert_eq!(manifest.media_entries.len(), 2);
        assert_eq!(manifest.media_bytes, 60);

        // 恢复 dry-run：不落盘但返回准确预测
        let dest_db = dir.path().join("out/restored.db");
        let media_out = dir.path().join("out/extracted");
        let dry = restore_with_media_progress(
            &pack_path,
            &dest_db,
            &[],
            Some(&media_out),
            true,
            false,
            &|_| {},
        )
        .unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.media_extracted, 2);
        assert_eq!(dry.media_extract_bytes, 60);
        assert_eq!(dry.media_rewritten, 2);
        assert_eq!(dry.media_unmapped, 1);
        assert!(!dest_db.exists());
        assert!(!media_out.exists());

        // 真正恢复：流式解包 + 校验 sha256 + 数据库路径重写
        let real = restore_with_media_progress(
            &pack_path,
            &dest_db,
            &[],
            Some(&media_out),
            false,
            false,
            &|_| {},
        )
        .unwrap();
        assert!(!real.dry_run);
        assert_eq!(real.media_extracted, 2);
        assert_eq!(real.media_extract_bytes, 60);
        assert_eq!(real.media_rewritten, 2);
        assert_eq!(real.media_unmapped, 1);

        let conn = crate::db::init(&dest_db).unwrap();
        let restored_p1: String = conn
            .query_row("SELECT path FROM media WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(restored_p1.starts_with(media_out.to_str().unwrap()), "{restored_p1}");
        assert_eq!(fs::read(&restored_p1).unwrap(), b"fake-jpeg-bytes-one-1234567890");
    }
}

// ── 替换在用库（启动时生效）─────────────────────────────────
// 恢复不能直接覆盖正在打开的库：先把新库写成「cache/wanflow.db.pending」，
// 下次启动在 db::init 之前完成交换，旧库先备份成 wanflow.db.bak-<ts>。

pub const PENDING_NAME: &str = "wanflow.db.pending";
pub const SWAPPED_MARKER: &str = "wanflow.db.swapped";
pub const BACKUP_PREFIX: &str = "wanflow.db.bak-";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwapReport {
    pub at: i64,
    pub backup: String,
    pub media: i64,
    pub tags: i64,
}

/// 启动时调用：有 pending 就换库。返回 None 表示没有待换的库。
pub fn apply_pending_swap(cache: &Path) -> Result<Option<SwapReport>> {
    let pending = cache.join(PENDING_NAME);
    if !pending.exists() {
        return Ok(None);
    }
    let live = cache.join("wanflow.db");

    // 先验完整性，坏包不能碰现有库
    if let Err(e) = integrity_ok(&pending) {
        let rejected = cache.join("wanflow.db.pending.rejected");
        let _ = fs::rename(&pending, &rejected);
        return Err(PackError::Format(format!(
            "待替换的库不可用，已隔离到 {}：{e}",
            rejected.display()
        )));
    }

    let ts = chrono::Utc::now().timestamp();
    let backup = cache.join(format!("wanflow.db.bak-{ts}"));
    if live.exists() {
        fs::rename(&live, &backup)?;
        // 旧库的 WAL 里可能还有尚未 checkpoint 的提交（标签、决策）。
        // 以前直接删掉 = 备份缺最近的数据；现在连同 WAL/SHM 一起改名到备份旁边，
        // 备份仍是自洽的 SQLite 库（打开 <backup> 时会自动回放 <backup>-wal）。
        for suffix in ["-wal", "-shm"] {
            let from = cache.join(format!("wanflow.db{suffix}"));
            if from.exists() {
                let to = PathBuf::from(format!("{}{suffix}", backup.display()));
                fs::rename(&from, &to)?;
            }
        }
        // 新库不能继承旧库的 WAL/SHM：上面已经把它们移走，这里只做兜底清理
        let _ = fs::remove_file(cache.join("wanflow.db-wal"));
        let _ = fs::remove_file(cache.join("wanflow.db-shm"));
    }
    fs::rename(&pending, &live)?;

    // 打开一次，把表结构升级到当前版本，并落一条结果标记给界面显示
    let conn = crate::db::init(&live)?;
    let (media, tags) = (count(&conn, "media")?, count(&conn, "tags")?);
    let report = SwapReport {
        at: ts,
        backup: backup.to_string_lossy().to_string(),
        media,
        tags,
    };
    let marker = cache.join(SWAPPED_MARKER);
    let _ = fs::write(&marker, serde_json::to_vec_pretty(&report)?);
    Ok(Some(report))
}

fn integrity_ok(path: &Path) -> Result<()> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )?;
    let verdict: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(PackError::Format(verdict));
    }
    // 顺带确认是 WanFlow 的库，不是随便一个 sqlite
    conn.query_row("SELECT COUNT(*) FROM media", [], |r| r.get::<_, i64>(0))?;
    Ok(())
}

/// 读出并清掉「上次启动换过库」的标记（界面提示一次）
pub fn take_swap_report(cache: &Path) -> Option<SwapReport> {
    let marker = cache.join(SWAPPED_MARKER);
    let raw = fs::read(&marker).ok()?;
    let _ = fs::remove_file(&marker);
    serde_json::from_slice(&raw).ok()
}

/// 恢复成「待替换」：写 pending，重启后由 apply_pending_swap 接手
pub fn restore_to_pending(
    pack_path: &Path,
    cache: &Path,
    remap: &[Remap],
    dry_run: bool,
) -> Result<RestoreOutcome> {
    restore_to_pending_with_progress(pack_path, cache, remap, dry_run, &|_| {})
}

pub fn restore_to_pending_with_progress(
    pack_path: &Path,
    cache: &Path,
    remap: &[Remap],
    dry_run: bool,
    progress: &dyn Fn(&str),
) -> Result<RestoreOutcome> {
    restore_to_pending_with_media_progress(pack_path, cache, remap, None, dry_run, progress)
}

pub fn restore_to_pending_with_media_progress(
    pack_path: &Path,
    cache: &Path,
    remap: &[Remap],
    media_dest: Option<&Path>,
    dry_run: bool,
    progress: &dyn Fn(&str),
) -> Result<RestoreOutcome> {
    progress("正在校验整库包");
    let pending = cache.join(PENDING_NAME);
    // dry_run 不动 pending；真正写入时才覆盖上次未换成的残留
    if !dry_run && pending.exists() {
        let _ = fs::remove_file(&pending);
    }
    restore_with_media_progress(pack_path, &pending, remap, media_dest, dry_run, true, progress)
}

/// 旧库备份会随着每次换库累积（每份可能几十上百 MB）。只保留最近 `keep` 份。
/// 只删自己命名出来的 `wanflow.db.bak-<ts>` 及其 -wal/-shm，别的一律不碰。
pub fn prune_backups(cache: &Path, keep: usize) -> usize {
    let Ok(rd) = fs::read_dir(cache) else {
        return 0;
    };
    let mut backups: Vec<PathBuf> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(BACKUP_PREFIX) && !name.ends_with("-wal") && !name.ends_with("-shm") {
            backups.push(entry.path());
        }
    }
    // 文件名里的时间戳是定长数字，字典序即时间序
    backups.sort();
    if backups.len() <= keep {
        return 0;
    }
    let mut removed = 0;
    for old in &backups[..backups.len() - keep] {
        for suffix in ["", "-wal", "-shm"] {
            let p = if suffix.is_empty() {
                old.clone()
            } else {
                PathBuf::from(format!("{}{suffix}", old.display()))
            };
            if p.exists() && fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    removed

}