use rusqlite::Connection;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// 扫描进度（前端轮询 + 事件推送）
#[derive(Clone, Serialize, Default)]
pub struct ScanStatus {
    pub running: bool,
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub current: String,
}

#[derive(Serialize, Clone, Default)]
pub struct ScanSummary {
    pub inserted: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub skipped: usize,
    /// 单条写入失败（不是「没变化」——以前这种情况被算成未变化，等于骗用户）
    pub failed: usize,
    pub images: usize,
    pub videos: usize,
    pub dup_groups: Option<usize>,
    /// 用户中途点了「停止」：已入库的部分保留，后续分组/统计跳过
    pub cancelled: bool,
}

pub struct AppState {
    pub db: Mutex<Connection>,
    pub cache_dir: PathBuf,
    pub scan: Mutex<ScanStatus>,
    pub analyze: Mutex<ScanStatus>,
    pub export: Mutex<ScanStatus>,
    /// 长任务的取消位。任务开始时清零，用户点「停止」时置位，
    /// 扫描/分析在每块（64/50 张）边界检查一次。
    pub cancel_scan: Arc<AtomicBool>,
    pub cancel_analyze: Arc<AtomicBool>,
    /// 同步任务互斥位，避免用户连点导致同一设备日志并发读写。
    pub sync_busy: Arc<AtomicBool>,
}
