//! EXIF 基础元数据抽取：相机型号 / 软件 / 时区偏移 / GPS。
//! 只读原文件，只把结果写进旁车库；HEIC/AVIF 等容器读不到 EXIF 时返回空值，不报错。

use exif::{In, Tag, Value};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExifMeta {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub software: Option<String>,
    pub exif_offset_min: Option<i64>,
    pub gps_lat: Option<f64>,
    pub gps_lon: Option<f64>,
}

impl ExifMeta {
    pub fn is_empty(&self) -> bool {
        self.camera_make.is_none()
            && self.camera_model.is_none()
            && self.software.is_none()
            && self.exif_offset_min.is_none()
            && self.gps_lat.is_none()
            && self.gps_lon.is_none()
    }

    /// 用另一份元数据里存在的字段覆盖当前值（Provider 提供的字段优先）。
    pub fn overlay(&mut self, other: &ExifMeta) {
        if other.camera_make.is_some() {
            self.camera_make = other.camera_make.clone();
        }
        if other.camera_model.is_some() {
            self.camera_model = other.camera_model.clone();
        }
        if other.software.is_some() {
            self.software = other.software.clone();
        }
        if other.exif_offset_min.is_some() {
            self.exif_offset_min = other.exif_offset_min;
        }
        if other.gps_lat.is_some() {
            self.gps_lat = other.gps_lat;
        }
        if other.gps_lon.is_some() {
            self.gps_lon = other.gps_lon;
        }
    }
}

/// 读取图片 EXIF 的相机/软件/时区/GPS 字段；任何失败都安静返回空值。
pub fn extract(path: &Path) -> ExifMeta {
    let Ok(file) = File::open(path) else {
        return ExifMeta::default();
    };
    let mut buf = BufReader::new(&file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut buf) else {
        return ExifMeta::default();
    };
    ExifMeta {
        camera_make: ascii_field(&exif, Tag::Make),
        camera_model: ascii_field(&exif, Tag::Model),
        software: ascii_field(&exif, Tag::Software),
        exif_offset_min: [
            Tag::OffsetTimeOriginal,
            Tag::OffsetTime,
            Tag::OffsetTimeDigitized,
        ]
        .into_iter()
        .find_map(|tag| ascii_field(&exif, tag).and_then(|s| parse_offset_min(&s))),
        gps_lat: gps_coord(&exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, "S", 90.0),
        gps_lon: gps_coord(&exif, Tag::GPSLongitude, Tag::GPSLongitudeRef, "W", 180.0),
    }
}

fn ascii_field(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let bytes = match &field.value {
        Value::Ascii(parts) => parts.first()?,
        Value::Undefined(bytes, _) | Value::Byte(bytes) => bytes,
        _ => return None,
    };
    let s = String::from_utf8_lossy(bytes);
    let s = s.trim_matches('\0').trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// EXIF 时区偏移（如 "+08:00" / "-0530" / "+8"）转成分钟数。
fn parse_offset_min(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let sign = match s.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let rest = &s[1..];
    let clean: String = rest.chars().filter(|c| *c != ':').collect();
    if clean.is_empty() || clean.len() > 4 || !clean.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (h_str, m_str) = if clean.len() <= 2 {
        (clean.as_str(), "0")
    } else {
        let split = clean.len() - 2;
        (&clean[..split], &clean[split..])
    };
    let h: i64 = h_str.parse().ok()?;
    let m: i64 = m_str.parse().ok()?;
    if h > 14 || m > 59 {
        return None;
    }
    Some(sign * (h * 60 + m))
}

fn gps_coord(
    exif: &exif::Exif,
    tag: Tag,
    ref_tag: Tag,
    negative_ref: &str,
    max_abs: f64,
) -> Option<f64> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let parts: Vec<f64> = match &field.value {
        Value::Rational(v) => v
            .iter()
            .map(|r| {
                if r.denom == 0 {
                    0.0
                } else {
                    r.num as f64 / r.denom as f64
                }
            })
            .collect(),
        Value::SRational(v) => v
            .iter()
            .map(|r| {
                if r.denom == 0 {
                    0.0
                } else {
                    r.num as f64 / r.denom as f64
                }
            })
            .collect(),
        _ => return None,
    };
    if parts.is_empty() {
        return None;
    }
    let mut val = parts.first().copied().unwrap_or(0.0)
        + parts.get(1).copied().unwrap_or(0.0) / 60.0
        + parts.get(2).copied().unwrap_or(0.0) / 3600.0;
    if let Some(r) = ascii_field(exif, ref_tag) {
        if r.eq_ignore_ascii_case(negative_ref) {
            val = -val;
        }
    }
    if val.is_finite() && val.abs() <= max_abs {
        Some(val)
    } else {
        None
    }
}

#[cfg(test)]
pub(crate) fn sample_jpeg_with_exif() -> Vec<u8> {
    fn entry(tag: u16, typ: u16, count: u32, value: [u8; 4]) -> [u8; 12] {
        let mut e = [0u8; 12];
        e[0..2].copy_from_slice(&tag.to_le_bytes());
        e[2..4].copy_from_slice(&typ.to_le_bytes());
        e[4..8].copy_from_slice(&count.to_le_bytes());
        e[8..12].copy_from_slice(&value);
        e
    }
    fn off(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }
    fn inline_ascii(s: &[u8]) -> [u8; 4] {
        let mut v = [0u8; 4];
        v[..s.len().min(4)].copy_from_slice(&s[..s.len().min(4)]);
        v
    }
    fn align(buf: &mut Vec<u8>, a: usize) {
        while buf.len() % a != 0 {
            buf.push(0);
        }
    }
    fn add_data(buf: &mut Vec<u8>, bytes: &[u8], align_to: usize) -> u32 {
        align(buf, align_to);
        let off = buf.len() as u32;
        buf.extend_from_slice(bytes);
        off
    }
    fn rationals(items: &[(u32, u32)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(items.len() * 8);
        for (num, denom) in items {
            out.extend_from_slice(&num.to_le_bytes());
            out.extend_from_slice(&denom.to_le_bytes());
        }
        out
    }

    // TIFF little-endian；先放数据区（偏移稳定），再放 IFD，最后回填 IFD0 偏移。
    let mut tiff: Vec<u8> = vec![0x49, 0x49, 0x2A, 0x00, 0, 0, 0, 0];

    let make = b"Canon\0";
    let model = b"EOS R6\0";
    let software = b"Firmware 1.0\0";
    let offset = b"+08:00\0";
    let lat_rat = rationals(&[(31, 1), (13, 1), (30, 1)]);
    let lon_rat = rationals(&[(121, 1), (28, 1), (0, 1)]);

    let make_off = add_data(&mut tiff, make, 2);
    let model_off = add_data(&mut tiff, model, 2);
    let software_off = add_data(&mut tiff, software, 2);
    let offset_off = add_data(&mut tiff, offset, 2);
    let lat_off = add_data(&mut tiff, &lat_rat, 4);
    let lon_off = add_data(&mut tiff, &lon_rat, 4);

    // Exif IFD：OffsetTimeOriginal
    align(&mut tiff, 2);
    let exif_ifd_off = tiff.len() as u32;
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&entry(0x9011, 2, offset.len() as u32, off(offset_off)));
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // GPS IFD：纬度/经度及半球
    align(&mut tiff, 2);
    let gps_ifd_off = tiff.len() as u32;
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&entry(0x0001, 2, 2, inline_ascii(b"N\0")));
    tiff.extend_from_slice(&entry(0x0002, 5, 3, off(lat_off)));
    tiff.extend_from_slice(&entry(0x0003, 2, 2, inline_ascii(b"E\0")));
    tiff.extend_from_slice(&entry(0x0004, 5, 3, off(lon_off)));
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // IFD0：Make / Model / Software / ExifIFD / GPSIFD
    align(&mut tiff, 2);
    let ifd0_off = tiff.len() as u32;
    tiff.extend_from_slice(&5u16.to_le_bytes());
    tiff.extend_from_slice(&entry(0x010F, 2, make.len() as u32, off(make_off)));
    tiff.extend_from_slice(&entry(0x0110, 2, model.len() as u32, off(model_off)));
    tiff.extend_from_slice(&entry(0x0131, 2, software.len() as u32, off(software_off)));
    tiff.extend_from_slice(&entry(0x8769, 4, 1, off(exif_ifd_off)));
    tiff.extend_from_slice(&entry(0x8825, 4, 1, off(gps_ifd_off)));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff[4..8].copy_from_slice(&ifd0_off.to_le_bytes());

    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let payload_len = 2 + 6 + tiff.len();
    jpg.extend_from_slice(&(payload_len as u16).to_be_bytes());
    jpg.extend_from_slice(b"Exif\0\0");
    jpg.extend_from_slice(&tiff);
    jpg.extend_from_slice(&[0xFF, 0xD9]);
    jpg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_make_model_gps_and_offset_time() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("exif.jpg");
        std::fs::write(&p, sample_jpeg_with_exif()).unwrap();

        let m = extract(&p);
        assert_eq!(m.camera_make.as_deref(), Some("Canon"));
        assert_eq!(m.camera_model.as_deref(), Some("EOS R6"));
        assert_eq!(m.software.as_deref(), Some("Firmware 1.0"));
        assert_eq!(m.exif_offset_min, Some(8 * 60));
        assert!((m.gps_lat.unwrap() - 31.225).abs() < 1e-6);
        assert!((m.gps_lon.unwrap() - 121.466_666_67).abs() < 1e-6);
        assert!(!m.is_empty());
    }

    #[test]
    fn parse_offset_accepts_common_forms() {
        assert_eq!(parse_offset_min("+08:00"), Some(480));
        assert_eq!(parse_offset_min("-0530"), Some(-330));
        assert_eq!(parse_offset_min("+8"), Some(480));
        assert_eq!(parse_offset_min("Z"), Some(0));
        assert_eq!(parse_offset_min("garbage"), None);
        assert_eq!(parse_offset_min("+25:00"), None);
    }

    #[test]
    fn non_image_returns_empty_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("plain.jpg");
        std::fs::write(&p, b"not an image").unwrap();
        assert!(extract(&p).is_empty());
        assert!(extract(&dir.path().join("missing.jpg")).is_empty());
    }
}
