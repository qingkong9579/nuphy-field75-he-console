//! 图片 / GIF 灯效素材：解码、缩放到合适尺寸、按灯位采样。
//!
//! 支持静态图片（PNG / JPG / BMP）和动图（GIF 逐帧 + 帧延时）。
//! 帧会被限制到最多 [`MAX_FRAMES`] 帧、最大 [`MAX_W`]×[`MAX_H`] 像素，
//! 采样时按灯位归一化坐标做双线性插值。

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, RgbaImage};

/// 单帧最多保留的像素尺寸（宽 / 高上限）。
const MAX_W: u32 = 320;
const MAX_H: u32 = 240;
/// 动图最多保留的帧数。
const MAX_FRAMES: usize = 240;

#[derive(Clone, Debug)]
pub struct MediaFrame {
    pub w: u32,
    pub h: u32,
    /// RGB 像素（行优先），已按黑底合成掉 alpha。
    pub pixels: Vec<[u8; 3]>,
    pub delay_ms: u32,
}

#[derive(Clone, Debug)]
pub struct MediaAsset {
    pub frames: Vec<MediaFrame>,
    pub total_ms: u32,
    pub animated: bool,
}

pub fn load_media(path: &Path) -> Result<MediaAsset, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "gif" {
        load_gif(path)
    } else {
        let img = image::open(path).map_err(|e| format!("无法打开图片：{e}"))?;
        let frame = rgba_to_frame(&img.to_rgba8(), 0)?;
        Ok(MediaAsset { frames: vec![frame], total_ms: 0, animated: false })
    }
}

fn load_gif(path: &Path) -> Result<MediaAsset, String> {
    let file = File::open(path).map_err(|e| format!("无法打开 GIF：{e}"))?;
    let decoder = GifDecoder::new(BufReader::new(file)).map_err(|e| format!("GIF 解码失败：{e}"))?;
    let mut frames_out = Vec::new();
    let mut total_ms = 0u32;
    for (i, frame) in decoder.into_frames().enumerate() {
        if i >= MAX_FRAMES {
            break;
        }
        let frame = frame.map_err(|e| format!("GIF 帧解码失败：{e}"))?;
        let delay = frame.delay();
        let (num, den) = delay.numer_denom_ms();
        // GIF 延时单位是 1/100 秒；0 或异常小值按 80ms 处理，避免动画瞬间跳过。
        let mut ms = if den == 0 { 0 } else { num / den };
        if ms < 20 {
            ms = 80;
        }
        ms = ms.min(2000);
        let buffer = frame.into_buffer();
        frames_out.push(rgba_to_frame(&buffer, ms)?);
        total_ms = total_ms.saturating_add(ms);
    }
    if frames_out.is_empty() {
        return Err("GIF 里没有可用帧".into());
    }
    let animated = frames_out.len() > 1;
    Ok(MediaAsset { frames: frames_out, total_ms: total_ms.max(1), animated })
}

fn rgba_to_frame(rgba: &RgbaImage, delay_ms: u32) -> Result<MediaFrame, String> {
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err("图片尺寸为 0".into());
    }
    let scale = (MAX_W as f32 / w as f32)
        .min(MAX_H as f32 / h as f32)
        .min(1.0);
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    let resized = if nw != w || nh != h {
        image::imageops::resize(rgba, nw, nh, FilterType::Triangle)
    } else {
        rgba.clone()
    };
    let mut pixels = Vec::with_capacity((nw * nh) as usize);
    for px in resized.pixels() {
        let [r, g, b, a] = px.0;
        let a = a as f32 / 255.0;
        pixels.push([
            (r as f32 * a).round().clamp(0.0, 255.0) as u8,
            (g as f32 * a).round().clamp(0.0, 255.0) as u8,
            (b as f32 * a).round().clamp(0.0, 255.0) as u8,
        ]);
    }
    Ok(MediaFrame { w: nw, h: nh, pixels, delay_ms })
}

impl MediaAsset {
    /// 按经过的秒数取当前帧（动图循环；静图恒为第 0 帧）。
    pub fn frame_at(&self, sec: f32) -> &MediaFrame {
        if !self.animated || self.frames.len() == 1 || self.total_ms == 0 {
            return &self.frames[0];
        }
        let t = ((sec.max(0.0) * 1000.0) as u32) % self.total_ms;
        let mut acc = 0u32;
        for f in &self.frames {
            acc = acc.saturating_add(f.delay_ms.max(1));
            if t < acc {
                return f;
            }
        }
        &self.frames[0]
    }
}

/// 在归一化坐标 `(u, v)` 处对帧做双线性采样。`zoom > 1` 表示放大（居中裁切）。
pub fn sample_frame(frame: &MediaFrame, u: f32, v: f32, zoom: f32) -> [u8; 3] {
    let zoom = zoom.clamp(0.25, 4.0);
    let uu = (u - 0.5) / zoom + 0.5;
    let vv = (v - 0.5) / zoom + 0.5;
    if !(0.0..=1.0).contains(&uu) || !(0.0..=1.0).contains(&vv) {
        return [0, 0, 0];
    }
    let w = frame.w.max(1) as usize;
    let h = frame.h.max(1) as usize;
    let x = (uu as f32 * (w - 1) as f32).clamp(0.0, (w - 1) as f32);
    let y = (vv as f32 * (h - 1) as f32).clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let px = |xx: usize, yy: usize| frame.pixels.get(yy * w + xx).copied().unwrap_or([0, 0, 0]);
    let c00 = px(x0, y0);
    let c10 = px(x1, y0);
    let c01 = px(x0, y1);
    let c11 = px(x1, y1);
    let mut out = [0u8; 3];
    for i in 0..3 {
        let top = c00[i] as f32 * (1.0 - fx) + c10[i] as f32 * fx;
        let bot = c01[i] as f32 * (1.0 - fx) + c11[i] as f32 * fx;
        out[i] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// 饱和度调整：1.0 保持不变，<1 降低饱和度，>1 增强。
pub fn apply_saturation(c: [u8; 3], sat: f32) -> [u8; 3] {
    if (sat - 1.0).abs() < 0.01 {
        return c;
    }
    let r = c[0] as f32;
    let g = c[1] as f32;
    let b = c[2] as f32;
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    let sat = sat.clamp(0.0, 3.0);
    [
        (luma + (r - luma) * sat).clamp(0.0, 255.0) as u8,
        (luma + (g - luma) * sat).clamp(0.0, 255.0) as u8,
        (luma + (b - luma) * sat).clamp(0.0, 255.0) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_center_bilinear() {
        let frame = MediaFrame {
            w: 2,
            h: 2,
            pixels: vec![[0, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255]],
            delay_ms: 0,
        };
        let c = sample_frame(&frame, 0.5, 0.5, 1.0);
        // 四个角各占 1/4：红/绿/蓝都应约为 64
        assert!(c[0] > 50 && c[1] > 50 && c[2] > 50);
        assert_eq!(sample_frame(&frame, 0.0, 0.0, 1.0), [0, 0, 0]);
        // 缩小（zoom 0.5）时画面缩小到中央，四角落在图片外 → 黑
        assert_eq!(sample_frame(&frame, 0.0, 0.0, 0.5), [0, 0, 0]);
        // 放大（zoom 2）时左上角映射到图片的 1/4 处，仍在图片内
        assert_ne!(sample_frame(&frame, 0.0, 0.0, 2.0), [0, 0, 0]);
    }

    #[test]
    fn saturation_keeps_luma() {
        let c = apply_saturation([200, 100, 50], 0.0);
        assert_eq!(c[0], c[1]);
        assert_eq!(c[1], c[2]);
    }
}
