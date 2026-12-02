//! M4 本地 ONNX 质量评分器（离线美学 + 技术质量）。
//!
//! 设计要点：
//! 1. 与 clip.rs 复用同一套 `ort` + `ndarray` + `models_dir()`，零新增依赖。
//! 2. 同时兼容两类主流开源 IQA/美学 ONNX 模型：
//!    - NIMA（10 维评分分布，1..=10 加权均值 → 0..100）
//!    - MUSIQ / LAION-Aesthetic 等单标量模型（自动识别 0..1 / 0..10 / 0..100 尺度）
//! 3. 自动探测输入布局（NCHW `[1,3,H,W]` 或 NHWC `[1,H,W,3]`）与分辨率，默认 224×224。
//! 4. 未安装模型时安静回退纯 CV 启发式评分（`quality::analyze`），离线零报错。

use crate::clip;
use image::DynamicImage;
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const MODEL_FILENAME: &str = "quality-iqa.onnx";
pub const MODEL_ID_ONNX: &str = "onnx-iqa";
pub const MODEL_ID_CV: &str = "cv";

/// 轻量 MobileNet-NIMA 美学评估模型（单文件 ~12.9 MB，CPU 推理快，HF + 国内镜像回退）
const MODEL_URLS: &[&str] = &[
    "https://huggingface.co/cromsc/nima-mobilenet-aesthetic/resolve/main/nima_mobilenet_aesthetic.onnx",
    "https://hf-mirror.com/cromsc/nima-mobilenet-aesthetic/resolve/main/nima_mobilenet_aesthetic.onnx",
];

/// ImageNet 标准归一化（NIMA / MobileNet / ResNet / ViT 通用）
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputLayout {
    Nchw,
    Nhwc,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityModelStatus {
    pub ready: bool,
    pub mode: String,
    pub model_name: String,
    pub model_path: String,
    pub file_bytes: u64,
}

pub struct OnnxQuality {
    _env: Environment,
    sess: Session,
    input_name: String,
    layout: InputLayout,
    width: u32,
    height: u32,
}

static QUALITY_SESSION: Mutex<Option<Arc<Mutex<OnnxQuality>>>> = Mutex::new(None);

pub fn model_path() -> Result<PathBuf, String> {
    if let Ok(custom) = std::env::var("WANFLOW_QUALITY_MODEL") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    Ok(clip::models_dir()?.join(MODEL_FILENAME))
}

pub fn model_ready() -> bool {
    let Ok(p) = model_path() else { return false };
    p.is_file() && std::fs::metadata(&p).map(|m| m.len() > 0).unwrap_or(false)
}

pub fn status() -> QualityModelStatus {
    let path = model_path().unwrap_or_else(|_| PathBuf::from(MODEL_FILENAME));
    let meta = std::fs::metadata(&path).ok();
    let ready = path.is_file() && meta.as_ref().map(|m| m.len() > 0).unwrap_or(false);
    QualityModelStatus {
        ready,
        mode: if ready { "onnx".into() } else { "cv".into() },
        model_name: if ready {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(MODEL_FILENAME)
                .to_string()
        } else {
            "纯 CV 启发式（清晰度/曝光/对比/色彩）".into()
        },
        model_path: path.to_string_lossy().to_string(),
        file_bytes: meta.map(|m| m.len()).unwrap_or(0),
    }
}

/// 尝试获取全局共享的 ONNX 质量会话；未下载或加载失败时返回 None（由调用方回退纯 CV）。
pub fn try_shared() -> Option<Arc<Mutex<OnnxQuality>>> {
    let mut guard = QUALITY_SESSION.lock().ok()?;
    if let Some(s) = guard.as_ref() {
        return Some(s.clone());
    }
    let path = model_path().ok()?;
    if !path.is_file() {
        return None;
    }
    match OnnxQuality::load(&path) {
        Ok(q) => {
            let arc = Arc::new(Mutex::new(q));
            *guard = Some(arc.clone());
            Some(arc)
        }
        Err(e) => {
            eprintln!("[quality_onnx] 加载本地质量模型失败，回退纯 CV：{e}");
            None
        }
    }
}

pub fn reset_shared() {
    if let Ok(mut guard) = QUALITY_SESSION.lock() {
        *guard = None;
    }
}

/// 下载默认 NIMA 美学 ONNX 模型（带国内镜像回退 + 下载后加载校验 + 原子落盘）。
pub fn ensure_model(progress: &dyn Fn(&str)) -> Result<QualityModelStatus, String> {
    let dest = model_path()?;
    if dest.is_file() && std::fs::metadata(&dest).map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(status());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = dest.with_extension("onnx.part");
    let mut last_err = String::new();
    let mut downloaded = false;
    for url in MODEL_URLS {
        progress(&format!("正在下载美学质量模型：{url}"));
        match clip::download_to(url, &tmp, &|frac| {
            progress(&format!("下载美学质量模型… {:.0}%", frac * 100.0));
        }) {
            Ok(()) => {
                progress("正在校验 ONNX 质量模型…");
                match OnnxQuality::load(&tmp) {
                    Ok(_) => {
                        std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
                        downloaded = true;
                        break;
                    }
                    Err(e) => {
                        last_err = format!("下载文件校验失败：{e}");
                        let _ = std::fs::remove_file(&tmp);
                    }
                }
            }
            Err(e) => {
                last_err = format!("{url}: {e}");
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
    if !downloaded {
        return Err(format!(
            "美学质量模型下载失败。{last_err}（也可手动导入本地 .onnx 质量模型）"
        ));
    }
    reset_shared();
    Ok(status())
}

/// 导入用户本机已有的 .onnx 质量模型（如 NIMA / MUSIQ-ONNX）：先加载验证再原子替换。
pub fn import_local_model(src: &Path) -> Result<QualityModelStatus, String> {
    if !src.is_file() {
        return Err(format!("模型文件不存在：{}", src.display()));
    }
    // 先验证可被 ort 正常加载，防止写入坏文件破坏后续分析
    let _ = OnnxQuality::load(src)?;
    let dest = model_path()?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if src != dest {
        let tmp = dest.with_extension("onnx.part");
        std::fs::copy(src, &tmp).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    }
    reset_shared();
    Ok(status())
}

impl OnnxQuality {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!("质量模型缺失：{}", path.display()));
        }
        let env = ort::init()
            .with_name("wanflow-quality")
            .build()
            .map_err(|e| format!("初始化推理环境失败: {e}"))?;
        let sess = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(2)
            .map_err(|e| e.to_string())?
            .commit_from_file(path)
            .map_err(|e| format!("加载 ONNX 质量模型失败: {e}"))?;

        let input = sess
            .inputs()
            .first()
            .ok_or_else(|| "ONNX 模型缺少输入节点".to_string())?;
        let input_name = input.name().to_string();
        let (layout, width, height) = detect_input_spec(input.dtype().tensor_shape().map(|s| s.as_ref()));

        Ok(Self {
            _env: env,
            sess,
            input_name,
            layout,
            width,
            height,
        })
    }

    /// 对单张图片推理，输出统一映射到 0..=100 的美学/画质分。
    pub fn score_image(&mut self, img: &DynamicImage) -> Result<f64, String> {
        let tensor_arr = match self.layout {
            InputLayout::Nchw => preprocess_nchw(img, self.width, self.height),
            InputLayout::Nhwc => preprocess_nhwc(img, self.width, self.height),
        };
        let tensor = Tensor::from_array(tensor_arr).map_err(|e| e.to_string())?;
        let outputs = self
            .sess
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|e| e.to_string())?;

        for (_name, value) in outputs.iter() {
            if let Ok((_shape, data)) = value.try_extract_tensor::<f32>() {
                if let Ok(score) = decode_quality_output(data) {
                    return Ok(score);
                }
            }
        }
        Err("ONNX 质量模型输出格式无法识别（期望 10 维 NIMA 分布或 1 维标量分）".into())
    }
}

fn detect_input_spec(shape: Option<&[i64]>) -> (InputLayout, u32, u32) {
    let Some(dims) = shape else {
        return (InputLayout::Nchw, 224, 224);
    };
    if dims.len() == 4 {
        // [N, 3, H, W]
        if dims[1] == 3 {
            let h = if dims[2] > 0 { dims[2] as u32 } else { 224 };
            let w = if dims[3] > 0 { dims[3] as u32 } else { 224 };
            return (InputLayout::Nchw, w, h);
        }
        // [N, H, W, 3]
        if dims[3] == 3 {
            let h = if dims[1] > 0 { dims[1] as u32 } else { 224 };
            let w = if dims[2] > 0 { dims[2] as u32 } else { 224 };
            return (InputLayout::Nhwc, w, h);
        }
    }
    (InputLayout::Nchw, 224, 224)
}

/// 预处理为 NCHW `[1, 3, H, W]`（ImageNet 归一化）
pub fn preprocess_nchw(img: &DynamicImage, w: u32, h: u32) -> Array4<f32> {
    let resized = img
        .resize_exact(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut out = Array4::<f32>::zeros((1, 3, h as usize, w as usize));
    for y in 0..h as usize {
        for x in 0..w as usize {
            let px = resized.get_pixel(x as u32, y as u32).0;
            for c in 0..3 {
                out[[0, c, y, x]] = (px[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    out
}

/// 预处理为 NHWC `[1, H, W, 3]`（ImageNet 归一化）
pub fn preprocess_nhwc(img: &DynamicImage, w: u32, h: u32) -> Array4<f32> {
    let resized = img
        .resize_exact(w, h, image::imageops::FilterType::Triangle)
        .to_rgb8();
    let mut out = Array4::<f32>::zeros((1, h as usize, w as usize, 3));
    for y in 0..h as usize {
        for x in 0..w as usize {
            let px = resized.get_pixel(x as u32, y as u32).0;
            for c in 0..3 {
                out[[0, y, x, c]] = (px[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    out
}

/// 解码 NIMA 10 档分布或单标量 IQA 输出，统一映射到 0..=100。
pub fn decode_quality_output(raw: &[f32]) -> Result<f64, String> {
    if raw.is_empty() || raw.iter().any(|v| !v.is_finite()) {
        return Err("输出为空或包含非有限值".into());
    }
    if raw.len() == 10 {
        let all_non_neg = raw.iter().all(|&v| v >= 0.0);
        let sum: f64 = raw.iter().map(|&v| v as f64).sum();
        let probs: Vec<f64> = if all_non_neg && (0.95..=1.05).contains(&sum) {
            raw.iter().map(|&v| (v as f64) / sum).collect()
        } else {
            let max_v = raw.iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64;
            let exps: Vec<f64> = raw.iter().map(|&v| ((v as f64) - max_v).exp()).collect();
            let esum: f64 = exps.iter().sum();
            exps.into_iter().map(|e| e / esum).collect()
        };
        let mean_1_to_10: f64 = probs
            .iter()
            .enumerate()
            .map(|(i, &p)| ((i + 1) as f64) * p)
            .sum();
        return Ok(((mean_1_to_10 - 1.0) / 9.0 * 100.0).clamp(0.0, 100.0));
    }
    if raw.len() == 1 {
        let v = raw[0] as f64;
        let scaled = if (0.0..=1.0).contains(&v) {
            v * 100.0
        } else if (0.0..=10.0).contains(&v) {
            v * 10.0
        } else {
            v
        };
        return Ok(scaled.clamp(0.0, 100.0));
    }
    Err(format!("不支持的输出长度：{}", raw.len()))
}

/// 融合 ONNX 美学分与 CV 技术画质分：
/// 有 ONNX 分时采用 55% ONNX + 45% CV（既看美学构图，也不放过明显虚焦/过曝）；
/// 无 ONNX 模型时原样保留纯 CV 分。
pub fn fuse_quality(cv_quality: f64, onnx_score: Option<f64>) -> f64 {
    match onnx_score {
        Some(s) if s.is_finite() => (0.55 * s.clamp(0.0, 100.0) + 0.45 * cv_quality).clamp(0.0, 100.0),
        _ => cv_quality.clamp(0.0, 100.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocess_nchw_and_nhwc_shapes_and_bounds() {
        let img = DynamicImage::new_rgb8(480, 320);
        let nchw = preprocess_nchw(&img, 224, 224);
        assert_eq!(nchw.shape(), &[1, 3, 224, 224]);
        let expect_r = -MEAN[0] / STD[0];
        assert!((nchw[[0, 0, 0, 0]] - expect_r).abs() < 1e-5);

        let nhwc = preprocess_nhwc(&img, 224, 224);
        assert_eq!(nhwc.shape(), &[1, 224, 224, 3]);
        assert!((nhwc[[0, 0, 0, 0]] - expect_r).abs() < 1e-5);
    }

    #[test]
    fn detect_input_spec_handles_nchw_and_nhwc() {
        assert_eq!(detect_input_spec(Some(&[1, 3, 384, 384])), (InputLayout::Nchw, 384, 384));
        assert_eq!(detect_input_spec(Some(&[-1, 224, 224, 3])), (InputLayout::Nhwc, 224, 224));
        assert_eq!(detect_input_spec(None), (InputLayout::Nchw, 224, 224));
    }

    #[test]
    fn decode_nima_probabilities_and_logits() {
        // 已归一化分布：全部集中在第 10 档 → 100 分；集中在第 1 档 → 0 分
        let top = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let bot = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!((decode_quality_output(&top).unwrap() - 100.0).abs() < 1e-6);
        assert!((decode_quality_output(&bot).unwrap() - 0.0).abs() < 1e-6);

        // 未归一化的 logits：高档分值必须明显高于低档
        let good_logits = [-2.0, -1.5, -1.0, -0.5, 0.0, 0.5, 1.2, 2.0, 2.5, 1.8];
        let bad_logits = [2.5, 2.0, 1.2, 0.5, 0.0, -0.5, -1.0, -1.5, -2.0, -2.5];
        let g = decode_quality_output(&good_logits).unwrap();
        let b = decode_quality_output(&bad_logits).unwrap();
        assert!(g > 70.0 && b < 30.0 && g > b + 40.0, "good={g} bad={b}");
    }

    #[test]
    fn decode_scalar_iqa_scales() {
        assert!((decode_quality_output(&[0.75]).unwrap() - 75.0).abs() < 1e-6);
        assert!((decode_quality_output(&[7.8]).unwrap() - 78.0).abs() < 1e-5);
        assert!((decode_quality_output(&[82.5]).unwrap() - 82.5).abs() < 1e-5);
        assert!(decode_quality_output(&[]).is_err());
        assert!(decode_quality_output(&[f32::NAN]).is_err());
    }

    #[test]
    fn fuse_quality_blends_and_falls_back_to_cv() {
        assert!((fuse_quality(64.0, None) - 64.0).abs() < 1e-9);
        assert!((fuse_quality(60.0, Some(80.0)) - (0.55 * 80.0 + 0.45 * 60.0)).abs() < 1e-9);
        assert!((fuse_quality(50.0, Some(150.0)) - (0.55 * 100.0 + 0.45 * 50.0)).abs() < 1e-9);
    }
}
