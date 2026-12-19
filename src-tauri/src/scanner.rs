//! 文件夹扫描：遍历 → SHA256 → 增量跳过 → pHash/缩略图 → 时间恢复 → 入库 → 重复分组。
//! 全程只读原文件；一切结果写旁车库。

use crate::{asset, db, meta, phash, thumbs, timefix};
use rayon::prelude::*;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const IMG_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff", "heic", "heif", "avif", "jxl",
];
pub const VID_EXTS: &[&str] = &["mp4", "mov", "m4v", "avi", "mkv", "3gp", "mts", "wmv"];

const PHASH_GROUP_THRESHOLD: u32 = 6;
const PHASH_PAIRWISE_CAP: usize = 40_000;

pub struct FileRow {
    pub path: PathBuf,
    pub filename: String,
    pub ext: String,
    pub is_video: bool,
    pub size: i64,
    pub mtime: i64,
    /// 来源系统自带的权威拍摄时间（如 osxphotos 的 date），EXIF 优先级之上
    pub time_hint: Option<i64>,
    /// 来源内的稳定定位符（本地路径 / photos_uuid / dav_path）
    pub locator: String,
    pub locator_kind: String,
    pub etag: Option<String>,
    pub batch_id: Option<i64>,
    pub device_id: Option<i64>,
    pub metadata: meta::ExifMeta,
    pub meta_json: String,
}

struct MediaInsert {
    path: String,
    filename: String,
    ext: String,
    kind: &'static str,
    size: i64,
    mtime: i64,
    hash: String,
    phash: String,
    base_time: i64,
    time_source: String,
    time_confidence: i64,
    width: Option<i64>,
    height: Option<i64>,
    thumb: Option<String>,
    preview: Option<String>,
    source_id: Option<i64>,
    locator: String,
    locator_kind: String,
    etag: Option<String>,
    batch_id: Option<i64>,
    device_id: Option<i64>,
    meta_json: String,
    camera_make: Option<String>,
    camera_model: Option<String>,
    software: Option<String>,
    exif_offset_min: Option<i64>,
    gps_lat: Option<f64>,
    gps_lon: Option<f64>,
}

#[derive(Clone)]
struct CachedAnalysis {
    phash: String,
    width: Option<i64>,
    height: Option<i64>,
    thumb: Option<String>,
    preview: Option<String>,
}

enum Outcome {
    Unchanged,
    Done(Box<MediaInsert>),
    Skipped(#[allow(dead_code)] String),
}

#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    unchanged: usize,
    inserted_or_updated: usize,
    skipped: usize,
    failed: usize,
}

pub fn scan_core(
    root: &Path,
    conn: &mut Connection,
    thumb_dir: &Path,
    progress: &dyn Fn(usize, usize, &str),
    should_stop: &dyn Fn() -> bool,
    source_id: Option<i64>,
) -> crate::state::ScanSummary {
    let _ = std::fs::create_dir_all(thumb_dir);

    // 1. 遍历收集
    progress(0, 0, "正在遍历文件夹");
    let files: Vec<FileRow> = collect_files(root);
    ingest_rows(conn, files, thumb_dir, progress, should_stop, source_id)
}

/// 导入明确的文件列表（照片图库引用式导入等），不走文件夹遍历。
pub fn ingest_paths(
    conn: &mut Connection,
    files: Vec<FileRow>,
    thumb_dir: &Path,
    progress: &dyn Fn(usize, usize, &str),
    should_stop: &dyn Fn() -> bool,
    source_id: Option<i64>,
) -> crate::state::ScanSummary {
    let _ = std::fs::create_dir_all(thumb_dir);
    ingest_rows(conn, files, thumb_dir, progress, should_stop, source_id)
}

/// 从 FileRow 构造（供图库导入等外部来源使用）
pub fn file_row(path: PathBuf) -> Option<FileRow> {
    let meta = std::fs::metadata(&path).ok()?;
    let ext = path.extension()?.to_str()?.to_lowercase();
    let is_video = VID_EXTS.contains(&ext.as_str());
    if !is_video && !IMG_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let filename = path.file_name()?.to_string_lossy().into_owned();
    let locator = path.to_string_lossy().into_owned();
    Some(FileRow {
        path,
        filename,
        ext,
        is_video,
        size: meta.len() as i64,
        mtime: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
        time_hint: None,
        locator,
        locator_kind: "path".into(),
        etag: None,
        batch_id: None,
        device_id: None,
        metadata: meta::ExifMeta::default(),
        meta_json: "{}".into(),
    })
}

pub fn ingest_rows(
    conn: &mut Connection,
    files: Vec<FileRow>,
    thumb_dir: &Path,
    progress: &dyn Fn(usize, usize, &str),
    should_stop: &dyn Fn() -> bool,
    source_id: Option<i64>,
) -> crate::state::ScanSummary {
    let total = files.len();
    progress(0, total, &format!("共 {total} 个媒体文件"));

    // 2. 已知索引：路径→(size,mtime) 用于增量；hash→分析缓存 用于跨文件复用
    let mut known_paths: HashMap<String, (i64, i64)> = HashMap::new();
    let mut known_hash: HashMap<String, CachedAnalysis> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT path, size_bytes, mtime, content_hash, phash, width, height, thumb, preview FROM media")
            .expect("查询 media 失败");
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?),
                    r.get::<_, String>(3)?,
                    CachedAnalysis {
                        phash: r.get(4)?,
                        width: r.get(5)?,
                        height: r.get(6)?,
                        thumb: r.get(7)?,
                        preview: r.get(8)?,
                    },
                ))
            })
            .expect("读取 media 失败");
        for row in rows.flatten() {
            known_paths.insert(row.0, row.1);
            known_hash.insert(row.2, row.3);
        }
    }

    // 3. 分块并行处理 + 顺序入库
    //    每块 64 张、每块一个事务：用户点「停止」时块边界退出，已入库的部分是完整一致的。
    let mut counts = Counts::default();
    let mut cancelled = false;
    for chunk in files.chunks(64) {
        let results: Vec<Outcome> = chunk
            .par_iter()
            .map(|f| process_file(f, &known_paths, &known_hash, thumb_dir, source_id))
            .collect();

        let tx = conn.transaction().expect("开启事务失败");
        let default_device = crate::migrations::default_device_id(&tx).ok();
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash, phash,
                        base_time, time_source, time_confidence, width, height, thumb, preview, scanned_at,
                        source_id, batch_id, device_id, camera_make, camera_model, software,
                        exif_offset_min, gps_lat, gps_lon)
                    VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25)
                    ON CONFLICT(path) DO UPDATE SET
                        filename=excluded.filename, ext=excluded.ext, kind=excluded.kind,
                        size_bytes=excluded.size_bytes, mtime=excluded.mtime,
                        content_hash=excluded.content_hash, phash=excluded.phash,
                        base_time=excluded.base_time, time_source=excluded.time_source,
                        time_confidence=excluded.time_confidence, width=excluded.width,
                        height=excluded.height, thumb=excluded.thumb, preview=excluded.preview,
                        scanned_at=excluded.scanned_at,
                        source_id=COALESCE(excluded.source_id, media.source_id),
                        batch_id=excluded.batch_id,
                        device_id=COALESCE(excluded.device_id, media.device_id),
                        camera_make=excluded.camera_make, camera_model=excluded.camera_model,
                        software=excluded.software, exif_offset_min=excluded.exif_offset_min,
                        gps_lat=excluded.gps_lat, gps_lon=excluded.gps_lon
                    RETURNING id",
                )
                .expect("准备 upsert 失败");
            for out in &results {
                match out {
                    Outcome::Unchanged => counts.unchanged += 1,
                    Outcome::Skipped(_) => counts.skipped += 1,
                    Outcome::Done(m) => {
                        let device_id = m.device_id.or(default_device);
                        let media_id: rusqlite::Result<i64> = stmt.query_row(
                            rusqlite::params![
                                m.path,
                                m.filename,
                                m.ext,
                                m.kind,
                                m.size,
                                m.mtime,
                                m.hash,
                                m.phash,
                                m.base_time,
                                m.time_source,
                                m.time_confidence,
                                m.width,
                                m.height,
                                m.thumb,
                                m.preview,
                                db::now_secs(),
                                m.source_id,
                                m.batch_id,
                                device_id,
                                m.camera_make,
                                m.camera_model,
                                m.software,
                                m.exif_offset_min,
                                m.gps_lat,
                                m.gps_lon,
                            ],
                            |r| r.get(0),
                        );
                        let Ok(media_id) = media_id else {
                            counts.failed += 1;
                            continue;
                        };
                        let asset_id = match asset::upsert_asset(&tx, &m.hash, m.kind, &m.phash) {
                            Ok(id) => id,
                            Err(e) => {
                                eprintln!("[asset] upsert 失败: {e}");
                                counts.failed += 1;
                                continue;
                            }
                        };
                        if let Err(e) = tx.execute(
                            "UPDATE media SET asset_id = ?1 WHERE id = ?2",
                            rusqlite::params![asset_id, media_id],
                        ) {
                            eprintln!("[asset] 回填 media.asset_id 失败: {e}");
                            counts.failed += 1;
                            continue;
                        }
                        let carrier = asset::CarrierInput {
                            asset_id,
                            source_id: m.source_id,
                            media_id,
                            locator: &m.locator,
                            locator_kind: &m.locator_kind,
                            cached_path: &m.path,
                            size_bytes: m.size,
                            mtime: Some(m.mtime),
                            etag: m.etag.as_deref(),
                            availability: "local",
                            device_id,
                            batch_id: m.batch_id,
                            meta_json: &m.meta_json,
                        };
                        if let Err(e) = asset::upsert_carrier(&tx, &carrier) {
                            eprintln!("[asset] upsert carrier 失败: {e}");
                            counts.failed += 1;
                            continue;
                        }
                        counts.inserted_or_updated += 1;
                    }
                }
            }
        }
        tx.commit().expect("提交事务失败");

        if let Some(last) = chunk.last() {
            progress(counts.total_seen(), total, &last.filename);
        }
        // 块边界检查取消：已提交的块是完整一致的，停下来不会留下半个事务
        if should_stop() {
            cancelled = true;
            break;
        }
    }

    // 4. 重复分组（取消时跳过：分组要全表重算，用户要的是尽快停下来）
    let dup_groups = if cancelled {
        None
    } else {
        progress(0, 0, "正在分组相似照片");
        Some(rebuild_dup_groups(conn))
    };

    // 4.5 清理孤立缩略图（被引用的不动，24 小时内的不动）
    if !cancelled {
        let removed = crate::thumbs::gc_unreferenced(conn, thumb_dir, 86_400);
        if removed > 0 {
            eprintln!("[thumbs] 清理孤立缩略图 {removed} 个");
        }
    }

    // 5. 库级统计
    let (images, videos) = {
        let mut stmt = conn
            .prepare("SELECT COALESCE(SUM(kind='image'),0), COALESCE(SUM(kind='video'),0) FROM media")
            .unwrap();
        stmt.query_row([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .unwrap_or((0, 0))
    };

    crate::state::ScanSummary {
        inserted: counts.inserted_or_updated,
        updated: 0,
        unchanged: counts.unchanged,
        skipped: counts.skipped,
        failed: counts.failed,
        images: images as usize,
        videos: videos as usize,
        dup_groups,
        cancelled,
    }
}

impl Counts {
    fn total_seen(&self) -> usize {
        self.unchanged + self.inserted_or_updated + self.skipped + self.failed
    }
}

fn collect_files(root: &Path) -> Vec<FileRow> {
    WalkDir::new(root)
        .follow_links(false)
        .min_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            let is_video = VID_EXTS.contains(&ext.as_str());
            if !is_video && !IMG_EXTS.contains(&ext.as_str()) {
                return None;
            }
            let meta = e.metadata().ok()?;
            let filename = p.file_name()?.to_string_lossy().into_owned();
            Some(FileRow {
                path: p.to_path_buf(),
                filename,
                ext,
                is_video,
                size: meta.len() as i64,
                mtime: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0),
                time_hint: None,
                locator: p.to_string_lossy().into_owned(),
                locator_kind: "path".into(),
                etag: None,
                batch_id: None,
                device_id: None,
                metadata: meta::ExifMeta::default(),
                meta_json: "{}".into(),
            })
        })
        .collect()
}

fn process_file(
    f: &FileRow,
    known_paths: &HashMap<String, (i64, i64)>,
    known_hash: &HashMap<String, CachedAnalysis>,
    thumb_dir: &Path,
    source_id: Option<i64>,
) -> Outcome {
    let path_str = f.path.to_string_lossy().into_owned();
    if known_paths.get(&path_str) == Some(&(f.size, f.mtime)) {
        return Outcome::Unchanged;
    }
    let Some(hash) = sha256_file(&f.path) else {
        return Outcome::Skipped(path_str);
    };
    let locator = if f.locator.is_empty() { path_str.clone() } else { f.locator.clone() };
    let mut exif = if f.is_video {
        meta::ExifMeta::default()
    } else {
        meta::extract(&f.path)
    };
    exif.overlay(&f.metadata);
    let t = match f.time_hint {
        Some(secs) => timefix::TimeFound { secs, source: "图库记录时间", confidence: 3 },
        None => timefix::recover(&f.path, &f.filename, f.is_video, f.mtime),
    };

    let (ph, w, h, thumb, preview) = if f.is_video {
        (String::new(), None, None, None, None)
    } else if let Some(cached) = known_hash.get(&hash) {
        (
            cached.phash.clone(),
            cached.width,
            cached.height,
            cached.thumb.clone(),
            cached.preview.clone(),
        )
    } else {
        match thumbs::analyze(&f.path, thumb_dir, &hash) {
            Some(a) => (
                a.phash,
                Some(a.width as i64),
                Some(a.height as i64),
                a.thumb,
                a.preview,
            ),
            None => (String::new(), None, None, None, None), // HEIC 等暂不可解码
        }
    };

    Outcome::Done(Box::new(MediaInsert {
        path: path_str,
        filename: f.filename.clone(),
        ext: f.ext.clone(),
        kind: if f.is_video { "video" } else { "image" },
        size: f.size,
        mtime: f.mtime,
        hash,
        phash: ph,
        base_time: t.secs,
        time_source: t.source.to_string(),
        time_confidence: t.confidence as i64,
        width: w,
        height: h,
        thumb,
        preview,
        source_id,
        locator,
        locator_kind: if f.locator_kind.is_empty() { "path".into() } else { f.locator_kind.clone() },
        etag: f.etag.clone(),
        batch_id: f.batch_id,
        device_id: f.device_id,
        meta_json: if f.meta_json.is_empty() { "{}".into() } else { f.meta_json.clone() },
        camera_make: exif.camera_make,
        camera_model: exif.camera_model,
        software: exif.software,
        exif_offset_min: exif.exif_offset_min,
        gps_lat: exif.gps_lat,
        gps_lon: exif.gps_lon,
    }))
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut f = BufReader::new(std::fs::File::open(path).ok()?);
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher).ok()?;
    Some(format!("{:x}", hasher.finalize()))
}

/// 重复分组：精确 hash + pHash 汉明距离，并查集合并。
/// 返回组数（≥2 成员的组）。
fn rebuild_dup_groups(conn: &mut Connection) -> usize {
    let rows: Vec<(i64, String, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, content_hash, phash FROM media ORDER BY id")
            .unwrap();
        let r = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        r.flatten().collect()
    };

    let mut uf = UnionFind::new(rows.len());
    let mut by_hash: HashMap<&str, usize> = HashMap::new();
    for (i, (_, hash, _)) in rows.iter().enumerate() {
        if let Some(&j) = by_hash.get(hash.as_str()) {
            uf.union(i, j);
        } else {
            by_hash.insert(hash.as_str(), i);
        }
    }

    // pHash 近似对（有上限保护，超限仅精确分组）
    let hashed: Vec<(usize, u64)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, (_, _, ph))| phash::from_hex(ph).map(|v| (i, v)))
        .collect();
    if hashed.len() <= PHASH_PAIRWISE_CAP {
        let n = hashed.len();
        let idx: Vec<usize> = hashed.iter().map(|(i, _)| *i).collect();
        let vals: Vec<u64> = hashed.iter().map(|(_, v)| *v).collect();
        let (idx_ref, vals_ref) = (&idx, &vals);
        let pairs: Vec<(usize, usize)> = (0..n)
            .into_par_iter()
            .flat_map_iter(|i| {
                (i + 1..n)
                    .filter(move |&j| phash::hamming(vals_ref[i], vals_ref[j]) <= PHASH_GROUP_THRESHOLD)
                    .map(move |j| (idx_ref[i], idx_ref[j]))
            })
            .collect();
        for (a, b) in pairs {
            uf.union(a, b);
        }
    }

    // 组代表 = 组内最小 media id
    let mut group_rep: HashMap<usize, i64> = HashMap::new();
    for i in 0..rows.len() {
        let root = uf.find(i);
        let id = rows[i].0;
        group_rep
            .entry(root)
            .and_modify(|m| *m = (*m).min(id))
            .or_insert(id);
    }
    let mut group_sizes: HashMap<usize, usize> = HashMap::new();
    for i in 0..rows.len() {
        *group_sizes.entry(uf.find(i)).or_insert(0) += 1;
    }

    conn.execute("UPDATE media SET dup_group = NULL", []).unwrap();
    {
        let tx = conn.transaction().unwrap();
        {
            let mut stmt = tx
                .prepare("UPDATE media SET dup_group = ?1 WHERE id = ?2")
                .unwrap();
            for i in 0..rows.len() {
                let root = uf.find(i);
                if group_sizes[&root] > 1 {
                    stmt.execute(rusqlite::params![group_rep[&root], rows[i].0]).unwrap();
                }
            }
        }
        tx.commit().unwrap();
    }
    group_sizes.values().filter(|&&s| s > 1).count()
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self { parent: (0..n).collect() }
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[rb.max(ra)] = rb.min(ra);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn write_gradient(path: &Path, seed: u8, size: u32) {
        let (f1, f2, f3) = (0.6 + seed as f32 * 0.11, 0.35 + seed as f32 * 0.05, 0.22);
        let mut img = RgbImage::new(size, size);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let (x, y) = (x as f32 / size as f32, y as f32 / size as f32);
            let v = (x * f1 * 6.28).sin() * 0.45
                + (y * f2 * 6.28).sin() * 0.30
                + ((x + y) * f3 * 6.28).sin() * 0.25;
            let b = ((v + 1.0) * 127.5) as u8;
            *p = Rgb([b, 255 - b, (b / 2).wrapping_add(seed.wrapping_mul(30))]);
        }
        image::DynamicImage::ImageRgb8(img).save(path).unwrap();
    }

    #[test]
    fn scan_dedup_and_time_recovery() {
        let dir = tempfile::tempdir().unwrap();
        // 缩略图与数据库放扫描目录外，避免被当成新照片扫进来
        let root = dir.path().join("media");
        std::fs::create_dir_all(&root).unwrap();
        let tdir = dir.path().join("thumbs");

        // 1: 有文件名时间的原图；2: 与 1 完全相同的内容（跨文件夹精确重复）；3: 与 1 同构图同尺寸但 PNG 无损编码（近似重复：微信压缩图 vs 原图）
        write_gradient(&root.join("IMG_20231005_080000.jpg"), 7, 300);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        write_gradient(&root.join("sub").join("mmexport1696491234567.jpg"), 7, 300);
        write_gradient(&root.join("near.png"), 7, 300);
        write_gradient(&root.join("unique.png"), 200, 260);

        let db_path = dir.path().join("t.db");
        let mut conn = db::init(&db_path).unwrap();
        let summary = scan_core(&root, &mut conn, &tdir, &|_, _, _| {}, &|| false, None);

        assert_eq!(summary.inserted, 4);
        assert_eq!(summary.skipped, 0);
        assert_eq!(summary.images, 4);

        // 时间恢复：IMG_20231005_080000 → 2023-10-05 08:00:00 UTC
        let t: i64 = conn
            .query_row(
                "SELECT base_time FROM media WHERE filename='IMG_20231005_080000.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(t, 1696492800);
        // 微信文件名恢复
        let (t2, conf): (i64, i64) = conn
            .query_row(
                "SELECT base_time, time_confidence FROM media WHERE filename LIKE 'mmexport%'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(t2, 1696491234);
        assert_eq!(conf, 1);

        // 去重：前 3 张（1 精确重复 + 1 近似重复）同一组，unique 单独
        let grouped: i64 = conn
            .query_row("SELECT COUNT(*) FROM media WHERE dup_group IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(grouped, 3);
        assert_eq!(summary.dup_groups, Some(1));

        // 缩略图已生成
        let thumbs = std::fs::read_dir(&tdir).unwrap().count();
        assert!(thumbs >= 3);
    }

    #[test]
    fn incremental_rescan_skips_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        std::fs::create_dir_all(&root).unwrap();
        write_gradient(&root.join("a.jpg"), 1, 120);
        let mut conn = db::init(&dir.path().join("t.db")).unwrap();
        let th = dir.path().join("th");
        let s1 = scan_core(&root, &mut conn, &th, &|_, _, _| {}, &|| false, None);
        assert_eq!(s1.inserted, 1);
        let s2 = scan_core(&root, &mut conn, &th, &|_, _, _| {}, &|| false, None);
        assert_eq!(s2.inserted, 0);
        assert_eq!(s2.unchanged, 1);
    }

    /// 用户点「停止」时：只在块边界停，已提交的块必须完整保留，
    /// 且不能再去做全表分组（那正是用户想逃离的耗时步骤）。
    #[test]
    fn cancel_stops_between_chunks_and_keeps_committed_work() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        std::fs::create_dir_all(&root).unwrap();
        // 超过一个块（64 张），才能证明「停在第 1 块之后」
        for i in 0..130u32 {
            write_gradient(&root.join(format!("p{i:03}.jpg")), (i % 40) as u8, 48);
        }
        let mut conn = db::init(&dir.path().join("t.db")).unwrap();
        let th = dir.path().join("th");

        let asked = std::cell::Cell::new(0);
        let summary = scan_core(
            &root,
            &mut conn,
            &th,
            &|_, _, _| {},
            &|| {
                asked.set(asked.get() + 1);
                // 第一次询问就喊停 = 第 1 块提交之后
                asked.get() >= 1
            },
            None,
        );

        assert!(summary.cancelled, "应标记为已取消");
        assert_eq!(summary.inserted, 64, "第一块（64 张）必须完整入库");
        assert_eq!(summary.dup_groups, None, "取消时跳过分组");

        // 库内数量与摘要一致：没有半条事务残留
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n as usize, summary.inserted);
    }

    /// 写入失败必须计入 failed，不许静默变成「未变化」。
    #[test]
    fn write_failure_is_counted_as_failed_not_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        std::fs::create_dir_all(&root).unwrap();
        write_gradient(&root.join("a.jpg"), 1, 64);
        write_gradient(&root.join("b.jpg"), 2, 64);
        let mut conn = db::init(&dir.path().join("t.db")).unwrap();
        // 让 media 的写入必然失败
        conn.execute_batch(
            "CREATE TRIGGER wf_block BEFORE INSERT ON media BEGIN SELECT RAISE(ABORT,'blocked'); END;",
        )
        .unwrap();

        let s = scan_core(&root, &mut conn, &dir.path().join("th"), &|_, _, _| {}, &|| false, None);
        assert_eq!(s.inserted, 0);
        assert_eq!(s.failed, 2, "两张写入失败都要计数");
        assert_eq!(s.unchanged, 0, "失败不是「未变化」");
    }

    #[test]
    fn scan_writes_exif_metadata_and_pool_rows() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        std::fs::create_dir_all(&root).unwrap();
        let p = root.join("exif.jpg");
        std::fs::write(&p, crate::meta::sample_jpeg_with_exif()).unwrap();
        let mut conn = db::init(&dir.path().join("t.db")).unwrap();
        let s = scan_core(&root, &mut conn, &dir.path().join("th"), &|_, _, _| {}, &|| false, None);
        assert_eq!(s.inserted, 1);
        assert_eq!(s.failed, 0);

        let (make, model, software, offset, lat, lon, asset_id): (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<f64>,
            Option<f64>,
            Option<i64>,
        ) = conn
            .query_row(
                "SELECT camera_make, camera_model, software, exif_offset_min, gps_lat, gps_lon, asset_id
                 FROM media WHERE filename = 'exif.jpg'",
                [],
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
            .unwrap();
        assert_eq!(make.as_deref(), Some("Canon"));
        assert_eq!(model.as_deref(), Some("EOS R6"));
        assert_eq!(software.as_deref(), Some("Firmware 1.0"));
        assert_eq!(offset, Some(480));
        assert!((lat.unwrap() - 31.225).abs() < 1e-6);
        assert!((lon.unwrap() - 121.466_666_67).abs() < 1e-6);
        assert!(asset_id.is_some(), "扫描时应建立 asset 关联");

        let (carriers, primaries): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(is_primary), 0) FROM carriers WHERE locator = ?1",
                [p.to_string_lossy().to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((carriers, primaries), (1, 1));
        let media_source: Option<i64> = conn
            .query_row("SELECT source_id FROM media WHERE filename = 'exif.jpg'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(media_source, None);
    }

}
