//! 图像解码 + pHash + 缩略图/预览图生成。
//! HEIC/AVIF 等格式当前 image 后端解不了时优雅降级（无缩略图，仍可挑拣/导出）。

use crate::phash;
use std::path::{Path, PathBuf};

pub struct ImageAnalysis {
    pub phash: String,
    pub width: u32,
    pub height: u32,
    pub thumb: Option<String>,
    pub preview: Option<String>,
}

const THUMB_EDGE: u32 = 480;
const PREVIEW_EDGE: u32 = 1600;

pub fn analyze(path: &Path, thumb_dir: &Path, hash: &str) -> Option<ImageAnalysis> {
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let img = reader.decode().ok()?;
    let (w, h) = (img.width(), img.height());
    let ph = phash::to_hex(phash::phash_u64(&img));

    let short_hash: &str = &hash[..16.min(hash.len())];
    let thumb_path = thumb_dir.join(format!("{short_hash}.jpg"));
    if !thumb_path.exists() {
        let t = img.thumbnail(THUMB_EDGE, THUMB_EDGE);
        t.save_with_format(&thumb_path, image::ImageFormat::Jpeg)
            .ok()?;
    }
    let mut preview_path = None;
    if w.max(h) > PREVIEW_EDGE {
        let p = thumb_dir.join(format!("{short_hash}_p.jpg"));
        if !p.exists() {
            let pv = img.thumbnail(PREVIEW_EDGE, PREVIEW_EDGE);
            if pv
                .save_with_format(&p, image::ImageFormat::Jpeg)
                .is_ok()
            {
                preview_path = Some(p);
            }
        } else {
            preview_path = Some(p);
        }
    }

    Some(ImageAnalysis {
        phash: ph,
        width: w,
        height: h,
        thumb: Some(thumb_path.to_string_lossy().into_owned()),
        preview: preview_path.map(|p: PathBuf| p.to_string_lossy().into_owned()),
    })
}

/// 清理孤立缩略图：媒体记录里没人引用的、且超过 `min_age_secs` 的文件才删。
/// - 只处理本模块自己命名出来的 .jpg（缩略图 / 预览）
/// - 最近生成的先留着：可能正被扫描中的事务引用，事务还没提交
/// - 被 media.thumb / media.preview 引用的绝不删
pub fn gc_unreferenced(conn: &rusqlite::Connection, thumb_dir: &Path, min_age_secs: u64) -> usize {
    use std::collections::HashSet;
    let mut keep: HashSet<String> = HashSet::new();
    if let Ok(mut stmt) = conn.prepare("SELECT thumb, preview FROM media") {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
        }) {
            for (t, p) in rows.flatten() {
                if let Some(t) = t {
                    keep.insert(t);
                }
                if let Some(p) = p {
                    keep.insert(p);
                }
            }
        }
    }
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    let Ok(rd) = std::fs::read_dir(thumb_dir) else {
        return 0;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let is_jpg = path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("jpg"))
            .unwrap_or(false);
        if !is_jpg {
            continue;
        }
        let key = path.to_string_lossy().to_string();
        if keep.contains(&key) {
            continue;
        }
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if age < min_age_secs {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    #[test]
    fn gc_removes_only_orphan_old_thumbs() {
        let dir = tempfile::tempdir().unwrap();
        let tdir = dir.path().join("th");
        std::fs::create_dir_all(&tdir).unwrap();
        let conn = crate::db::init(&dir.path().join("t.db")).unwrap();

        let kept = tdir.join("aaaa111122223333.jpg");
        let orphan = tdir.join("bbbb111122223333.jpg");
        let recent = tdir.join("cccc111122223333.jpg");
        for p in [&kept, &orphan, &recent] {
            std::fs::write(p, b"jpg").unwrap();
        }
        conn.execute(
            "INSERT INTO media(path, filename, ext, kind, size_bytes, mtime, content_hash,
                               base_time, time_source, scanned_at, thumb)
             VALUES ('/x/a.jpg', 'a.jpg', 'jpg', 'image', 1, 0, 'h1', 0, 'exif', 0, ?1)",
            params![kept.to_string_lossy().to_string()],
        )
        .unwrap();

        // orphan 与 recent 都是孤儿，但只有 orphan 足够旧
        let old = filetime::FileTime::from_unix_time(crate::db::now_secs() - 5 * 86_400, 0);
        filetime::set_file_mtime(&orphan, old).unwrap();

        let removed = gc_unreferenced(&conn, &tdir, 86_400);
        assert_eq!(removed, 1, "只应删掉那份又旧又没人引用的");
        assert!(kept.exists(), "被引用的不能删");
        assert!(!orphan.exists(), "旧的孤儿应被删");
        assert!(recent.exists(), "新建的孤儿先留着（可能正在被事务引用）");
    }
}
