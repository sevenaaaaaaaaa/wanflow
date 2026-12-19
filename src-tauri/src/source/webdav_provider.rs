//! WebDAV Provider：包装底层 `webdav.rs`，把远端文件按需同步到本地暂存区。
//! 本步仍然落地暂存文件（不是远端按需取原片）；增量沿用 size + mtime 判定。

use super::{Capability, ListResult, SourceEntry, SourceFields, SourceProvider};
use crate::scanner::{IMG_EXTS, VID_EXTS};
use crate::webdav::{DavClient, DavEntry};
use std::path::{Component, Path, PathBuf};

pub struct WebdavProvider {
    url: String,
    username: String,
    password: String,
    remote_path: String,
    label: String,
    client: DavClient,
}

impl WebdavProvider {
    pub fn new(
        url: &str,
        username: &str,
        password: &str,
        remote_path: &str,
    ) -> Result<Self, String> {
        let client = DavClient::new(url, username, password)?;
        let remote = remote_path.trim().trim_matches('/');
        let remote_norm = if remote.is_empty() {
            String::new()
        } else {
            format!("{remote}/")
        };
        let label = format!("网盘 {}", url_host(url));
        Ok(Self {
            url: url.trim().to_string(),
            username: username.to_string(),
            password: password.to_string(),
            remote_path: remote_norm,
            label,
            client,
        })
    }
}

const CAPS: &[Capability] = &[
    Capability::List,
    Capability::Metadata,
    Capability::Incremental,
    Capability::Thumb,
    Capability::Original,
    Capability::Remote,
];

impl SourceProvider for WebdavProvider {
    fn kind(&self) -> &'static str {
        "webdav"
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPS
    }

    fn fingerprint(&self) -> String {
        crate::migrations::source_fingerprint(
            "webdav",
            None,
            Some(&self.url),
            Some(&self.username),
            Some(&self.remote_path),
        )
    }

    fn source_fields(&self) -> SourceFields {
        SourceFields {
            label: self.label.clone(),
            url: Some(self.url.clone()),
            username: Some(self.username.clone()),
            remote_path: Some(self.remote_path.clone()),
            ..Default::default()
        }
    }

    fn staging_dir(&self, cache_dir: &Path, source_id: i64) -> PathBuf {
        cache_dir.join(format!("webdav_{source_id}"))
    }

    fn on_source_ready(
        &self,
        conn: &rusqlite::Connection,
        source_id: i64,
        staging_dir: &Path,
    ) -> Result<(), String> {
        conn.execute(
            "UPDATE sources SET staging_path = ?1 WHERE id = ?2",
            rusqlite::params![staging_dir.to_string_lossy(), source_id],
        )
        .map_err(|e| e.to_string())?;
        // 密码只进系统钥匙串，不落库、不写日志。
        let kr = keyring::Entry::new("wanflow-webdav", &format!("source-{source_id}"))
            .map_err(|e| e.to_string())?;
        kr.set_password(&self.password).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn test(&self) -> Result<(), String> {
        self.client.test()
    }

    fn list(
        &self,
        _cursor: Option<&str>,
        progress: &dyn Fn(usize, usize, &str),
        should_stop: &dyn Fn() -> bool,
    ) -> Result<ListResult, String> {
        let entries =
            self.client
                .list_recursive_checked(&self.remote_path, progress, should_stop)?;
        let files: Vec<SourceEntry> = entries
            .into_iter()
            .filter(is_media_entry)
            .map(|e| {
                let meta_json = serde_json::json!({
                    "remote_path": e.rel,
                    "last_modified": e.modified,
                    "etag": e.etag,
                });
                SourceEntry {
                    locator: e.rel,
                    locator_kind: "dav_path",
                    cached_path: None,
                    size_bytes: e.size.unwrap_or(0) as i64,
                    mtime: e.modified,
                    etag: e.etag,
                    time_hint: None,
                    metadata: Default::default(),
                    meta_json,
                }
            })
            .collect();
        // cursor 存粗粒度完成时间；是否落库由统一编排在成功后决定。
        let cursor = Some(crate::db::now_secs().to_string());
        Ok(ListResult {
            entries: files,
            cursor,
        })
    }

    fn materialize(
        &self,
        entry: &SourceEntry,
        staging_dir: &Path,
        _progress: &dyn Fn(usize, usize, &str),
        _should_stop: &dyn Fn() -> bool,
    ) -> Result<PathBuf, String> {
        let rel = Path::new(&entry.locator);
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            })
        {
            return Err(format!("非法远端路径: {}", entry.locator));
        }
        let dest = staging_dir.join(rel);
        let fresh = std::fs::metadata(&dest)
            .map(|m| {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                m.len() == entry.size_bytes.max(0) as u64 && mtime == entry.mtime
            })
            .unwrap_or(false);
        if !fresh {
            self.client
                .download(&entry.locator, &dest, entry.mtime)
                .map_err(|e| format!("{e}"))?;
        }
        Ok(dest)
    }
}

fn is_media_entry(e: &DavEntry) -> bool {
    if e.is_dir {
        return false;
    }
    let ext = e.rel.rsplit('.').next().unwrap_or("").to_lowercase();
    IMG_EXTS.contains(&ext.as_str()) || VID_EXTS.contains(&ext.as_str())
}

fn url_host(u: &str) -> String {
    u.splitn(2, "://")
        .nth(1)
        .unwrap_or(u)
        .split('/')
        .next()
        .unwrap_or(u)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_staging_and_capabilities_are_stable() {
        let p = WebdavProvider::new(
            "https://dav.example.com/dav/",
            "alice",
            "secret",
            "/photos/",
        )
        .unwrap();
        assert_eq!(
            p.fingerprint(),
            crate::migrations::source_fingerprint(
                "webdav",
                None,
                Some("https://dav.example.com/dav/"),
                Some("alice"),
                Some("photos/")
            )
        );
        assert_eq!(
            p.staging_dir(Path::new("/cache"), 7),
            PathBuf::from("/cache/webdav_7")
        );
        assert!(p.capabilities().contains(&Capability::Incremental));
        assert!(p.capabilities().contains(&Capability::Remote));
        assert_eq!(p.source_fields().remote_path.as_deref(), Some("photos/"));
        assert_eq!(p.source_fields().label, "网盘 dav.example.com");
    }
}
