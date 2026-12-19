//! macOS 照片图库 Provider：优先 osxphotos（真实文件名 + 来源元数据），
//! 不可用时回退直扫 `originals`（iCloud 未下载文件在直扫模式下不可见）。

use super::{Capability, ListResult, SourceEntry, SourceFields, SourceProvider};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct PhotosProvider {
    library: PathBuf,
    originals: PathBuf,
    label: String,
}

impl PhotosProvider {
    pub fn new(library: PathBuf) -> Self {
        let originals = library.join("originals");
        Self {
            library,
            originals,
            label: "macOS 照片图库".into(),
        }
    }

    pub fn default_library() -> Self {
        Self::new(default_library_path())
    }
}

pub fn default_library_path() -> PathBuf {
    home_dir().join("Pictures/Photos Library.photoslibrary")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

const CAPS: &[Capability] = &[
    Capability::List,
    Capability::Metadata,
    Capability::Reference,
    Capability::Thumb,
    Capability::Original,
];

impl SourceProvider for PhotosProvider {
    fn kind(&self) -> &'static str {
        "photos"
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPS
    }

    fn fingerprint(&self) -> String {
        crate::migrations::source_fingerprint(
            "photos",
            Some(&self.originals.to_string_lossy()),
            None,
            None,
            None,
        )
    }

    fn source_fields(&self) -> SourceFields {
        SourceFields {
            label: self.label.clone(),
            root_path: Some(self.originals.to_string_lossy().into_owned()),
            meta_json: serde_json::json!({
                "library": self.library.to_string_lossy(),
            }),
            ..Default::default()
        }
    }

    fn test(&self) -> Result<(), String> {
        if !cfg!(target_os = "macos") {
            return Err(
                "照片图库直接读取仅支持 macOS；Windows 请用「本地文件夹」导入 iCloud 客户端同步到本地的照片目录"
                    .into(),
            );
        }
        if self.originals.is_dir() {
            Ok(())
        } else if self.library == default_library_path() {
            Err("找不到照片图库（~/Pictures/Photos Library.photoslibrary）".into())
        } else {
            Err(format!("找不到照片图库: {}", self.library.display()))
        }
    }

    fn list(
        &self,
        _cursor: Option<&str>,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<ListResult, String> {
        if let Some(bin) = find_osxphotos() {
            progress(0, 0, "正在读取照片图库（osxphotos）");
            match query_osxphotos(&bin, &self.library, progress) {
                Ok(entries) if !entries.is_empty() => {
                    return Ok(ListResult {
                        entries,
                        cursor: None,
                    });
                }
                _ => progress(0, 0, "osxphotos 查询失败，回退直扫模式"),
            }
        } else {
            progress(
                0,
                0,
                "未安装 osxphotos，使用直扫模式（建议安装以获得更准的文件名）",
            );
        }
        let entries = super::folder::collect_dir(&self.originals, progress, should_stop);
        Ok(ListResult {
            entries,
            cursor: None,
        })
    }

    fn materialize(
        &self,
        entry: &SourceEntry,
        _staging_dir: &Path,
        _progress: &dyn Fn(usize, usize, &str),
        _should_stop: &dyn Fn() -> bool,
    ) -> Result<PathBuf, String> {
        entry
            .cached_path
            .clone()
            .ok_or_else(|| format!("照片图库条目缺少本地路径: {}", entry.locator))
    }
}

pub fn find_osxphotos() -> Option<PathBuf> {
    let venv = home_dir().join(".wanflow/osxphotos-venv/bin/osxphotos");
    if venv.is_file() {
        return Some(venv);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let p = dir.join("osxphotos");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// 跑 osxphotos query --json，返回存在的文件条目（iCloud 未下载的自动跳过）。
pub(crate) fn query_osxphotos(
    bin: &Path,
    library: &Path,
    progress: &dyn Fn(usize, usize, &str),
) -> Result<Vec<SourceEntry>, String> {
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("query");
    // 默认图库保持旧调用方式；自定义图库显式传给 osxphotos。
    if library != default_library_path() {
        cmd.arg("--library").arg(library);
    }
    let output = cmd
        .arg("--json")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 osxphotos 失败: {e}"))?
        .wait_with_output()
        .map_err(|e| format!("读取 osxphotos 输出失败: {e}"))?;
    if !output.status.success() {
        return Err("osxphotos 查询失败".into());
    }
    let json: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("解析 osxphotos 输出失败: {e}"))?;
    let items = json.as_array().ok_or("osxphotos 输出格式异常")?;
    let mut entries = Vec::new();
    let mut in_cloud = 0usize;
    for item in items {
        let Some(path) = item.get("path").and_then(|p| p.as_str()) else {
            in_cloud += 1;
            continue;
        };
        let time_hint = item
            .get("date")
            .and_then(|d| d.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp());
        let Some(row) = crate::scanner::file_row(PathBuf::from(path)) else {
            in_cloud += 1;
            continue;
        };
        let uuid = item
            .get("uuid")
            .and_then(|u| u.as_str())
            .map(str::to_string);
        let (locator, locator_kind) = match uuid {
            Some(u) => (u, "photos_uuid"),
            None => (path.to_string(), "path"),
        };
        entries.push(SourceEntry {
            locator,
            locator_kind,
            cached_path: Some(row.path.clone()),
            size_bytes: row.size,
            mtime: Some(row.mtime),
            etag: None,
            time_hint,
            metadata: Default::default(),
            meta_json: osxphotos_meta(item),
        });
    }
    if in_cloud > 0 {
        progress(
            0,
            0,
            &format!("有 {in_cloud} 张在 iCloud 云端未下载，已跳过"),
        );
    }
    Ok(entries)
}

/// 把 osxphotos 返回的可用字段收进 meta_json（缺失的写 null，方便后续检索）。
fn osxphotos_meta(item: &Value) -> Value {
    const KEYS: &[&str] = &[
        "uuid",
        "albums",
        "favorite",
        "keywords",
        "location",
        "title",
        "description",
        "persons",
        "date",
        "date_added",
        "isphoto",
        "ismovie",
        "width",
        "height",
    ];
    let mut map = serde_json::Map::new();
    for key in KEYS {
        map.insert(
            (*key).to_string(),
            item.get(*key).cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osxphotos_meta_keeps_available_fields_and_nulls_missing() {
        let item = serde_json::json!({
            "uuid": "ABC-123",
            "favorite": true,
            "albums": ["家庭"],
        });
        let meta = osxphotos_meta(&item);
        assert_eq!(meta["uuid"], "ABC-123");
        assert_eq!(meta["favorite"], true);
        assert_eq!(meta["albums"][0], "家庭");
        assert!(meta["keywords"].is_null());
    }
}
