//! 本地文件夹 / QQ·微信导出目录 Provider：原地只读引用，不复制原文件。

use super::{Capability, ListResult, SourceEntry, SourceFields, SourceProvider};
use crate::scanner::{IMG_EXTS, VID_EXTS};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct FolderProvider {
    kind: &'static str,
    root: PathBuf,
    label: String,
}

impl FolderProvider {
    pub fn new(kind: &str, root: PathBuf, label: String) -> Result<Self, String> {
        let kind = match kind {
            "folder" => "folder",
            "qq" => "qq",
            "mobile" => "mobile",
            other => return Err(format!("未知来源类型: {other}")),
        };
        Ok(Self { kind, root, label })
    }
}

const CAPS: &[Capability] = &[
    Capability::List,
    Capability::Metadata,
    Capability::Reference,
    Capability::Thumb,
    Capability::Original,
];

impl SourceProvider for FolderProvider {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPS
    }

    fn fingerprint(&self) -> String {
        crate::migrations::source_fingerprint(
            self.kind,
            Some(&self.root.to_string_lossy()),
            None,
            None,
            None,
        )
    }

    fn source_fields(&self) -> SourceFields {
        SourceFields {
            label: self.label.clone(),
            root_path: Some(self.root.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    fn test(&self) -> Result<(), String> {
        if self.root.is_dir() {
            Ok(())
        } else {
            Err(format!("文件夹不存在: {}", self.root.display()))
        }
    }

    fn list(
        &self,
        _cursor: Option<&str>,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<ListResult, String> {
        progress(0, 0, "正在遍历文件夹");
        let entries = collect_dir(&self.root, progress, should_stop);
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
            .or_else(|| Some(PathBuf::from(&entry.locator)))
            .ok_or_else(|| format!("无法定位本地文件: {}", entry.locator))
    }
}

/// 遍历目录收集媒体条目（照片图库直扫兜底也会复用）。
pub(crate) fn collect_dir(
    root: &Path,
    progress: &dyn Fn(usize, usize, &str),
    should_stop: &dyn Fn() -> bool,
) -> Vec<SourceEntry> {
    let mut entries = Vec::new();
    for e in WalkDir::new(root)
        .follow_links(false)
        .min_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if should_stop() {
            break;
        }
        if !e.file_type().is_file() {
            continue;
        }
        let p = e.path();
        let Some(ext) = p
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
        else {
            continue;
        };
        let is_video = VID_EXTS.contains(&ext.as_str());
        if !is_video && !IMG_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let Some(meta) = e.metadata().ok() else {
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let locator = p.to_string_lossy().into_owned();
        entries.push(SourceEntry {
            locator,
            locator_kind: "path",
            cached_path: Some(p.to_path_buf()),
            size_bytes: meta.len() as i64,
            mtime: Some(mtime),
            etag: None,
            time_hint: None,
            metadata: Default::default(),
            meta_json: serde_json::json!({}),
        });
    }
    let _ = progress;
    entries
}
