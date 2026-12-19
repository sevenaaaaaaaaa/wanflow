pub mod analyze;
pub mod asset;
pub mod clip;
pub mod commands;
pub mod db;
mod device_time;
pub mod export;
pub mod faces;
mod family;
mod chat;
mod meta;
mod mobile;
pub mod migrations;
mod projects;
pub mod phash;
mod quality;
pub mod quality_onnx;
pub mod scene;
pub mod scanner;
pub mod source;
mod smart;
mod state;
pub mod sync;
mod tags;
mod thumbs;
pub mod wanpack;
mod timefix;
pub mod webdav;

use std::sync::Mutex;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(mobile::plugin())
        .setup(|app| {
            // 桌面端沿用缓存目录；移动端放进持久化数据目录，避免系统清理缓存时把图库库文件带走。
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let cache = app.path().app_data_dir()?;
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let cache = app.path().app_cache_dir()?;
            std::fs::create_dir_all(&cache)?;
            let thumbs = cache.join("thumbs");
            std::fs::create_dir_all(&thumbs)?;
            // 上次退出前若准备好了替换库，先完成交换，再打开库
            // 换库备份会一直累积；只留最近 3 份，删之前已经确认过命名模式
            let pruned = wanpack::prune_backups(&cache, 3);
            if pruned > 0 {
                println!("[wanpack] 清理旧库备份 {pruned} 个");
            }
            match wanpack::apply_pending_swap(&cache) {
                Ok(Some(r)) => println!("[wanpack] 已切换到恢复的库：{} 张（备份 {}）", r.media, r.backup),
                Ok(None) => {}
                Err(e) => eprintln!("[wanpack] 替换库失败：{e}"),
            }
            let db_path = cache.join("wanflow.db");
            // 打不开库时不许直接闪退：以前 map_err + ? 会让进程无声退出，
            // 用户只看到 App 一闪而过。这里先弹一个能看懂的框，说清位置与两条出路。
            let conn = match db::init(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    use tauri_plugin_dialog::DialogExt;
                    let msg = format!(
                        "打不开照片库数据库，WanFlow 这次无法启动。\n\n原因：{e}\n位置：{}\n\n可以这样做：\n1) 退出后把 wanflow.db 改名备份，重新打开 App 会新建一个空库；\n2) 或者用 .wanpack 整库包恢复之前的库。\n\n原始照片不会被修改。",
                        db_path.display()
                    );
                    app.dialog()
                        .message(msg)
                        .title("WanFlow 无法启动")
                        .blocking_show();
                    return Err(anyhow_err(format!("数据库初始化失败: {e}")));
                }
            };
            app.manage(state::AppState {
                db: Mutex::new(conn),
                cache_dir: cache,
                scan: Mutex::new(state::ScanStatus::default()),
                analyze: Mutex::new(state::ScanStatus::default()),
                export: Mutex::new(state::ScanStatus::default()),
                cancel_scan: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                cancel_analyze: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                sync_busy: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_platform,
            commands::set_system_bars,
            commands::import_folder,
            commands::import_mobile_media,
            commands::import_photos_library,
            commands::import_photos_library_at,
            commands::import_webdav,
            commands::rescan_source,
            commands::unlink_source,
            commands::list_sources,
            commands::list_devices,
            commands::create_device,
            commands::set_device_name,
            commands::set_device_owner,
            commands::set_source_device,
            device_time::set_device_clock_offset,
            device_time::device_time_preview,
            device_time::device_time_apply,
            commands::get_scan_status,
            commands::cancel_task,
            commands::list_media,
            commands::asset_carriers,
            commands::photos_meta_facets,
            commands::stats,
            commands::set_decision,
            commands::develop_page,
            commands::undo_last,
            commands::redo_last,
            commands::undo_to,
            commands::history,
            commands::batch_time_preview,
            commands::batch_time_apply,
            commands::dup_members,
            commands::burst_members,
            commands::analyze_all,
            commands::quality_model_status,
            commands::quality_model_download,
            commands::quality_model_import,
            commands::get_suggestions,
            commands::resolve_suggestions,
            family::family_index_all,
            family::family_clusters,
            family::family_members,
            family::family_register,
            family::family_assign_cluster,
            family::family_remove,
            chat::agent_select,
            commands::wanpack_plan,
            commands::wanpack_pack,
            commands::wanpack_inspect,
            commands::wanpack_restore,
            commands::wanpack_restore_live,
            commands::wanpack_last_swap,
            commands::restart_app,
            sync::sync_status,
            sync::sync_configure,
            sync::sync_now,
            sync::sync_disconnect,
            smart::clip_status,
            smart::clip_download,
            smart::embed_all,
            scene::rebuild_scenes,
            smart::semantic_search,
            smart::smart_select,
            smart::list_albums,
            smart::album_media,
            smart::create_album,
            smart::add_to_album,
            smart::remove_from_album,
            smart::delete_album,
            projects::list_projects,
            projects::create_project,
            projects::update_project,
            projects::delete_project,
            projects::add_to_project,
            projects::remove_from_project,
            tags::tag_list,
            tags::tag_assign,
            export::export_preview,
            export::export_apply,
            export::export_status,
        ])
        .run(tauri::generate_context!())
        .expect("WanFlow 启动失败");
}

fn anyhow_err(msg: String) -> Box<dyn std::error::Error> {
    Box::<dyn std::error::Error>::from(msg)
}
