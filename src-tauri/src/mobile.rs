//! 移动端胶水层：把系统相册选择器返回的临时路径 / Android content URI
//! 复制到 App 私有导入区，再交给现有的文件夹 Provider 只读索引。
//!
//! 原图原则：系统选择器交给我们的是副本（iOS）或只读 URI（Android），
//! 这里只读取并复制到 App 自己的数据目录，不写回相册、不改动原文件。

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, Runtime};

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;

pub struct Staged {
    pub batch_dir: PathBuf,
    pub label: String,
    pub copied: usize,
    pub failed: usize,
}

/// 注册 Android 原生桥（其余平台 no-op，iOS 的本地路径复制直接在 Rust 完成）。
pub fn plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    #[cfg(target_os = "android")]
    {
        tauri::plugin::Builder::new("wanflow-mobile")
            .setup(|app, api| {
                let handle =
                    api.register_android_plugin("com.wanflow.app", "MobileBridgePlugin")?;
                app.manage(AndroidBridge(handle));
                Ok(())
            })
            .build()
    }
    #[cfg(not(target_os = "android"))]
    {
        tauri::plugin::Builder::new("wanflow-mobile").build()
    }
}

#[cfg(target_os = "android")]
struct AndroidBridge<R: Runtime>(PluginHandle<R>);

#[cfg(target_os = "android")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AndroidCopyResponse {
    files: Vec<String>,
    #[serde(default)]
    errors: Vec<String>,
}

#[cfg(target_os = "android")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AndroidCopyRequest<'a> {
    uris: &'a [String],
    dest_dir: &'a str,
}

/// 让系统状态栏/导航栏图标跟随应用主题明暗（Android）；其他平台由系统自动处理。
pub fn set_system_bars(app: &AppHandle, dark: bool) {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        if let Some(bridge) = app.try_state::<AndroidBridge<tauri::Wry>>() {
            let _ = bridge
                .0
                .run_mobile_plugin::<()>("setSystemBars", serde_json::json!({ "dark": dark }));
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, dark);
    }
}

/// 把选中的媒体复制到 App 私有的 `mobile_inbox/<时间戳>` 批次目录。
/// 返回批次目录与展示用来源名；单个文件失败不会中断整批。
pub fn stage_picked(app: &AppHandle, data_dir: &Path, inputs: &[String]) -> Result<Staged, String> {
    let now = chrono::Local::now();
    let base = now.format("%Y%m%d-%H%M%S").to_string();
    let inbox = data_dir.join("mobile_inbox");
    std::fs::create_dir_all(&inbox).map_err(|e| format!("无法创建导入目录: {e}"))?;
    let mut batch_dir = inbox.join(&base);
    let mut n = 1;
    while batch_dir.exists() {
        batch_dir = inbox.join(format!("{base}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&batch_dir).map_err(|e| format!("无法创建导入目录: {e}"))?;
    let label = format!("手机相册 · {}", now.format("%m-%d %H:%M"));

    let total = inputs.len();
    let mut copied = 0usize;
    let mut failed = 0usize;
    for (i, input) in inputs.iter().enumerate() {
        let display = input
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(input);
        set_copy_progress(app, i, total, display);
        let res = if input.starts_with("content://") {
            copy_content_uri(app, input, &batch_dir)
        } else {
            copy_local_file(input, &batch_dir)
        };
        match res {
            Ok(_) => copied += 1,
            Err(e) => {
                failed += 1;
                eprintln!("[mobile] 导入失败 {input}: {e}");
            }
        }
    }
    set_copy_progress(app, total, total, "");
    Ok(Staged {
        batch_dir,
        label,
        copied,
        failed,
    })
}

fn set_copy_progress(app: &AppHandle, done: usize, total: usize, current: &str) {
    let state = app.state::<crate::state::AppState>();
    let mut s = state.scan.lock().unwrap_or_else(|e| e.into_inner());
    *s = crate::state::ScanStatus {
        running: true,
        phase: "复制所选照片/视频".into(),
        done,
        total,
        current: current.into(),
    };
}

#[cfg(target_os = "android")]
fn copy_content_uri(app: &AppHandle, uri: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    let bridge = app.state::<AndroidBridge<tauri::Wry>>();
    let uris = [uri.to_string()];
    let dest = dest_dir.to_string_lossy().into_owned();
    let resp = bridge
        .0
        .run_mobile_plugin::<AndroidCopyResponse>(
            "copyUris",
            AndroidCopyRequest {
                uris: &uris,
                dest_dir: &dest,
            },
        )
        .map_err(|e| format!("系统文件复制失败: {e}"))?;
    if let Some(file) = resp.files.into_iter().next() {
        return Ok(PathBuf::from(file));
    }
    Err(resp
        .errors
        .into_iter()
        .next()
        .unwrap_or_else(|| "系统未返回复制后的文件".into()))
}

#[cfg(not(target_os = "android"))]
fn copy_content_uri(_app: &AppHandle, uri: &str, _dest_dir: &Path) -> Result<PathBuf, String> {
    Err(format!("当前平台不支持 content URI: {uri}"))
}

fn copy_local_file(input: &str, dest_dir: &Path) -> Result<PathBuf, String> {
    let src = local_input_path(input);
    let meta =
        std::fs::metadata(&src).map_err(|e| format!("读不到所选文件 {}: {e}", src.display()))?;
    if !meta.is_file() {
        return Err(format!("不是文件: {}", src.display()));
    }
    let raw_name = src.file_name().and_then(|n| n.to_str()).unwrap_or("media");
    let name = sanitize_name(raw_name);
    let dst = unique_dest(dest_dir, &name);
    std::fs::copy(&src, &dst).map_err(|e| format!("复制失败 {}: {e}", src.display()))?;
    if let Ok(modified) = meta.modified() {
        let _ = filetime::set_file_mtime(&dst, filetime::FileTime::from_system_time(modified));
    }
    Ok(dst)
}

fn local_input_path(input: &str) -> PathBuf {
    if let Some(rest) = input.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        PathBuf::from(percent_decode(rest))
    } else {
        PathBuf::from(input)
    }
}

fn percent_decode(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sanitize_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() {
        "media".into()
    } else {
        trimmed.chars().take(180).collect()
    }
}

fn unique_dest(root: &Path, name: &str) -> PathBuf {
    let first = root.join(name);
    if !first.exists() {
        return first;
    }
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("media");
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 1..100_000 {
        let cand = match ext {
            Some(e) => format!("{stem}-{i}.{e}"),
            None => format!("{stem}-{i}"),
        };
        let p = root.join(cand);
        if !p.exists() {
            return p;
        }
    }
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    root.join(format!("{stem}-{n}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_paths_handle_file_urls_and_percent_encoding() {
        assert_eq!(
            local_input_path("file:///tmp/a%20b/照片.jpg"),
            PathBuf::from("/tmp/a b/照片.jpg")
        );
        assert_eq!(
            local_input_path("/tmp/plain.jpg"),
            PathBuf::from("/tmp/plain.jpg")
        );
    }

    #[test]
    fn sanitize_rejects_path_traversal_characters() {
        assert_eq!(sanitize_name("../evil.jpg"), "evil.jpg");
        assert_eq!(sanitize_name("a/b\\c:d.jpg"), "c_d.jpg");
        assert_eq!(sanitize_name("..."), "media");
    }

    #[test]
    fn copies_file_preserving_mtime_and_dedupes_names() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.jpg");
        std::fs::write(&src, b"hello").unwrap();
        let dest = dir.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let a = copy_local_file(&src.to_string_lossy(), &dest).unwrap();
        let b = copy_local_file(&src.to_string_lossy(), &dest).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"hello");
        assert_eq!(std::fs::read(&b).unwrap(), b"hello");
    }
}
