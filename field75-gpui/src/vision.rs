//! 屏幕视觉识别：三角洲行动（Delta Force）。
//!
//! **VALORANT（无畏契约）相关识别已屏蔽（2026-12-18，用户要求）**：不再监听 VALORANT 进程、
//! 不再创建 `ValorantDetector`、不再发 `valorant_*` 事件，界面也去掉了 VALORANT 页签。
//! `FIELD75_VISION_GAME=valorant`、`FIELD75_VISION_REPLAY`（valorant）、`FIELD75_VISION_PROBE`
//! 的 VALORANT 分支都会被拒绝并提示已屏蔽。下方 VALORANT 的检测代码与素材仅为单测/以后恢复保留。
//!
//! 和「屏幕同步」同一套只读桌面抓屏（GDI BitBlt），不读游戏内存、不注入、不联网。
//! 识别素材全部解自 MelGeek Hive 2.1.12 的 `lighting_resources`（见 `design-src/make_vision_assets.py`）：
//! - 三角洲行动：`game/deltaforce/icons/*.png` 5 个白色击杀反馈图标（kill / assist / knockdown /
//!   headshot_knockdown / headshot_kill）。
//!
//! 判定逻辑是「模板匹配 + 简单的亮度/颜色启发式」，不需要 ONNX Runtime 或 OCR：
//! - 三角洲行动：半分辨率找白色连通域 → 合并相邻碎块 → 紧包围盒归一化 → 与 5 个图标 alpha 形状做 NCC。
//!
//! 局限：阈值/ROI 来自 Hive 的 2560×1440 基准，实际命中率需要用
//! `FIELD75_VISION_PROBE=<截图>` 在真实截图上确认。`FIELD75_VISION_GAME=deltaforce|off` 可强制
//! 目标（默认按进程名 DeltaForceClient-Win64-Shipping.exe 自动选）。

use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::engine::{Hub, VisionStatus};

pub const BASE_W: usize = 2560;
pub const BASE_H: usize = 1440;

const HEROES_BIN: &[u8] = include_bytes!("../assets/vision/valorant/heroes.bin");
const HEROES_JSON: &[u8] = include_bytes!("../assets/vision/valorant/heroes.json");
const KILL_BIN: &[u8] = include_bytes!("../assets/vision/valorant/kill.bin");
const SPIKE_BIN: &[u8] = include_bytes!("../assets/vision/valorant/spike.bin");
const NUM_BIN: &[u8] = include_bytes!("../assets/vision/valorant/num.bin");
const DF_ICONS_BIN: &[u8] = include_bytes!("../assets/vision/deltaforce/icons.bin");
const DF_DETECTION_JSON: &str = include_str!("../assets/vision/deltaforce/detection.json");

const KILL_T: usize = 70; // 280×280 击杀区缩到 70×70 做模板匹配
const KILL_POINTS: usize = KILL_T * KILL_T;

// ---------------------------------------------------------------------------
// 帧与通用数学
// ---------------------------------------------------------------------------

/// 逻辑坐标固定 2560×1440（Hive HUD 基准），但帧缓冲保存**原生分辨率**（抓屏 BGRA 或探针 RGB）。
/// 需要像素时按逻辑坐标直接映射到原生缓冲（点采样最近邻；ROI 裁剪/灰度缩放用双线性直接采样），
/// 不再每帧把整屏双线性重采样到 2560×1440。
#[derive(Clone)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    buf: Vec<u8>,
    sw: usize,
    sh: usize,
    bgra: bool,
    /// HUD 等比缩放（按高 1440 基准）：VALORANT 在 2560×1600 实测为以「顶边中点」为中心等比放大
    /// `scale = sh/1440`（x' = sw/2 + (x-1280)*scale, y' = y*scale）。
    scale: f32,
}

impl Frame {
    pub fn from_bgra_2560(bgra: &[u8], sw: usize, sh: usize) -> Frame {
        Self::new(bgra.to_vec(), sw.max(1), sh.max(1), true)
    }
    pub fn from_rgb_2560(rgb: &[u8], sw: usize, sh: usize) -> Frame {
        Self::new(rgb.to_vec(), sw.max(1), sh.max(1), false)
    }
    fn new(buf: Vec<u8>, sw: usize, sh: usize, bgra: bool) -> Frame {
        Frame {
            w: BASE_W,
            h: BASE_H,
            buf,
            sw,
            sh,
            bgra,
            scale: sh as f32 / BASE_H as f32,
        }
    }
    #[inline]
    fn bpp(&self) -> usize {
        if self.bgra {
            4
        } else {
            3
        }
    }
    #[inline]
    fn native_rgb(&self, x: usize, y: usize) -> [u8; 3] {
        let o = (y * self.sw + x) * self.bpp();
        if self.bgra {
            [self.buf[o + 2], self.buf[o + 1], self.buf[o]]
        } else {
            [self.buf[o], self.buf[o + 1], self.buf[o + 2]]
        }
    }
    #[inline]
    fn native_luma(&self, x: usize, y: usize) -> f32 {
        let p = self.native_rgb(x, y);
        luma(p[0], p[1], p[2])
    }
    #[inline]
    fn map_x(&self, x: usize) -> usize {
        let v = self.sw as f32 * 0.5 + ((x as f32 + 0.5) - BASE_W as f32 * 0.5) * self.scale;
        v.floor().clamp(0.0, (self.sw - 1) as f32) as usize
    }
    #[inline]
    fn map_y(&self, y: usize) -> usize {
        let v = (y as f32 + 0.5) * self.scale;
        v.floor().clamp(0.0, (self.sh - 1) as f32) as usize
    }
    /// 逻辑坐标（2560×1440 像素索引）→ 最近邻原生像素。
    #[inline]
    fn rgb_at(&self, x: usize, y: usize) -> [u8; 3] {
        self.native_rgb(self.map_x(x), self.map_y(y))
    }
    /// 逻辑像素中心（lx / ly 为 `index + 0.5`）→ 原生连续坐标双线性采样（亮度）。
    #[inline]
    fn luma_logical_center(&self, lx: f32, ly: f32) -> f32 {
        let fx = self.sw as f32 * 0.5 + (lx - BASE_W as f32 * 0.5) * self.scale - 0.5;
        let fy = ly * self.scale - 0.5;
        self.sample_native_luma(fx, fy)
    }
    /// 逻辑像素中心 → 原生连续坐标双线性采样（RGB f32）。
    #[inline]
    fn rgb_logical_center(&self, lx: f32, ly: f32) -> [f32; 3] {
        let fx = self.sw as f32 * 0.5 + (lx - BASE_W as f32 * 0.5) * self.scale - 0.5;
        let fy = ly * self.scale - 0.5;
        self.sample_native_rgb(fx, fy)
    }
    #[inline]
    fn sample_native_luma(&self, fx: f32, fy: f32) -> f32 {
        let fx = fx.clamp(0.0, (self.sw - 1) as f32);
        let fy = fy.clamp(0.0, (self.sh - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.sw - 1);
        let y1 = (y0 + 1).min(self.sh - 1);
        let wx = fx - x0 as f32;
        let wy = fy - y0 as f32;
        let p00 = self.native_luma(x0, y0);
        let p10 = self.native_luma(x1, y0);
        let p01 = self.native_luma(x0, y1);
        let p11 = self.native_luma(x1, y1);
        let top = p00 + (p10 - p00) * wx;
        let bot = p01 + (p11 - p01) * wx;
        top + (bot - top) * wy
    }
    #[inline]
    fn sample_native_rgb(&self, fx: f32, fy: f32) -> [f32; 3] {
        let fx = fx.clamp(0.0, (self.sw - 1) as f32);
        let fy = fy.clamp(0.0, (self.sh - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.sw - 1);
        let y1 = (y0 + 1).min(self.sh - 1);
        let wx = fx - x0 as f32;
        let wy = fy - y0 as f32;
        let p00 = self.native_rgb(x0, y0);
        let p10 = self.native_rgb(x1, y0);
        let p01 = self.native_rgb(x0, y1);
        let p11 = self.native_rgb(x1, y1);
        let mut out = [0f32; 3];
        for c in 0..3 {
            let a = p00[c] as f32 + (p10[c] as f32 - p00[c] as f32) * wx;
            let b = p01[c] as f32 + (p11[c] as f32 - p01[c] as f32) * wx;
            out[c] = a + (b - a) * wy;
        }
        out
    }
    #[inline]
    fn luma_at(&self, x: usize, y: usize) -> f32 {
        let [r, g, b] = self.rgb_at(x, y);
        luma(r, g, b)
    }
    #[inline]
    fn luma_clamped(&self, x: i32, y: i32) -> f32 {
        let x = x.clamp(0, self.w as i32 - 1) as usize;
        let y = y.clamp(0, self.h as i32 - 1) as usize;
        self.luma_at(x, y)
    }
    /// 测试/合成帧写逻辑像素（仅 RGB 逻辑帧有效）。
    #[cfg_attr(not(test), allow(dead_code))]
    fn put_rgb(&mut self, x: usize, y: usize, c: [u8; 3]) {
        if self.bgra || self.sw != self.w || self.sh != self.h {
            return;
        }
        let o = (y * self.sw + x) * 3;
        self.buf[o] = c[0];
        self.buf[o + 1] = c[1];
        self.buf[o + 2] = c[2];
    }
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32
}

/// 归一化互相关（零均值、尺度无关），范围 -1..=1。
fn ncc(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    ncc_patch(a, n.max(1), b, n.max(1), n, 1)
}

fn ncc_patch(a: &[f32], a_stride: usize, b: &[f32], b_stride: usize, w: usize, h: usize) -> f32 {
    let n = w * h;
    if n == 0 {
        return 0.0;
    }
    let (mut ma, mut mb) = (0.0f32, 0.0f32);
    for y in 0..h {
        let ra = &a[y * a_stride..y * a_stride + w];
        let rb = &b[y * b_stride..y * b_stride + w];
        for x in 0..w {
            ma += ra[x];
            mb += rb[x];
        }
    }
    let inv = 1.0 / n as f32;
    ma *= inv;
    mb *= inv;
    let (mut cov, mut va, mut vb) = (0.0f32, 0.0f32, 0.0f32);
    for y in 0..h {
        let ra = &a[y * a_stride..y * a_stride + w];
        let rb = &b[y * b_stride..y * b_stride + w];
        for x in 0..w {
            let da = ra[x] - ma;
            let db = rb[x] - mb;
            cov += da * db;
            va += da * da;
            vb += db * db;
        }
    }
    if va < 1e-4 || vb < 1e-4 {
        return 0.0;
    }
    cov / (va.sqrt() * vb.sqrt())
}

fn mean(v: &[f32]) -> f32 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f32>() / v.len() as f32
    }
}

/// 以 (x,y) 为左上角取 w×h 亮度（越界补 0）。
fn region_luma(frame: &Frame, x: i32, y: i32, w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0f32; w * h];
    for yy in 0..h {
        let sy = y + yy as i32;
        if sy < 0 || sy >= frame.h as i32 {
            continue;
        }
        let ly = sy as f32 + 0.5;
        for xx in 0..w {
            let sx = x + xx as i32;
            if sx < 0 || sx >= frame.w as i32 {
                continue;
            }
            out[yy * w + xx] = frame.luma_logical_center(sx as f32 + 0.5, ly);
        }
    }
    out
}

/// 2× 下采样亮度：输出 (w/2)×(h/2)，每格取 2×2 平均。
fn downsample2(frame: &Frame, x: i32, y: i32, w: usize, h: usize) -> (usize, usize, Vec<f32>) {
    let (ow, oh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0f32; ow * oh];
    for yy in 0..oh {
        for xx in 0..ow {
            let mut s = 0.0;
            for dy in 0..2 {
                for dx in 0..2 {
                    s += frame.luma_clamped(x + (xx * 2 + dx) as i32, y + (yy * 2 + dy) as i32);
                }
            }
            out[yy * ow + xx] = s * 0.25;
        }
    }
    (ow, oh, out)
}

fn env_f32(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

/// 回合横幅文字判定（OCR 结果）：VICTORY / 胜 → true；DEFEAT / 败 → false。
fn classify_round_text(text: &str) -> Option<bool> {
    let up = text.to_ascii_uppercase();
    if up.contains("VICTORY")
        || up.contains("FLAWLESS")
        || up.contains("ACE")
        || text.contains('胜')
        || text.contains("团灭")
        || text.contains("王牌")
        || text.contains("千均")
        || text.contains("千钧")
    {
        Some(true)
    } else if up.contains("DEFEAT") || text.contains('败') {
        Some(false)
    } else {
        None
    }
}

/// 去掉空白后的 OCR 文本（Hive 对 OCR 结果做 simplified + remove spaces 再比对）。
fn strip_spaces(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 三角洲行动 OCR 关键字匹配（破解成功 / CRACKED 等，中英文任一命中）。
fn classify_df_ocr(cn: &str, en: &str, text: &str) -> bool {
    let raw = strip_spaces(text);
    if raw.is_empty() {
        return false;
    }
    raw.contains(cn) || raw.to_uppercase().contains(&en.to_uppercase())
}

/// 三角洲行动大厅判断（Hive 0x1400d1a70：含「游戏」/ 4 字以内以「开始」开头 / START / GAME）。
fn classify_df_lobby(text: &str) -> bool {
    let raw = strip_spaces(text);
    if raw.is_empty() {
        return false;
    }
    let up = raw.to_uppercase();
    raw.contains("游戏")
        || (raw.starts_with("开始") && raw.chars().count() <= 4)
        || up.contains("START")
        || up.contains("GAME")
}

/// 把受击弧线中心角（0°=正上、顺时针）映射成八个方向的中文名。
fn arc_dir_label(angle_deg: f32) -> &'static str {
    let a = angle_deg.rem_euclid(360.0);
    let idx = (((a + 22.5) / 45.0).floor() as usize) % 8;
    ["上", "右上", "右", "右下", "下", "左下", "左", "左上"][idx]
}

/// 把 ROI 裁剪并双线性缩放到 `tw×th` 灰度（0..255）。
fn resize_gray_roi(frame: &Frame, roi: &RoiCfg, tw: usize, th: usize) -> Vec<f32> {
    let (w, h) = (roi.width.max(1) as usize, roi.height.max(1) as usize);
    let xs: Vec<f32> = (0..tw)
        .map(|tx| roi.x as f32 + (tx as f32 + 0.5) * w as f32 / tw as f32)
        .collect();
    let ys: Vec<f32> = (0..th)
        .map(|ty| roi.y as f32 + (ty as f32 + 0.5) * h as f32 / th as f32)
        .collect();
    let mut out = vec![0f32; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            out[ty * tw + tx] = frame.luma_logical_center(xs[tx], ys[ty]);
        }
    }
    out
}

fn crop_rgb_roi(frame: &Frame, roi: &RoiCfg) -> Vec<u8> {
    let (w, h) = (roi.width.max(0) as usize, roi.height.max(0) as usize);
    let xs: Vec<f32> = (0..w).map(|x| roi.x as f32 + x as f32 + 0.5).collect();
    let ys: Vec<f32> = (0..h).map(|y| roi.y as f32 + y as f32 + 0.5).collect();
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let p = frame.rgb_logical_center(xs[x], ys[y]);
            let o = (y * w + x) * 3;
            out[o] = p[0].round().clamp(0.0, 255.0) as u8;
            out[o + 1] = p[1].round().clamp(0.0, 255.0) as u8;
            out[o + 2] = p[2].round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// ROI 缩放到 `tw×th` 的「白度」通道 = min(R,G,B)：白色数字亮，红色血条/皮肤/彩色背景被压暗。
#[allow(dead_code)] // 仅 VALORANT 血量路径使用；VALORANT 已屏蔽，保留给单测/以后恢复。
fn resize_whiteness_roi(frame: &Frame, roi: &RoiCfg, tw: usize, th: usize) -> Vec<f32> {
    let (w, h) = (roi.width.max(1) as usize, roi.height.max(1) as usize);
    let xs: Vec<f32> = (0..tw)
        .map(|tx| roi.x as f32 + (tx as f32 + 0.5) * w as f32 / tw as f32)
        .collect();
    let ys: Vec<f32> = (0..th)
        .map(|ty| roi.y as f32 + (ty as f32 + 0.5) * h as f32 / th as f32)
        .collect();
    let mut out = vec![0f32; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let p = frame.rgb_logical_center(xs[tx], ys[ty]);
            out[ty * tw + tx] = p[0].min(p[1]).min(p[2]);
        }
    }
    out
}

/// 三角洲行动 1280×720 基准矩形 → 2560×1440 ROI（×2）。
fn df_rect_roi(rect: (f32, f32, f32, f32)) -> RoiCfg {
    RoiCfg {
        x: (rect.0 * 2.0).round() as i32,
        y: (rect.1 * 2.0).round() as i32,
        width: (rect.2 * 2.0).round() as i32,
        height: (rect.3 * 2.0).round() as i32,
    }
}

/// 裁剪并 OCR 一个三角洲行动区域；返回（去空白文本，亮像素占比）。
/// 亮像素极少（没字）时直接跳过 OCR；Hive 规则表里还有 0.07 / 0.1 的 ink 门限，这里用更宽松的 0.008 预筛。
fn df_ocr_crop(frame: &Frame, rect: (f32, f32, f32, f32)) -> Result<(String, f32), String> {
    let roi = df_rect_roi(rect);
    let rgb = crop_rgb_roi(frame, &roi);
    let total = (roi.width.max(1) * roi.height.max(1)) as usize;
    let mut bright = 0usize;
    for px in rgb.chunks_exact(3) {
        let mx = px[0].max(px[1]).max(px[2]) as i32;
        let mn = px[0].min(px[1]).min(px[2]) as i32;
        let l = luma(px[0], px[1], px[2]);
        if l > 140.0 && mx - mn < 120 {
            bright += 1;
        }
    }
    let ratio = bright as f32 / total as f32;
    if ratio < 0.008 {
        return Ok((String::new(), ratio));
    }
    let text = crate::onnx_infer::ocr_text(&rgb, roi.width.max(1) as usize, roi.height.max(1) as usize)?;
    Ok((strip_spaces(&text), ratio))
}

// ---------------------------------------------------------------------------
// 素材包
// ---------------------------------------------------------------------------

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(d: &'a [u8]) -> Self {
        Self { d, p: 0 }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let e = self.p.checked_add(n)?;
        if e > self.d.len() {
            return None;
        }
        let s = &self.d[self.p..e];
        self.p = e;
        Some(s)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn str16(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        let s = String::from_utf8_lossy(self.take(n)?);
        Some(s.into_owned())
    }
}

/// 亮度模板（英雄技能图标 / Spike 图标），带 2× 粗匹配版本。
struct LumaTpl {
    w: usize,
    h: usize,
    luma: Vec<f32>,
    cw: usize,
    ch: usize,
    coarse: Vec<f32>,
}

impl LumaTpl {
    fn from_luma(w: usize, h: usize, luma: Vec<f32>) -> Self {
        let cw = (w / 2).max(1);
        let ch = (h / 2).max(1);
        let mut coarse = vec![0f32; cw * ch];
        for y in 0..ch {
            for x in 0..cw {
                let mut s = 0.0;
                let mut n = 0.0;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let (sx, sy) = (x * 2 + dx, y * 2 + dy);
                        if sx < w && sy < h {
                            s += luma[sy * w + sx];
                            n += 1.0;
                        }
                    }
                }
                coarse[y * cw + x] = if n > 0.0 { s / n } else { 0.0 };
            }
        }
        Self { w, h, luma, cw, ch, coarse }
    }
}

struct HeroTpl {
    name: String,
    skills: Vec<LumaTpl>,
}

#[derive(Clone, Deserialize)]
struct RoiCfg {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
#[derive(Deserialize)]
struct SkillIconCfg {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    block_width: i32,
}
#[derive(Deserialize, Default)]
struct KillCfg {
    #[serde(default)]
    kill_area: Option<RoiCfg>,
    #[allow(dead_code)]
    #[serde(default)]
    threshold: f32,
    #[serde(default)]
    min_diff: f32,
    #[serde(default)]
    max_diff: f32,
    #[serde(default)]
    trigger_frames: u32,
    #[serde(default)]
    cooldown_ms: u64,
}
#[derive(Deserialize)]
struct SpikeCfg {
    area: RoiCfg,
    #[serde(default)]
    #[allow(dead_code)]
    /// Hive 配置里是它自己模板响应的阈值（0.4）；我们改用「深红二值形状一致性」评分
    /// （默认 0.55），不再直接用这个数（两者量纲不同）。
    threshold: f32,
}
#[derive(Deserialize)]
struct RoundCfg {
    text_area: RoiCfg,
}
#[derive(Deserialize)]
struct HpCfg {
    area: RoiCfg,
}
#[derive(Deserialize)]
struct ValCfgRaw {
    skill_config: SkillCfgRaw,
    #[serde(default)]
    kill_config: Option<KillCfg>,
    #[serde(default)]
    spike_config: Option<SpikeCfg>,
    #[serde(default)]
    round_config: Option<RoundCfg>,
    #[serde(default)]
    hp_config: Option<HpCfg>,
}
#[derive(Deserialize)]
struct SkillCfgRaw {
    #[allow(dead_code)]
    heroes: Vec<HeroNameRaw>,
    skill_icon: SkillIconCfg,
}
#[derive(Deserialize)]
struct HeroNameRaw {
    #[allow(dead_code)]
    name: String,
}

struct KillTpl {
    pts: Vec<(i16, i16, f32)>,
    mean: f32,
    var: f32,
}

struct ValAssets {
    heroes: Vec<HeroTpl>,
    kill: Vec<KillTpl>,
    /// Spike 图标的红色掩码（裁到自身 bbox，用于按红色形状 IoU 匹配真实画面里 ~3× 大的红三角图标）。
    spike_mask: SpikeMask,
    /// HP 数字模板 0..9（Hive num/*.png 裁字形后 24×32 二值掩码）。
    hp_digits: Vec<Vec<f32>>,
    cfg: ValCfgRaw,
    kill_area: RoiCfg,
    spike_area: RoiCfg,
    hp_area: RoiCfg,
}

struct SpikeMask {
    w: usize,
    h: usize,
    mask: Vec<f32>,
}

struct DfIcon {
    name: &'static str,
    kind: &'static str,
    label: &'static str,
    alpha: Vec<f32>, // 64×64 紧包围盒归一化的 glyph 形状
}

struct DfAssets {
    icons: Vec<DfIcon>,
    /// 来自 Hive 二进制里 OCR 规则表（坐标是 1280×720 基准，运行时等比缩放到 2560×1440）。
    ocr_rules: Vec<DfOcrRule>,
    /// 大厅判断的 OCR 区域（1280×720 基准；来自 Hive 0x1400d2150 里的两个矩形）。
    lobby_rects: Vec<(f32, f32, f32, f32)>,
    rare_enabled: bool,
    rare_threshold: f32,
    rare_rearm: f32,
    rare_cooldown_ms: u64,
}

struct DfOcrRule {
    rect: (f32, f32, f32, f32),
    #[allow(dead_code)]
    min_ink: f32,
    kind: &'static str,
    label: &'static str,
    cn: &'static str,
    en: &'static str,
    cooldown_secs: u64,
}

static VAL_ASSETS: OnceLock<ValAssets> = OnceLock::new();
static DF_ASSETS: OnceLock<DfAssets> = OnceLock::new();

fn val_assets() -> &'static ValAssets {
    VAL_ASSETS.get_or_init(|| {
        // --- 英雄技能模板 ---
        let mut r = Reader::new(HEROES_BIN);
        assert_eq!(r.take(4), Some(&b"VH1\0"[..]), "heroes.bin magic");
        let n = r.u32().unwrap_or(0) as usize;
        let mut heroes = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.str16().unwrap_or_default();
            let mut skills = Vec::with_capacity(4);
            for _ in 0..4 {
                let w = r.u16().unwrap_or(0) as usize;
                let h = r.u16().unwrap_or(0) as usize;
                let rgb = r.take(w * h * 3).unwrap_or(&[]);
                // Hive 的 hero/*.png 是「白底黑图标」的负片，游戏里技能图标是「白图标 + 动态背景」；
                // 反转成白图标/黑底后，NCC 才能在真实游戏画面上匹配（实测 2560×1600 视频帧 0.93–0.97）。
                let l = rgb
                    .chunks_exact(3)
                    .map(|c| 255.0 - luma(c[0], c[1], c[2]))
                    .collect();
                skills.push(LumaTpl::from_luma(w, h, l));
            }
            heroes.push(HeroTpl { name, skills });
        }
        // --- 击杀徽章模板：70×70 RGBA → 掩码点的亮度 NCC ---
        let mut r = Reader::new(KILL_BIN);
        assert_eq!(r.take(4), Some(&b"VK1\0"[..]), "kill.bin magic");
        let kn = r.u32().unwrap_or(0) as usize;
        let mut kill = Vec::with_capacity(kn);
        for _ in 0..kn {
            let rgba = r.take(KILL_POINTS * 4).unwrap_or(&[]);
            let mut pts: Vec<(i16, i16, f32)> = Vec::new();
            for y in 0..KILL_T {
                for x in 0..KILL_T {
                    let o = (y * KILL_T + x) * 4;
                    // 只取几乎不透明的像素（alpha>160），避免半透明边缘在合成后偏暗拉低匹配分。
                    if o + 3 < rgba.len() && rgba[o + 3] > 160 && (x + y) % 2 == 0 {
                        pts.push((x as i16, y as i16, luma(rgba[o], rgba[o + 1], rgba[o + 2])));
                    }
                }
            }
            let vals: Vec<f32> = pts.iter().map(|p| p.2).collect();
            let mt = mean(&vals);
            let var = vals.iter().map(|v| (v - mt) * (v - mt)).sum::<f32>() / vals.len().max(1) as f32;
            kill.push(KillTpl { pts, mean: mt, var: var.max(1e-4) });
        }
        // --- Spike 图标（34×31 RGB）---
        let mut r = Reader::new(SPIKE_BIN);
        assert_eq!(r.take(4), Some(&b"VS1\0"[..]), "spike.bin magic");
        let sw = r.u32().unwrap_or(34) as usize;
        let sh = r.u32().unwrap_or(31) as usize;
        let rgb = r.take(sw * sh * 3).unwrap_or(&[]);
        let mut red = vec![0f32; sw * sh];
        let (mut minx, mut maxx, mut miny, mut maxy) = (sw, 0usize, sh, 0usize);
        for y in 0..sh {
            for x in 0..sw {
                let o = (y * sw + x) * 3;
                if o + 2 < rgb.len() {
                    let (rr, gg, bb) = (rgb[o] as f32, rgb[o + 1] as f32, rgb[o + 2] as f32);
                    // 只取「深红」像素（Hive spike 检测器也是把模板转成纯红掩码再用）：
                    // 实拍图标本体是饱和深红（R 高、G/B<90）；受伤红晕/低血量红边是粉红（G/B 高），
                    // 只留图标本体的红色骨架，红色背景才不会被当成图标的一部分。
                    if rr > 130.0 && gg < 90.0 && bb < 90.0 && rr - gg > 90.0 && rr - bb > 90.0 {
                        red[y * sw + x] = 1.0;
                        minx = minx.min(x);
                        maxx = maxx.max(x);
                        miny = miny.min(y);
                        maxy = maxy.max(y);
                    }
                }
            }
        }
        let (mw, mh) = ((maxx.saturating_sub(minx) + 1).max(1), (maxy.saturating_sub(miny) + 1).max(1));
        let mut mask = vec![0f32; mw * mh];
        for y in 0..mh {
            for x in 0..mw {
                mask[y * mw + x] = red[(miny + y) * sw + (minx + x)];
            }
        }
        let spike_mask = SpikeMask { w: mw, h: mh, mask };
        // --- HP 数字模板（白/粉红数字在 min(R,G,B) 阈值通道上做模板 IoU）---
        let mut nr = Reader::new(NUM_BIN);
        assert_eq!(nr.take(4), Some(&b"VN1\0"[..]), "num.bin magic");
        let nd = nr.take(1).map(|b| b[0] as usize).unwrap_or(0);
        let mut hp_digits = Vec::with_capacity(nd);
        for _ in 0..nd {
            let v: Vec<f32> = nr
                .take(24 * 32)
                .unwrap_or(&[])
                .iter()
                .map(|&b| if b > 0 { 1.0 } else { 0.0 })
                .collect();
            hp_digits.push(v);
        }
        // --- heroes.json 配置 ---
        let cfg: ValCfgRaw = serde_json::from_slice(HEROES_JSON).unwrap_or_else(|e| {
            panic!("heroes.json 解析失败：{e}");
        });
        let kill_area = cfg
            .kill_config
            .as_ref()
            .and_then(|c| c.kill_area.clone())
            .unwrap_or(RoiCfg { x: 1140, y: 1010, width: 280, height: 280 });
        let spike_area = cfg
            .spike_config
            .as_ref()
            .map(|c| RoiCfg { x: c.area.x, y: c.area.y, width: c.area.width, height: c.area.height })
            .unwrap_or(RoiCfg { x: 1225, y: 20, width: 110, height: 100 });
        let hp_area = cfg
            .hp_config
            .as_ref()
            .map(|c| RoiCfg { x: c.area.x, y: c.area.y, width: c.area.width, height: c.area.height })
            .unwrap_or(RoiCfg { x: 770, y: 1345, width: 100, height: 45 });
        ValAssets { heroes, kill, spike_mask, hp_digits, cfg, kill_area, spike_area, hp_area }
    })
}

fn df_assets() -> &'static DfAssets {
    DF_ASSETS.get_or_init(|| {
        let mut r = Reader::new(DF_ICONS_BIN);
        assert_eq!(r.take(4), Some(&b"DF1\0"[..]), "icons.bin magic");
        let n = r.u32().unwrap_or(0) as usize;
        let meta: [(&'static str, &'static str, &'static str); 5] = [
            ("kill", "deltaforce_kill", "击杀"),
            ("assist", "deltaforce_assist", "助攻"),
            ("knockdown", "deltaforce_knockdown", "击倒"),
            ("headshot_knockdown", "deltaforce_headshot_knockdown", "爆头击倒"),
            ("headshot_kill", "deltaforce_headshot_kill", "爆头击杀"),
        ];
        let mut icons = Vec::new();
        for _ in 0..n {
            let name = r.str16().unwrap_or_default();
            let raw = r.take(64 * 64).unwrap_or(&[]);
            let alpha: Vec<f32> = raw.iter().map(|&a| a as f32 / 255.0).collect();
            if let Some((nm, kind, label)) = meta.iter().find(|(nm, _, _)| *nm == name) {
                icons.push(DfIcon { name: nm, kind, label, alpha });
            }
        }
        let cfg: serde_json::Value =
            serde_json::from_str(DF_DETECTION_JSON).unwrap_or_else(|e| panic!("detection.json 解析失败：{e}"));
        let safe_cd = cfg
            .pointer("/cooldowns/safeUnlockedSeconds")
            .and_then(|v| v.as_u64())
            .unwrap_or(10);
        let extract_cd = cfg
            .pointer("/cooldowns/extractionSucceededSeconds")
            .and_then(|v| v.as_u64())
            .unwrap_or(10);
        let rare_enabled = cfg
            .pointer("/audio/rareLoot/enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let rare_threshold = cfg
            .pointer("/audio/rareLoot/threshold")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.8) as f32;
        let rare_rearm = cfg
            .pointer("/audio/rareLoot/rearmThreshold")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.4) as f32;
        let rare_cooldown_ms = (cfg
            .pointer("/audio/rareLoot/cooldownSeconds")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.5)
            * 1000.0) as u64;
        let ocr_rules = vec![
            // Hive 0x1400d10f0 的规则表（.data 0x1401b31c0）：x,y,w,h（720p 基准），阈值 0.07，类型 4
            DfOcrRule {
                rect: (742.0, 349.0, 147.0, 32.0),
                min_ink: 0.07,
                kind: "deltaforce_safe_unlocked",
                label: "破解成功",
                cn: "破解成功",
                en: "CRACKED",
                cooldown_secs: safe_cd,
            },
            // 下一项 64 字节：x,y,w,h，阈值 0.1，类型 5
            DfOcrRule {
                rect: (320.0, 266.0, 640.0, 122.0),
                min_ink: 0.1,
                kind: "deltaforce_extraction_succeeded",
                label: "撤离成功",
                cn: "撤离成功",
                en: "EXTRACTED",
                cooldown_secs: extract_cd,
            },
        ];
        // Hive 0x1400d2150 用这两个 720p 矩形做大厅 OCR（右上角/左上角小字），命中则暂停稀有物资音频。
        let lobby_rects = vec![(92.0, 29.0, 74.0, 35.0), (91.0, 18.0, 68.0, 29.0)];
        DfAssets {
            icons,
            ocr_rules,
            lobby_rects,
            rare_enabled,
            rare_threshold,
            rare_rearm,
            rare_cooldown_ms,
        }
    })
}

// ---------------------------------------------------------------------------
// 通用模板匹配
// ---------------------------------------------------------------------------

/// 在粗匹配（2× 下采样）里找模板最佳位置，返回 (NCC, coarse_dx, coarse_dy)。
fn best_coarse(slot: &[f32], sw: usize, sh: usize, tpl: &LumaTpl) -> (f32, usize, usize) {
    let cw = tpl.cw.min(sw);
    let ch = tpl.ch.min(sh);
    if cw == 0 || ch == 0 || slot.len() < sw * sh {
        return (-1.0, 0, 0);
    }
    let mut best = -2.0f32;
    let (mut bx, mut by) = (0usize, 0usize);
    for dy in 0..=(sh - ch) {
        for dx in 0..=(sw - cw) {
            let s = ncc_patch(&tpl.coarse, tpl.cw, &slot[dy * sw + dx..], sw, cw, ch);
            if s > best {
                best = s;
                bx = dx;
                by = dy;
            }
        }
    }
    (best, bx, by)
}

fn hero_refine(
    frame: &Frame,
    slot_x: i32,
    slot_y: i32,
    slot_w: usize,
    tpl: &LumaTpl,
    coarse_dx: usize,
    coarse_dy: usize,
) -> (f32, i32, i32) {
    let base_dx = (coarse_dx as i32) * 2;
    let base_dy = (coarse_dy as i32) * 2;
    let min_dx = -4i32;
    let max_dx = (slot_w as i32 - tpl.w as i32).max(-4) + 4;
    let cx = base_dx.clamp(min_dx, max_dx.max(min_dx));
    let cy = base_dy.clamp(-4, 4);
    let mut best = (-2.0f32, cx, cy);
    for dy in (cy - 3).max(-4)..=(cy + 3).min(4) {
        for dx in (cx - 5).max(min_dx)..=(cx + 5).min(max_dx.max(min_dx)) {
            let live = region_luma(frame, slot_x + dx, slot_y + dy, tpl.w, tpl.h);
            let s = ncc(&tpl.luma, &live);
            if s > best.0 {
                best = (s, dx, dy);
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// VALORANT
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct SlotTrack {
    /// 反转后的英雄模板（白图标/黑底），用于英雄锁定时的 NCC。
    tpl: Vec<f32>,
    /// 模板不透明字形像素（白图标）掩码；其余像素视为背景取样。
    glyph: Vec<bool>,
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    max_alpha: f32,
    ready: bool,
    up_frames: u32,
    down_frames: u32,
    last_emit: Instant,
    last_ncc: f32,
    last_alpha: f32,
}

impl SlotTrack {
    /// 图标不透明度估计：`(字形亮度均值 - 背景亮度均值) / (255 - 背景亮度均值)`。
    /// 图标是叠在 3D 场景上的白色 glyph，场景从亮墙变暗处时分子分母同步变化，alpha 基本不变；
    /// 真正释放技能后图标变暗/半透明，alpha 从 ~0.85 掉到 ~0.2（实测视频 sage C 栏 0.84→0.20）。
    fn glyph_alpha(live: &[f32], glyph: &[bool]) -> f32 {
        let (mut gs, mut gn, mut bs, mut bn) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for (i, &v) in live.iter().enumerate() {
            if glyph[i] {
                gs += v;
                gn += 1.0;
            } else {
                bs += v;
                bn += 1.0;
            }
        }
        if gn < 1.0 || bn < 1.0 {
            return 0.0;
        }
        let gm = gs / gn;
        let bm = bs / bn;
        (gm - bm) / (255.0 - bm).max(40.0)
    }

    fn new(tpl: &LumaTpl, frame: &Frame, x: i32, y: i32, now: Instant) -> Self {
        let live = region_luma(frame, x, y, tpl.w, tpl.h);
        let glyph: Vec<bool> = tpl.luma.iter().map(|&v| v > 100.0).collect();
        let alpha = Self::glyph_alpha(&live, &glyph);
        let nc = ncc(&tpl.luma, &live);
        Self {
            tpl: tpl.luma.clone(),
            glyph,
            w: tpl.w,
            h: tpl.h,
            x,
            y,
            max_alpha: alpha.max(0.1),
            ready: alpha > 0.55,
            up_frames: 0,
            down_frames: 0,
            last_emit: now.checked_sub(Duration::from_secs(5)).unwrap_or(now),
            last_ncc: nc,
            last_alpha: alpha,
        }
    }

    /// 返回 true 表示这一帧判定为「释放了技能」。
    fn update(&mut self, frame: &Frame, now: Instant) -> bool {
        let live = region_luma(frame, self.x, self.y, self.w, self.h);
        let alpha = Self::glyph_alpha(&live, &self.glyph);
        let nc = ncc(&self.tpl, &live);
        self.last_ncc = nc;
        self.last_alpha = alpha;
        self.max_alpha = (self.max_alpha * 0.997).max(alpha).max(0.1);
        // 绝对下限 0.55：未充能的终极技能图标本来就是暗灰（alpha≈0.2，且随场景/压缩抖动），
        // 只靠相对阈值会在暗图标上误判「变亮→再变暗 = 放技能」。
        let down = alpha < 0.70 * self.max_alpha;
        let up = alpha > 0.55 && alpha > 0.86 * self.max_alpha;
        if up {
            self.up_frames += 1;
            self.down_frames = 0;
            if self.up_frames >= 3 {
                self.ready = true;
            }
        } else if down {
            self.down_frames += 1;
            self.up_frames = 0;
            if self.down_frames >= 2
                && self.ready
                && now.saturating_duration_since(self.last_emit) >= Duration::from_millis(650)
            {
                self.last_emit = now;
                self.ready = false;
                self.down_frames = 0;
                return true;
            }
        } else {
            self.up_frames = 0;
            self.down_frames = 0;
        }
        false
    }
}

#[derive(Clone)]
struct HeroMatch {
    hero: usize,
    /// 每个技能槽的 (dx, dy, 匹配分)，相对 skill_icon ROI 左上角。
    slots: Vec<(i32, i32, f32)>,
    #[allow(dead_code)]
    score: f32,
}

#[derive(Clone, Debug)]
pub struct VisionEvent {
    pub kind: &'static str,
    pub label: String,
    pub duration: f32,
}

pub struct DetectionResult {
    pub events: Vec<VisionEvent>,
    pub detail: String,
}

struct ValorantDetector {
    hero: Option<usize>,
    slots: Vec<Option<SlotTrack>>,
    last_identify: Instant,
    identify_ms: u64,
    lost_frames: u32,
    hero_threshold: f32,
    // kill
    prev_kill: Option<Vec<f32>>,
    kill_streak: u32,
    last_kill: Instant,
    kill_threshold: f32,
    kill_cnn_threshold: f32,
    // hp（valorant_hp_e2e.onnx）
    hp: Option<u32>,
    hp_prev: Option<u32>,
    hp_low_armed: bool,
    hp_low_threshold: u32,
    last_hp_low: Instant,
    last_hp_event: Instant,
    last_hp_drop: Instant,
    // 受击方向弧线（Hive 默认 search_radius=410 / arc_thickness=10 / min_arc_points=600）
    arc_radius: f32,
    arc_thickness: f32,
    arc_min_points: usize,
    last_damage: Instant,
    // spike
    spike_score: f32,
    spike_present: u32,
    spike_armed: bool,
    /// 图标消失的起始时刻（连续 5s 看不到才重新武装，避免红晕/缺血瞬间的分数抖动重复触发）。
    spike_absent_since: Option<Instant>,
    last_spike: Instant,
    spike_threshold: f32,
    // round（PP-OCRv3 文字识别）
    round_candidate: Option<bool>,
    round_streak: u32,
    last_round: Instant,
    round_enabled: bool,
    round_next_ocr: Instant,
    round_ocr_ms: u64,
    round_last_text: String,
    /// ONNX 运行失败时记一条给界面（只记第一次）。
    onnx_note: Option<String>,
}

impl ValorantDetector {
    #[allow(dead_code)] // VALORANT 已屏蔽：仅单测里构造。
    fn new() -> Self {
        Self {
            hero: None,
            slots: Vec::new(),
            last_identify: Instant::now() - Duration::from_secs(5),
            identify_ms: env_f32("FIELD75_VISION_IDENTIFY_MS", 600.0).clamp(120.0, 5000.0) as u64,
            lost_frames: 0,
            hero_threshold: env_f32("FIELD75_VISION_HERO_THRESHOLD", 0.55).clamp(0.2, 0.95),
            prev_kill: None,
            kill_streak: 0,
            last_kill: Instant::now() - Duration::from_secs(5),
            kill_threshold: env_f32("FIELD75_VISION_KILL_THRESHOLD", 0.60).clamp(0.2, 0.98),
            kill_cnn_threshold: env_f32("FIELD75_VISION_KILL_CNN_THRESHOLD", 0.5).clamp(0.05, 0.99),
            hp: None,
            hp_prev: None,
            hp_low_armed: true,
            hp_low_threshold: env_f32("FIELD75_VISION_LOW_HP", 30.0).clamp(1.0, 100.0) as u32,
            last_hp_low: Instant::now() - Duration::from_secs(20),
            last_hp_event: Instant::now() - Duration::from_secs(5),
            last_hp_drop: Instant::now() - Duration::from_secs(5),
            arc_radius: env_f32("FIELD75_VISION_ARC_RADIUS", 410.0).clamp(60.0, 700.0),
            arc_thickness: env_f32("FIELD75_VISION_ARC_THICKNESS", 10.0).clamp(2.0, 60.0),
            arc_min_points: env_f32("FIELD75_VISION_ARC_MIN_POINTS", 600.0).clamp(20.0, 20000.0) as usize,
            last_damage: Instant::now() - Duration::from_secs(5),
            spike_score: 0.0,
            spike_present: 0,
            spike_armed: true,
            spike_absent_since: None,
            last_spike: Instant::now() - Duration::from_secs(20),
            // 这是「深红二值形状一致性」评分，不是 Hive 的模板响应 0.4：
            // 实拍图标 0.72–0.92（红晕叠加时最低 ~0.67），纯红块 0.34，取 0.55 分界。
            spike_threshold: env_f32("FIELD75_VISION_SPIKE_THRESHOLD", 0.55).clamp(0.1, 0.95),
            round_candidate: None,
            round_streak: 0,
            last_round: Instant::now() - Duration::from_secs(20),
            // 回合横幅用 Hive 的 PP-OCRv3 识别 VICTORY / DEFEAT（`FIELD75_VISION_ROUND=0` 可关）。
            round_enabled: std::env::var("FIELD75_VISION_ROUND").ok().as_deref() != Some("0"),
            round_next_ocr: Instant::now() - Duration::from_secs(1),
            round_ocr_ms: env_f32("FIELD75_VISION_ROUND_MS", 350.0).clamp(120.0, 3000.0) as u64,
            round_last_text: String::new(),
            onnx_note: None,
        }
    }

    fn hero_name(&self, idx: usize) -> String {
        val_assets().heroes[idx].name.clone()
    }

    /// 在四格技能栏里匹配英雄：先全英雄粗匹配求和，再对最优英雄四格做全分辨率细化。
    fn identify(&self, frame: &Frame) -> Option<HeroMatch> {
        let a = val_assets();
        let sc = &a.cfg.skill_config.skill_icon;
        let sw = (sc.width / 2).max(1) as usize;
        let sh = (sc.height / 2).max(1) as usize;
        let mut slot_coarse: Vec<Vec<f32>> = Vec::with_capacity(4);
        for i in 0..4usize {
            let sx = sc.x + i as i32 * sc.block_width;
            let (_, _, c) = downsample2(frame, sx, sc.y, sc.width as usize, sc.height as usize);
            slot_coarse.push(c);
        }
        let mut best = (0usize, -2.0f32);
        for (hi, hero) in a.heroes.iter().enumerate() {
            if hero.skills.len() < 4 {
                continue;
            }
            let mut total = 0.0;
            for i in 0..4usize {
                let (s, _, _) = best_coarse(&slot_coarse[i], sw, sh, &hero.skills[i]);
                total += s;
            }
            let avg = total / 4.0;
            if avg > best.1 {
                best = (hi, avg);
            }
        }
        if best.1 < self.hero_threshold {
            return None;
        }
        let hero = &a.heroes[best.0];
        let mut slots = Vec::with_capacity(4);
        let mut full_sum = 0.0;
        for i in 0..4usize {
            let sx = sc.x + i as i32 * sc.block_width;
            let (_, cdx, cdy) = best_coarse(&slot_coarse[i], sw, sh, &hero.skills[i]);
            let (fs, fdx, fdy) = hero_refine(frame, sx, sc.y, sc.width as usize, &hero.skills[i], cdx, cdy);
            if fs < 0.30 {
                return None;
            }
            full_sum += fs;
            slots.push((fdx, fdy, fs));
        }
        if full_sum / 4.0 < self.hero_threshold * 0.7 {
            return None;
        }
        Some(HeroMatch { hero: best.0, slots, score: best.1 })
    }

    fn set_hero(&mut self, hm: HeroMatch, frame: &Frame, now: Instant) {
        let a = val_assets();
        let sc = &a.cfg.skill_config.skill_icon;
        let hero = &a.heroes[hm.hero];
        let mut slots = Vec::with_capacity(4);
        for i in 0..4usize {
            let sx = sc.x + i as i32 * sc.block_width;
            if let Some(&(dx, dy, _)) = hm.slots.get(i) {
                slots.push(Some(SlotTrack::new(&hero.skills[i], frame, sx + dx, sc.y + dy, now)));
            } else {
                slots.push(None);
            }
        }
        self.slots = slots;
        self.hero = Some(hm.hero);
        self.lost_frames = 0;
    }

    fn kill_cfg(&self) -> (f32, f32, u32, u64) {
        let kc = val_assets().cfg.kill_config.as_ref();
        let min_diff = kc.map(|c| c.min_diff).filter(|v| *v > 0.0).unwrap_or(8.0);
        let max_diff = kc.map(|c| c.max_diff).filter(|v| *v > 0.0).unwrap_or(80.0);
        let trigger = kc.map(|c| c.trigger_frames).filter(|v| *v > 0).unwrap_or(2);
        let cooldown = kc.map(|c| c.cooldown_ms).filter(|v| *v > 0).unwrap_or(1500);
        (min_diff, max_diff, trigger, cooldown)
    }

    /// 击杀区 280×280 → 70×70 平均亮度。
    fn kill_luma(&self, frame: &Frame) -> Vec<f32> {
        let area = &val_assets().kill_area;
        let cell = (area.width / KILL_T as i32).max(1);
        let mut out = vec![0f32; KILL_POINTS];
        for y in 0..KILL_T {
            for x in 0..KILL_T {
                let mut s = 0.0;
                for dy in 0..cell {
                    for dx in 0..cell {
                        s += frame.luma_clamped(area.x + x as i32 * cell + dx, area.y + y as i32 * cell + dy);
                    }
                }
                out[y * KILL_T + x] = s / (cell * cell) as f32;
            }
        }
        out
    }

    fn best_kill_match(&self, roi: &[f32]) -> (f32, usize) {
        let a = val_assets();
        let mut best = (-2.0f32, 0usize);
        for (ti, tpl) in a.kill.iter().enumerate() {
            let n = tpl.pts.len();
            if n < 12 {
                continue;
            }
            let inv = 1.0 / n as f32;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let (mut sum, mut sum2, mut cov) = (0.0f32, 0.0f32, 0.0f32);
                    for &(px, py, tl) in &tpl.pts {
                        let x = (px as i32 + dx).clamp(0, KILL_T as i32 - 1) as usize;
                        let y = (py as i32 + dy).clamp(0, KILL_T as i32 - 1) as usize;
                        let l = roi[y * KILL_T + x];
                        sum += l;
                        sum2 += l * l;
                        cov += l * tl;
                    }
                    let m = sum * inv;
                    let var = (sum2 * inv - m * m).max(0.0);
                    if var < 1e-4 {
                        continue;
                    }
                    let cov = cov * inv - m * tpl.mean;
                    let s = cov / (var.sqrt() * tpl.var.sqrt());
                    if s > best.0 {
                        best = (s, ti);
                    }
                }
            }
        }
        best
    }

    fn spike_step(&self, frame: &Frame) -> f32 {
        let a = val_assets();
        let area = &a.spike_area;
        let (w, h) = (area.width.max(1) as usize, area.height.max(1) as usize);
        let mut mask = vec![false; w * h];
        let mut count = 0usize;
        for y in 0..h {
            for x in 0..w {
                let p = frame.rgb_logical_center(area.x as f32 + x as f32 + 0.5, area.y as f32 + y as f32 + 0.5);
                // 与模板掩码同一套「深红」阈值：受伤红晕/红色技能/红背景是粉红或半透明红，
                // 进不来；只有图标本体的饱和深红保留。
                if p[0] > 130.0 && p[1] < 90.0 && p[2] < 90.0 && p[0] - p[1] > 90.0 && p[0] - p[2] > 90.0 {
                    mask[y * w + x] = true;
                    count += 1;
                }
            }
        }
        let frac = count as f32 / (w * h).max(1) as f32;
        if frac < 0.08 {
            return 0.0;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0usize, h, 0usize);
        for y in 0..h {
            for x in 0..w {
                if mask[y * w + x] {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
        }
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        // 实拍 Spikes 图标几乎铺满整个顶部 ROI（1600p：~106×96 / ROI 110×100）。
        // 红条、红色横幅这类只占 ROI 一部分的东西直接拒绝。
        if (bw as f32) < w as f32 * 0.55 || (bh as f32) < h as f32 * 0.55 {
            return 0.0;
        }
        let ar = bw as f32 / bh as f32;
        if !(0.80..=1.35).contains(&ar) {
            return 0.0;
        }
        let sm = &a.spike_mask;
        // 二值一致性（red / non-red 都对上才算）：全红 ROI 只能得到
        // 「模板红色占比」≈ 0.34（深红掩码 32×30 的填充率），实拍图标 0.72–0.92。
        // 旧的 IoU 只看红色部分，纯红块也能拿 0.48 ≥ 阈值 0.4 —— 红晕一闪就误报。
        let mut agree = 0.0f32;
        let mut total = 0.0f32;
        for ty in 0..sm.h {
            for tx in 0..sm.w {
                let sx = x0 + (((tx as f32 + 0.5) * bw as f32 / sm.w as f32) as usize).min(bw - 1);
                let sy = y0 + (((ty as f32 + 0.5) * bh as f32 / sm.h as f32) as usize).min(bh - 1);
                let live = mask[sy * w + sx];
                let tmpl = sm.mask[ty * sm.w + tx] > 0.5;
                if live == tmpl {
                    agree += 1.0;
                }
                total += 1.0;
            }
        }
        if total > 0.0 { agree / total } else { 0.0 }
    }

    fn onnx_broken(&self) -> bool {
        self.onnx_note.is_some()
    }

    fn note_onnx(&mut self, e: String) {
        if self.onnx_note.is_none() {
            eprintln!("[vision] ONNX 不可用，回退到模板/启发式：{e}");
            self.onnx_note = Some(e);
        }
    }

    /// 击杀区 280×280 → 128×128 灰度（0..1）→ Hive 的 `kill_detector.onnx` → 概率（sigmoid 后）。
    fn kill_cnn_prob(&mut self, frame: &Frame) -> Option<f32> {
        if self.onnx_broken() {
            return None;
        }
        let g = resize_gray_roi(frame, &val_assets().kill_area, 128, 128);
        let v: Vec<f32> = g.iter().map(|&x| x / 255.0).collect();
        match crate::onnx_infer::kill_score(&v) {
            Ok(p) => Some(p),
            Err(e) => {
                self.note_onnx(e);
                None
            }
        }
    }

    /// 血量：HP HUD 区（100×45）→ 32×64 灰度（0..1）→ Hive 的 `valorant_hp_e2e.onnx`，三位数字头解码 HP。
    /// - HP 变化（≥300ms 间隔）→ `valorant_hp`（「HP 100 ↓ 85」）；
    /// - HP 掉到阈值以下（默认 30）→ `valorant_low_health`（8 秒冷却，回到 40+ 或离开对局重新武装）。
    /// HP 数字读取（Hive `num/0..9.png` 模板 + 布局校验；ONNX HP 模型作为兜底）：
    /// 取 `min(R,G,B)` 白度通道在 205 阈值分割（正常白字与低血量粉红字都能过，皮肤/红血条/场景被压掉），
    /// 8 连通域 → 高度 38..46 的数字块 → 归一到 24×32 与 0..9 模板 IoU（≥0.72）→ 按数字槽位（1/2/3 位居中）校验。
    /// 遮挡/动态背景导致无法可靠读出时返回 `None`，调用方保持上一次 HP，避免 ONNX 模型在真实画面上误读 1/5/6。
    fn read_hp_digits(&self, frame: &Frame) -> Option<u32> {
        let a = val_assets();
        let roi = &a.hp_area;
        let (w, h) = (roi.width.max(1) as usize, roi.height.max(1) as usize);
        if w < 60 || h < 30 {
            return None;
        }
        let mut mask = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let p = frame.rgb_logical_center(
                    roi.x as f32 + x as f32 + 0.5,
                    roi.y as f32 + y as f32 + 0.5,
                );
                mask[y * w + x] = p[0].min(p[1]).min(p[2]) > 205.0;
            }
        }
        let mut seen = vec![false; w * h];
        let mut digits: Vec<(usize, usize, f32)> = Vec::new(); // (x0, digit, iou)
        for sy in 0..h {
            for sx in 0..w {
                let start = sy * w + sx;
                if !mask[start] || seen[start] {
                    continue;
                }
                let mut stack = vec![start];
                seen[start] = true;
                let mut cm = vec![false; w * h];
                let (mut x0, mut x1, mut y0, mut y1) = (sx, sx, sy, sy);
                let mut area = 0usize;
                while let Some(p) = stack.pop() {
                    let (px, py) = (p % w, p / w);
                    cm[p] = true;
                    area += 1;
                    x0 = x0.min(px);
                    x1 = x1.max(px);
                    y0 = y0.min(py);
                    y1 = y1.max(py);
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = px as i32 + dx;
                            let ny = py as i32 + dy;
                            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                                continue;
                            }
                            let ni = ny as usize * w + nx as usize;
                            if mask[ni] && !seen[ni] {
                                seen[ni] = true;
                                stack.push(ni);
                            }
                        }
                    }
                }
                let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
                if area < 150 || !(38..=46).contains(&bh) || !(8..=31).contains(&bw) {
                    continue;
                }
                // 归一化到 24×32（2×2 子采样，阈值 0.5）
                let mut norm = vec![false; 24 * 32];
                for ty in 0..32 {
                    for tx in 0..24 {
                        let mut sum = 0u32;
                        for oy in 0..2 {
                            for ox in 0..2 {
                                let fx = x0 as f32
                                    + ((tx as f32 + (ox as f32 + 0.5) / 2.0) * bw as f32 / 24.0);
                                let fy = y0 as f32
                                    + ((ty as f32 + (oy as f32 + 0.5) / 2.0) * bh as f32 / 32.0);
                                let ix = (fx.floor() as isize).clamp(0, w as isize - 1) as usize;
                                let iy = (fy.floor() as isize).clamp(0, h as isize - 1) as usize;
                                if cm[iy * w + ix] {
                                    sum += 1;
                                }
                            }
                        }
                        norm[ty * 24 + tx] = sum >= 2;
                    }
                }
                let mut best = (0.0f32, 0usize);
                for (d, tm) in a.hp_digits.iter().enumerate() {
                    if tm.len() != 24 * 32 {
                        continue;
                    }
                    let (mut inter, mut union) = (0.0f32, 0.0f32);
                    for i in 0..24 * 32 {
                        let lv = norm[i];
                        let tv = tm[i] > 0.5;
                        if lv || tv {
                            union += 1.0;
                            if lv && tv {
                                inter += 1.0;
                            }
                        }
                    }
                    let iou = if union > 0.0 { inter / union } else { 0.0 };
                    if iou > best.0 {
                        best = (iou, d);
                    }
                }
                if best.0 >= 0.72 {
                    digits.push((x0, best.1, best.0));
                }
            }
        }
        digits.sort_by_key(|d| d.0);
        let xs: Vec<usize> = digits.iter().map(|d| d.0).collect();
        let layout_ok = match xs.len() {
            1 => (28..=44).contains(&xs[0]),
            2 => (14..=30).contains(&xs[0]) && (45..=62).contains(&xs[1]),
            3 => {
                (0..=14).contains(&xs[0])
                    && (26..=42).contains(&xs[1])
                    && (56..=74).contains(&xs[2])
            }
            _ => false,
        };
        if !layout_ok {
            return None;
        }
        let mut val = 0u32;
        for d in &digits {
            val = val * 10 + d.1 as u32;
        }
        (val <= 100).then_some(val)
    }

    fn hp_step(&mut self, frame: &Frame, now: Instant) -> Vec<VisionEvent> {
        let mut events = Vec::new();
        if self.onnx_broken() {
            return events;
        }
        let tpl_hp = self.read_hp_digits(frame);
        let g = resize_gray_roi(frame, &val_assets().hp_area, 64, 32);
        let v: Vec<f32> = g.iter().map(|&x| x / 255.0).collect();
        let onnx_hp = match crate::onnx_infer::hp_raw(&v) {
            Ok(raw) => crate::onnx_infer::hp_decode(&raw),
            Err(e) => {
                self.note_onnx(e);
                return events;
            }
        };
        // 模板读数优先；模板读不出（手/特效遮挡、数字粘连）时：
        // - 没有历史值或 ONNX 与历史一致 → 用 ONNX；
        // - 否则保持上一个稳定 HP（不把 ONNX 的 1/5/6 误读当成血量变化）。
        let hp = match tpl_hp {
            Some(v) => Some(v),
            None => match onnx_hp {
                Some(v) if self.hp.is_none() || self.hp == Some(v) => Some(v),
                _ => self.hp,
            },
        };
        self.hp = hp;
        if let Some(hp) = hp {
            if hp > 0 && hp <= 100 {
                if let Some(prev) = self.hp_prev {
                    if hp < prev {
                        self.last_hp_drop = now;
                    }
                    if prev != hp
                        && now.saturating_duration_since(self.last_hp_event) >= Duration::from_millis(300)
                    {
                        self.last_hp_event = now;
                        let arrow = if hp < prev { "↓" } else { "↑" };
                        events.push(VisionEvent {
                            kind: "valorant_hp",
                            label: format!("HP {prev} {arrow} {hp}"),
                            duration: 0.9,
                        });
                    }
                }
            }
            self.hp_prev = Some(hp);
            if hp > 0 && hp <= self.hp_low_threshold {
                if self.hp_low_armed
                    && now.saturating_duration_since(self.last_hp_low) >= Duration::from_secs(8)
                {
                    self.hp_low_armed = false;
                    self.last_hp_low = now;
                    events.push(VisionEvent {
                        kind: "valorant_low_health",
                        label: format!("血量过低 · HP {hp}"),
                        duration: 1.4,
                    });
                }
            } else if hp > self.hp_low_threshold + 10 {
                self.hp_low_armed = true;
            }
        } else {
            self.hp_prev = None;
            self.hp_low_armed = true;
        }
        events
    }

    /// 受击方向弧线：屏幕中心环形带（半径 search_radius ± thickness/2）里找亮红像素，按 1° 分桶
    /// （0°=正上、顺时针），连续弧段的像素数 ≥ min_arc_points 即认为出现受击指示，返回 (中心角, 像素数)。
    /// 参数默认值来自 Hive：search_radius=410、arc_thickness=10、min_arc_points=600；
    /// Hive 用 OpenCV 拟合圆弧，这里用环带红色像素直方图近似（未在真实对局校准）。
    fn damage_arc(&self, frame: &Frame) -> Option<(f32, usize)> {
        // 逻辑坐标（2560×1440）：Frame 会把逻辑圆心/半径映射到原生屏幕中心与等比缩放后的圆。
        let cx = BASE_W as f32 * 0.5;
        let cy = BASE_H as f32 * 0.5;
        let r_out = self.arc_radius + self.arc_thickness * 0.5;
        let r_in = (self.arc_radius - self.arc_thickness * 0.5).max(1.0);
        let (ri2, ro2) = (r_in * r_in, r_out * r_out);
        let x0 = (cx - r_out).floor().max(0.0) as i32;
        let x1 = (cx + r_out).ceil().min(BASE_W as f32 - 1.0) as i32;
        let y0 = (cy - r_out).floor().max(0.0) as i32;
        let y1 = (cy + r_out).ceil().min(BASE_H as f32 - 1.0) as i32;
        let mut bins = [0u32; 360];
        for y in y0..=y1 {
            let dy = y as f32 - cy;
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let d2 = dx * dx + dy * dy;
                if d2 < ri2 || d2 > ro2 {
                    continue;
                }
                let [r, g, b] = frame.rgb_at(x as usize, y as usize);
                let (rr, gg, bb) = (r as i32, g as i32, b as i32);
                if rr > 135 && rr - gg > 45 && rr - bb > 35 {
                    let ang = dx.atan2(-dy).to_degrees();
                    let idx = ang.round().rem_euclid(360.0) as usize;
                    bins[idx] += 1;
                }
            }
        }
        let mut best = (0usize, 0usize, 0usize); // points, span, start
        let mut visited = [false; 360];
        for start in 0..360 {
            if bins[start] == 0 || visited[start] {
                continue;
            }
            let mut s = start;
            let mut guard = 0;
            while bins[(s + 359) % 360] > 0 && guard < 360 {
                s = (s + 359) % 360;
                guard += 1;
            }
            if visited[s] {
                continue;
            }
            let mut pts = 0usize;
            let mut span = 0usize;
            let mut gap = 0usize;
            while span < 360 {
                let idx = (s + span) % 360;
                if bins[idx] > 0 {
                    pts += bins[idx] as usize;
                    gap = 0;
                    visited[idx] = true;
                } else {
                    gap += 1;
                    if gap > 2 {
                        break;
                    }
                }
                span += 1;
            }
            if pts > best.0 {
                best = (pts, span, s);
            }
        }
        let (pts, span, s) = best;
        if pts < self.arc_min_points || span == 0 {
            return None;
        }
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for k in 0..span {
            let idx = (s + k) % 360;
            let w = bins[idx] as f32;
            if w > 0.0 {
                let th = (idx as f32).to_radians();
                sx += th.sin() * w;
                sy += th.cos() * w;
            }
        }
        let angle = sx.atan2(sy).to_degrees().rem_euclid(360.0);
        Some((angle, pts))
    }

    /// 回合胜负：`round_config.text_area` → Hive 的 PP-OCRv3 rec → 关键字（VICTORY / DEFEAT / 胜 / 败）。
    /// OCR 按 `FIELD75_VISION_ROUND_MS`（默认 350ms）节流；同一结论连续 2 次才发，8 秒冷却。
    fn round_ocr_step(&mut self, frame: &Frame, now: Instant) -> Option<VisionEvent> {
        if !self.round_enabled || self.onnx_broken() {
            return None;
        }
        if now.saturating_duration_since(self.round_next_ocr) < Duration::from_millis(self.round_ocr_ms) {
            return None;
        }
        self.round_next_ocr = now;
        let a = val_assets();
        let rc = a.cfg.round_config.as_ref()?;
        let roi = &rc.text_area;
        let rgb = crop_rgb_roi(frame, roi);
        let mut text = match crate::onnx_infer::ocr_text(&rgb, roi.width.max(1) as usize, roi.height.max(1) as usize) {
            Ok(t) => t,
            Err(e) => {
                self.note_onnx(e);
                return None;
            }
        };
        let mut verdict = classify_round_text(&text);
        if verdict.is_none() {
            // 16:10 实测：回合横幅（VICTORY / 力克千钧等）比 Hive text_area 宽，必要时用更宽的区域再 OCR 一次。
            let wide = RoiCfg { x: 1020, y: 195, width: 520, height: 170 };
            let rgb2 = crop_rgb_roi(frame, &wide);
            match crate::onnx_infer::ocr_text(&rgb2, wide.width as usize, wide.height as usize) {
                Ok(t) => {
                    let v = classify_round_text(&t);
                    if v.is_some() {
                        text = t;
                        verdict = v;
                    }
                }
                Err(e) => {
                    self.note_onnx(e);
                    return None;
                }
            }
        }
        if text != self.round_last_text {
            if !text.is_empty() {
                eprintln!("[vision] round OCR: {text:?}");
            }
            self.round_last_text = text.clone();
        }
        match verdict {
            Some(win) => {
                if self.round_candidate == Some(win) {
                    self.round_streak += 1;
                } else {
                    self.round_candidate = Some(win);
                    self.round_streak = 1;
                }
                if self.round_streak >= 2
                    && now.saturating_duration_since(self.last_round) >= Duration::from_secs(8)
                {
                    self.last_round = now;
                    self.round_streak = 0;
                    // 回合结束：清空英雄/技能基线，避免购买阶段图标整体变暗被当成技能释放，并重新识别英雄。
                    self.hero = None;
                    self.slots.clear();
                    self.lost_frames = 0;
                    self.last_identify = now.checked_sub(Duration::from_millis(700)).unwrap_or(now);
                    let (kind, label) = if win {
                        ("valorant_win", "回合胜利")
                    } else {
                        ("valorant_lose", "回合失败")
                    };
                    return Some(VisionEvent { kind, label: label.into(), duration: 1.8 });
                }
            }
            None => {
                self.round_candidate = None;
                self.round_streak = 0;
            }
        }
        None
    }

    fn detect(&mut self, frame: &Frame, now: Instant) -> DetectionResult {
        let mut events = Vec::new();

        // ---- 英雄识别 / 技能 ----
        if self.hero.is_none()
            && now.saturating_duration_since(self.last_identify) >= Duration::from_millis(self.identify_ms)
        {
            self.last_identify = now;
            if let Some(hm) = self.identify(frame) {
                self.set_hero(hm, frame, now);
            }
        }
        let mut detail = match self.hero {
            Some(h) => format!("VALORANT · 英雄 {} · 技能监控中", self.hero_name(h)),
            None => String::from("VALORANT · 正在识别英雄…"),
        };
        if let Some(hidx) = self.hero {
            let hero_name = self.hero_name(hidx);
            let mut ncc_sum = 0.0f32;
            let mut n_slots = 0u32;
            let mut emitted = Vec::new();
            for (i, slot) in self.slots.iter_mut().enumerate() {
                if let Some(s) = slot {
                    ncc_sum += s.last_ncc;
                    n_slots += 1;
                    if s.update(frame, now) {
                        emitted.push(i);
                    }
                }
            }
            // 同一帧多个技能槽同时变化 = 回合结束/购买阶段 HUD 整体变暗，不是释放技能。
            if emitted.len() == 1 {
                let i = emitted[0];
                events.push(VisionEvent {
                    kind: "valorant_skill",
                    label: format!("{hero_name} · 技能 {}", i + 1),
                    duration: 0.8,
                });
            }
            if n_slots > 0 && (ncc_sum / n_slots as f32) < 0.22 {
                self.lost_frames += 1;
                if self.lost_frames >= 25 {
                    self.hero = None;
                    self.slots.clear();
                    self.lost_frames = 0;
                    self.last_identify = now;
                    detail = "VALORANT · 英雄丢失，重新识别…".into();
                }
            } else {
                self.lost_frames = 0;
            }
        }

        // ---- 击杀（帧差门控 + 徽章模板）----
        let roi = self.kill_luma(frame);
        let (min_diff, max_diff, trigger, cooldown) = self.kill_cfg();
        let diff = match &self.prev_kill {
            Some(prev) => {
                let mut s = 0.0f32;
                for i in 0..KILL_POINTS {
                    s += (roi[i] - prev[i]).abs();
                }
                s / KILL_POINTS as f32
            }
            None => 255.0,
        };
        self.prev_kill = Some(roi);
        let changed = diff >= min_diff && diff <= max_diff;
        if changed || self.kill_streak > 0 {
            let roi = self.prev_kill.clone().unwrap_or_default();
            let (score, _ti) = self.best_kill_match(&roi);
            let cnn = self.kill_cnn_prob(frame);
            // Hive kill_detector.onnx（泛化未收录的击杀徽章皮肤）；模板命中时也要求 CNN 不强烈否认，
            // 以排除画面/控件里恰好像徽章亮块的误匹配（视频回放里 12.0s 控件条曾骗过模板）。
            let hit = match cnn {
                Some(p) => (score >= self.kill_threshold && p >= 0.05) || p >= self.kill_cnn_threshold,
                None => score >= self.kill_threshold,
            };
            if hit {
                self.kill_streak += 1;
                if self.kill_streak >= trigger
                    && now.saturating_duration_since(self.last_kill) >= Duration::from_millis(cooldown)
                {
                    self.last_kill = now;
                    self.kill_streak = 0;
                    events.push(VisionEvent { kind: "valorant_kill", label: "击杀".into(), duration: 1.0 });
                }
            } else {
                self.kill_streak = 0;
            }
        }

        // ---- 血量（valorant_hp_e2e.onnx）+ HP 变化 / 低血量事件 ----
        events.extend(self.hp_step(frame, now));
        if let Some(hp) = self.hp {
            if self.hero.is_some() {
                detail = format!("{detail} · HP {hp}");
            }
        }

        // ---- Spike ----
        let spike_score = self.spike_step(frame);
        self.spike_score = spike_score;
        if spike_score >= self.spike_threshold {
            self.spike_present += 1;
            self.spike_absent_since = None;
            if self.spike_present >= 2
                && self.spike_armed
                && now.saturating_duration_since(self.last_spike) >= Duration::from_secs(8)
            {
                self.last_spike = now;
                self.spike_armed = false;
                self.spike_present = 0;
                events.push(VisionEvent {
                    kind: "valorant_spike_planted",
                    label: "Spike 已安装".into(),
                    duration: 1.3,
                });
            }
        } else {
            self.spike_present = 0;
            match self.spike_absent_since {
                None => self.spike_absent_since = Some(now),
                Some(t) => {
                    if now.saturating_duration_since(t) >= Duration::from_secs(5) {
                        self.spike_armed = true;
                    }
                }
            }
        }

        // ---- 受击方向弧线（Hive 参数：search_radius / arc_thickness / min_arc_points）----
        // 只在 HP 刚掉过（≤1.5s）且当前能读出 HP 时判受击，避免购买阶段/播报界面红元素误报。
        let just_damaged = self.hp.is_some()
            && now.saturating_duration_since(self.last_hp_drop) <= Duration::from_millis(1500);
        if just_damaged {
            if let Some((angle, _pts)) = self.damage_arc(frame) {
            if now.saturating_duration_since(self.last_damage) >= Duration::from_millis(1100) {
                self.last_damage = now;
                events.push(VisionEvent {
                    kind: "valorant_damage",
                    label: format!("受击 · {}", arc_dir_label(angle)),
                    duration: 1.0,
                });
            }
            }
        }

        // ---- 回合胜负（Hive 同款 PP-OCRv3 识别 VICTORY / DEFEAT）----
        if let Some(ev) = self.round_ocr_step(frame, now) {
            events.push(ev);
        }
        if self.onnx_note.is_some() && !detail.contains("ONNX") {
            detail.push_str(" · ONNX 不可用（仅模板识别）");
        }

        DetectionResult { events, detail }
    }

    /// 对单张截图做一次诊断（不推进状态机），打印匹配分数供 FIELD75_VISION_PROBE 用。
    #[allow(dead_code)] // VALORANT 已屏蔽：仅单测里使用。
    fn probe(&self, frame: &Frame) -> Vec<String> {
        let a = val_assets();
        let mut lines = Vec::new();
        let sc = &a.cfg.skill_config.skill_icon;
        let sw = (sc.width / 2).max(1) as usize;
        let sh = (sc.height / 2).max(1) as usize;
        let mut slot_coarse = Vec::new();
        for i in 0..4usize {
            let sx = sc.x + i as i32 * sc.block_width;
            let (_, _, c) = downsample2(frame, sx, sc.y, sc.width as usize, sc.height as usize);
            slot_coarse.push(c);
        }
        let mut top: Vec<(f32, usize)> = a
            .heroes
            .iter()
            .enumerate()
            .map(|(hi, h)| {
                let mut t = 0.0;
                for i in 0..4usize {
                    t += best_coarse(&slot_coarse[i], sw, sh, &h.skills[i]).0;
                }
                (t / 4.0, hi)
            })
            .collect();
        top.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        if let Some(&(s, hi)) = top.first() {
            lines.push(format!(
                "hero best = {} (avg coarse ncc {:.3}, threshold {:.2})",
                a.heroes[hi].name, s, self.hero_threshold
            ));
            let mut parts = Vec::new();
            for i in 0..4usize {
                let sx = sc.x + i as i32 * sc.block_width;
                let (cs, cdx, cdy) = best_coarse(&slot_coarse[i], sw, sh, &a.heroes[hi].skills[i]);
                let (fs, fdx, fdy) =
                    hero_refine(frame, sx, sc.y, sc.width as usize, &a.heroes[hi].skills[i], cdx, cdy);
                parts.push(format!("slot{} coarse {:.2}@({},{}) full {:.2}@({},{})", i + 1, cs, cdx, cdy, fs, fdx, fdy));
            }
            lines.push(format!("  hero slots: {}", parts.join(" | ")));
            if top.len() > 1 {
                lines.push(format!("  runner-up: {} {:.3}", a.heroes[top[1].1].name, top[1].0));
            }
        }
        let roi = self.kill_luma(frame);
        let (ks, ki) = self.best_kill_match(&roi);
        lines.push(format!(
            "kill: best template #{ki} ncc={ks:.3} (threshold {:.2})",
            self.kill_threshold
        ));
        let (min_diff, max_diff, trigger, cooldown) = self.kill_cfg();
        lines.push(format!(
            "  kill gate: min_diff={min_diff} max_diff={max_diff} trigger={trigger} cooldown_ms={cooldown}"
        ));
        let spike_score = self.spike_step(frame);
        lines.push(format!(
            "spike shape-acc: {spike_score:.3} (threshold {:.2})",
            self.spike_threshold
        ));
        lines.push(format!(
            "damage arc: {:?} (radius {:.0}, thickness {:.0}, min_points {})",
            self.damage_arc(frame)
                .map(|(a, pts)| format!("{:.1}° {} / {pts} px", a, arc_dir_label(a))),
            self.arc_radius,
            self.arc_thickness,
            self.arc_min_points
        ));
        lines.push(format!("round OCR enabled={} (PP-OCRv3 VICTORY/DEFEAT)", self.round_enabled));

        // --- Hive 的 ONNX 模型诊断 ---
        let kg = resize_gray_roi(frame, &a.kill_area, 128, 128);
        for (name, scale, bias) in [("x/255", 1.0 / 255.0, 0.0f32), ("[-1,1]", 1.0 / 127.5, -1.0f32)] {
            let gv: Vec<f32> = kg.iter().map(|&v| v * scale + bias).collect();
            match crate::onnx_infer::kill_score(&gv) {
                Ok(s) => lines.push(format!("onnx kill prob ({name}): {s:.4}")),
                Err(e) => lines.push(format!("onnx kill ({name}) error: {e}")),
            }
        }
        lines.push(format!(
            "hp digit templates: {:?}",
            self.read_hp_digits(frame)
        ));
        let hg = resize_gray_roi(frame, &a.hp_area, 64, 32);
        for (name, scale, bias) in [("x/255", 1.0 / 255.0, 0.0f32), ("[-1,1]", 1.0 / 127.5, -1.0f32)] {
            let hv: Vec<f32> = hg.iter().map(|&v| v * scale + bias).collect();
            match crate::onnx_infer::hp_raw(&hv) {
                Ok(raw) => lines.push(format!(
                    "onnx hp ({name}): raw={raw:?} decoded={:?}",
                    crate::onnx_infer::hp_decode(&raw)
                )),
                Err(e) => lines.push(format!("onnx hp ({name}) error: {e}")),
            }
        }
        let hw = resize_whiteness_roi(frame, &a.hp_area, 64, 32);
        let hvw: Vec<f32> = hw.iter().map(|&v| v / 255.0).collect();
        match crate::onnx_infer::hp_raw(&hvw) {
            Ok(raw) => lines.push(format!(
                "onnx hp whiteness: raw={raw:?} decoded={:?}",
                crate::onnx_infer::hp_decode(&raw)
            )),
            Err(e) => lines.push(format!("onnx hp whiteness error: {e}")),
        }
        if let Some(rc) = a.cfg.round_config.as_ref() {
            let roi = &rc.text_area;
            let rgb = crop_rgb_roi(frame, roi);
            match crate::onnx_infer::ocr_text(&rgb, roi.width as usize, roi.height as usize) {
                Ok(t) => lines.push(format!(
                    "onnx ocr round text_area: {t:?} -> {:?}",
                    classify_round_text(&t)
                )),
                Err(e) => lines.push(format!("onnx ocr error: {e}")),
            }
            // 16:10 实测：回合/拆弹横幅（如「力克千钧」）比 Hive text_area 宽，试试更宽的裁剪。
            for (name, roi2) in [
                ("wide520", RoiCfg { x: 1020, y: 195, width: 520, height: 170 }),
                ("wide480", RoiCfg { x: 1040, y: 200, width: 480, height: 160 }),
                ("wide560", RoiCfg { x: 1000, y: 190, width: 560, height: 190 }),
            ] {
                let rgb2 = crop_rgb_roi(frame, &roi2);
                match crate::onnx_infer::ocr_text(&rgb2, roi2.width as usize, roi2.height as usize) {
                    Ok(t) => lines.push(format!(
                        "onnx ocr round {name}: {t:?} -> {:?}",
                        classify_round_text(&t)
                    )),
                    Err(e) => lines.push(format!("onnx ocr {name} error: {e}")),
                }
            }
        }
        lines
    }
}

// ---------------------------------------------------------------------------
// 三角洲行动（Delta Force）
// ---------------------------------------------------------------------------

struct DeltaForceDetector {
    threshold: f32,
    streak: Vec<u32>,
    last_emit: Vec<Instant>,
    onnx_note: Option<String>,
    // OCR：破解成功 / 撤离成功 + 大厅判断
    ocr_next: Instant,
    ocr_ms: u64,
    last_ocr_text: String,
    last_lobby_text: String,
    safe_last: Instant,
    extract_last: Instant,
    lobby: bool,
    lobby_last_seen: Option<Instant>,
    lobby_next: Instant,
    // rare_loot.onnx 音频状态机
    rare_armed: bool,
    rare_last_emit: Instant,
    rare_score: f32,
    rare_audio_seen: bool,
}

impl DeltaForceDetector {
    fn new() -> Self {
        let n = df_assets().icons.len();
        let now = Instant::now();
        Self {
            // Hive detection.json 写 0.83；本实现半分辨率掩码 + 紧包围盒归一化的 NCC 上限约 0.84–0.89
            // （精确合成图 1080p 下 knockdown 0.819），默认放到 0.78 留余量，可用环境变量调回 0.83。
            threshold: env_f32("FIELD75_VISION_DF_THRESHOLD", 0.78).clamp(0.3, 0.99),
            streak: vec![0; n],
            last_emit: vec![now - Duration::from_secs(10); n],
            onnx_note: None,
            ocr_next: now - Duration::from_secs(1),
            ocr_ms: env_f32("FIELD75_VISION_DF_OCR_MS", 400.0).clamp(150.0, 3000.0) as u64,
            last_ocr_text: String::new(),
            last_lobby_text: String::new(),
            safe_last: now - Duration::from_secs(30),
            extract_last: now - Duration::from_secs(30),
            lobby: false,
            lobby_last_seen: None,
            lobby_next: now,
            rare_armed: true,
            rare_last_emit: now - Duration::from_secs(10),
            rare_score: 0.0,
            rare_audio_seen: false,
        }
    }

    fn onnx_broken(&self) -> bool {
        self.onnx_note.is_some()
    }

    fn note_onnx(&mut self, e: String) {
        if self.onnx_note.is_none() {
            eprintln!("[vision-df] ONNX 不可用：{e}");
            self.onnx_note = Some(e);
        }
    }

    /// Hive 的 OCR 规则：破解成功 / CRACKED → `deltaforce_safe_unlocked`（冷却 10s），
    /// 撤离成功 / EXTRACTED → `deltaforce_extraction_succeeded`（冷却 10s）；
    /// 顶部两个小区域判断大厅（开始 / 游戏 / START / GAME）→ 大厅时抑制稀有物资音频。
    fn ocr_step(&mut self, frame: &Frame, now: Instant) -> Vec<VisionEvent> {
        let mut events = Vec::new();
        if self.onnx_broken() {
            return events;
        }
        let a = df_assets();
        if now.saturating_duration_since(self.ocr_next) >= Duration::from_millis(self.ocr_ms) {
            self.ocr_next = now;
            for rule in &a.ocr_rules {
                match df_ocr_crop(frame, rule.rect) {
                    Ok((text, _ink)) => {
                        if !text.is_empty() {
                            self.last_ocr_text = format!("{}={}", rule.kind, text);
                        }
                        if classify_df_ocr(rule.cn, rule.en, &text) {
                            if rule.kind == "deltaforce_safe_unlocked" {
                                if now.saturating_duration_since(self.safe_last)
                                    >= Duration::from_secs(rule.cooldown_secs)
                                {
                                    self.safe_last = now;
                                    events.push(VisionEvent {
                                        kind: rule.kind,
                                        label: rule.label.into(),
                                        duration: 1.6,
                                    });
                                }
                            } else if now.saturating_duration_since(self.extract_last)
                                >= Duration::from_secs(rule.cooldown_secs)
                            {
                                self.extract_last = now;
                                events.push(VisionEvent {
                                    kind: rule.kind,
                                    label: rule.label.into(),
                                    duration: 1.6,
                                });
                            }
                        }
                    }
                    Err(e) => {
                        self.note_onnx(e);
                        return events;
                    }
                }
            }
        }
        if !self.onnx_broken() && now.saturating_duration_since(self.lobby_next) >= Duration::from_millis(1000)
        {
            self.lobby_next = now;
            let mut text = String::new();
            for rect in &a.lobby_rects {
                match df_ocr_crop(frame, *rect) {
                    Ok((t, _)) => {
                        if !t.is_empty() {
                            text.push_str(&t);
                        }
                    }
                    Err(e) => {
                        self.note_onnx(e);
                        return events;
                    }
                }
            }
            if !text.is_empty() {
                self.last_lobby_text = text.clone();
            }
            if classify_df_lobby(&text) {
                self.lobby = true;
                self.lobby_last_seen = Some(now);
            } else if let Some(seen) = self.lobby_last_seen {
                if now.saturating_duration_since(seen) >= Duration::from_secs(4) {
                    self.lobby = false;
                }
            }
        }
        events
    }

    /// rare_loot.onnx 分数状态机：阈值 0.8、rearm 0.4、冷却 0.5s（来自 detection.json / rare_loot.json）；
    /// 大厅 OCR 命中时抑制稀有物资提示。
    fn apply_rare_score(&mut self, score: f32, now: Instant) -> Vec<VisionEvent> {
        let a = df_assets();
        self.rare_score = score;
        self.rare_audio_seen = true;
        let mut events = Vec::new();
        if score < a.rare_rearm {
            self.rare_armed = true;
        }
        if a.rare_enabled
            && score >= a.rare_threshold
            && self.rare_armed
            && !self.lobby
            && now.saturating_duration_since(self.rare_last_emit)
                >= Duration::from_millis(a.rare_cooldown_ms)
        {
            self.rare_armed = false;
            self.rare_last_emit = now;
            events.push(VisionEvent {
                kind: "deltaforce_rare_loot",
                label: "稀有物资".into(),
                duration: 1.6,
            });
        }
        events
    }

    fn audio_step(&mut self, wave: &[f32], now: Instant) -> Vec<VisionEvent> {
        if self.onnx_broken() {
            return Vec::new();
        }
        match crate::onnx_infer::rare_loot_score(wave) {
            Ok(s) => self.apply_rare_score(s, now),
            Err(e) => {
                self.note_onnx(e);
                Vec::new()
            }
        }
    }

    fn detect(&mut self, frame: &Frame, now: Instant) -> DetectionResult {
        let a = df_assets();
        let mut events = Vec::new();
        let matches = df_matches(frame);
        let mut hit = vec![false; a.icons.len()];
        for m in &matches {
            if m.score >= self.threshold && m.icon < hit.len() {
                hit[m.icon] = true;
            }
        }
        for (i, icon) in a.icons.iter().enumerate() {
            if hit[i] {
                self.streak[i] += 1;
                if self.streak[i] >= 2
                    && now.saturating_duration_since(self.last_emit[i]) >= Duration::from_millis(1200)
                {
                    self.last_emit[i] = now;
                    self.streak[i] = 0;
                    events.push(VisionEvent { kind: icon.kind, label: icon.label.into(), duration: 0.9 });
                }
            } else {
                self.streak[i] = 0;
            }
        }
        events.extend(self.ocr_step(frame, now));
        let mut detail = if let Some(m) = matches.first() {
            let name = a.icons.get(m.icon).map(|i| i.name).unwrap_or("?");
            let label = match name {
                "kill" => "击杀",
                "assist" => "助攻",
                "knockdown" => "击倒",
                "headshot_knockdown" => "爆头击倒",
                "headshot_kill" => "爆头击杀",
                other => other,
            };
            format!("三角洲行动 · 图标识别中（最近：{label}）")
        } else {
            String::from("三角洲行动 · 图标识别中")
        };
        if self.lobby {
            detail.push_str(" · 大厅中（暂停稀有物资提示）");
        }
        if self.onnx_note.is_some() {
            detail.push_str(" · 高级识别不可用，仅图标模式");
        }
        DetectionResult { events, detail }
    }

    fn probe(&self, frame: &Frame) -> Vec<String> {
        let a = df_assets();
        let matches = df_matches(frame);
        let mut lines = vec![format!(
            "deltaforce icons: threshold {:.2}, candidates {}",
            self.threshold,
            matches.len()
        )];
        for m in matches.iter().take(12) {
            let name = a.icons.get(m.icon).map(|i| i.name).unwrap_or("?");
            lines.push(format!(
                "  {} score={:.3} at ({},{}) {}x{}",
                name, m.score, m.x, m.y, m.w, m.h
            ));
        }
        // Hive 的 OCR 规则（破解成功 / 撤离成功）与大厅区域诊断
        for rule in &a.ocr_rules {
            match df_ocr_crop(frame, rule.rect) {
                Ok((text, ink)) => lines.push(format!(
                    "ocr {}: text={:?} ink={:.3} -> {}",
                    rule.kind,
                    text,
                    ink,
                    classify_df_ocr(rule.cn, rule.en, &text)
                )),
                Err(e) => lines.push(format!("ocr {} error: {e}", rule.kind)),
            }
        }
        let mut lobby_text = String::new();
        for rect in &a.lobby_rects {
            match df_ocr_crop(frame, *rect) {
                Ok((t, ink)) => {
                    lines.push(format!("ocr lobby rect {:?}: text={:?} ink={:.3}", rect, t, ink));
                    lobby_text.push_str(&t);
                }
                Err(e) => lines.push(format!("ocr lobby error: {e}")),
            }
        }
        lines.push(format!(
            "ocr lobby -> {} (text={:?})",
            classify_df_lobby(&lobby_text),
            lobby_text
        ));
        // rare_loot.onnx 静态检查（零波形；真实音频由 GameAudioTap 提供）
        match crate::onnx_infer::rare_loot_raw(&vec![0.0f32; 32000]) {
            Ok(raw) => lines.push(format!(
                "onnx rare_loot(zero): raw={raw:.4} prob={:.4} (threshold {:.2})",
                crate::onnx_infer::rare_loot_score(&vec![0.0f32; 32000]).unwrap_or(-1.0),
                a.rare_threshold
            )),
            Err(e) => lines.push(format!("onnx rare_loot error: {e}")),
        }
        lines
    }
}

struct DfMatch {
    icon: usize,
    score: f32,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

/// 半分辨率找白色连通域 → 合并相邻碎块 → 紧包围盒缩到 64×64 → 与 5 个图标 alpha 做 NCC。
fn df_matches(frame: &Frame) -> Vec<DfMatch> {
    let a = df_assets();
    let mw = BASE_W / 2;
    let mh = BASE_H / 2;
    let mut mask = vec![false; mw * mh];
    for y in 0..mh {
        for x in 0..mw {
            let [r, g, b] = frame.rgb_at(x * 2, y * 2);
            let mx = r.max(g).max(b) as i32;
            let mn = r.min(g).min(b) as i32;
            mask[y * mw + x] = luma(r, g, b) > 215.0 && (mx - mn) < 45;
        }
    }
    #[derive(Clone, Copy)]
    struct Comp {
        minx: usize,
        maxx: usize,
        miny: usize,
        maxy: usize,
        area: u32,
    }
    let mut visited = vec![false; mw * mh];
    let mut comps: Vec<Comp> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for y in 0..mh {
        for x in 0..mw {
            let idx = y * mw + x;
            if !mask[idx] || visited[idx] {
                continue;
            }
            visited[idx] = true;
            stack.push(idx);
            let mut c = Comp { minx: x, maxx: x, miny: y, maxy: y, area: 0 };
            while let Some(i) = stack.pop() {
                let cy = i / mw;
                let cx = i % mw;
                c.area += 1;
                c.minx = c.minx.min(cx);
                c.maxx = c.maxx.max(cx);
                c.miny = c.miny.min(cy);
                c.maxy = c.maxy.max(cy);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as i32 + dx;
                        let ny = cy as i32 + dy;
                        if nx < 0 || ny < 0 || nx >= mw as i32 || ny >= mh as i32 {
                            continue;
                        }
                        let ni = ny as usize * mw + nx as usize;
                        if mask[ni] && !visited[ni] {
                            visited[ni] = true;
                            stack.push(ni);
                        }
                    }
                }
            }
            comps.push(c);
        }
    }
    // 合并相邻碎块（如「爆头击倒」的准星 + 爬行人形是两个分离 glyph）
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..comps.len() {
            for j in (i + 1)..comps.len() {
                let a = comps[i];
                let b = comps[j];
                let pad = 7usize;
                if a.minx <= b.maxx + pad
                    && b.minx <= a.maxx + pad
                    && a.miny <= b.maxy + pad
                    && b.miny <= a.maxy + pad
                {
                    comps[i] = Comp {
                        minx: a.minx.min(b.minx),
                        maxx: a.maxx.max(b.maxx),
                        miny: a.miny.min(b.miny),
                        maxy: a.maxy.max(b.maxy),
                        area: a.area + b.area,
                    };
                    comps.remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    let mut matches = Vec::new();
    for c in &comps {
        let w = c.maxx - c.minx + 1;
        let h = c.maxy - c.miny + 1;
        if w < 16 || h < 16 || w > 90 || h > 90 || c.area < 80 || c.area > 3000 {
            continue;
        }
        let aspect = w as f32 / h as f32;
        if !(0.45..=2.2).contains(&aspect) {
            continue;
        }
        let density = c.area as f32 / (w * h) as f32;
        if !(0.12..=0.80).contains(&density) {
            continue;
        }
        let bx = (c.minx * 2) as i32;
        let by = (c.miny * 2) as i32;
        let bw = (w * 2) as i32;
        let bh = (h * 2) as i32;
        let mut patch = [0f32; 64 * 64];
        for py in 0..64 {
            for px in 0..64 {
                let sx = (bx + px as i32 * bw / 64).clamp(0, frame.w as i32 - 1) as usize;
                let sy = (by + py as i32 * bh / 64).clamp(0, frame.h as i32 - 1) as usize;
                // 双线性从原生帧采样（1080p 原生时比最近邻上采样更接近模板形状）。
                let p = frame.rgb_logical_center(sx as f32 + 0.5, sy as f32 + 0.5);
                let (r, g, b) = (p[0], p[1], p[2]);
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                patch[py * 64 + px] = if mx - mn < 55.0 && l > 175.0 {
                    ((l - 175.0) / 80.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };
            }
        }
        let mut best = (-2.0f32, 0usize);
        for (ti, icon) in a.icons.iter().enumerate() {
            if icon.alpha.len() < 64 * 64 {
                continue;
            }
            let s = ncc(&icon.alpha, &patch);
            if s > best.0 {
                best = (s, ti);
            }
        }
        if best.0 > 0.30 {
            matches.push(DfMatch {
                icon: best.1,
                score: best.0,
                x: c.minx * 2,
                y: c.miny * 2,
                w: w * 2,
                h: h * 2,
            });
        }
    }
    matches.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    matches
}

// ---------------------------------------------------------------------------
// 进程检测 + 后台线程 + 单图 probe
// ---------------------------------------------------------------------------

/// 三角洲行动进程是否在运行。VALORANT 已屏蔽：这里不再检查 `VALORANT-Win64-Shipping.exe`。
#[cfg(windows)]
fn deltaforce_running() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut df = false;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]);
                if name.eq_ignore_ascii_case("DeltaForceClient-Win64-Shipping.exe") {
                    df = true;
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        df
    }
}

#[cfg(not(windows))]
fn deltaforce_running() -> bool {
    false
}

enum Detector {
    /// 已屏蔽：正常运行时不再创建；仅为 VALORANT 单测保留构造路径。
    #[allow(dead_code)]
    Valorant(ValorantDetector),
    DeltaForce(DeltaForceDetector),
}

impl Detector {
    fn detect(&mut self, frame: &Frame, now: Instant) -> DetectionResult {
        match self {
            Detector::Valorant(d) => d.detect(frame, now),
            Detector::DeltaForce(d) => d.detect(frame, now),
        }
    }

    /// 三角洲行动的 rare_loot 音频推理（VALORANT 忽略）。
    fn detect_audio(&mut self, wave: &[f32], now: Instant) -> Vec<VisionEvent> {
        match self {
            Detector::Valorant(_) => Vec::new(),
            Detector::DeltaForce(d) => d.audio_step(wave, now),
        }
    }
}

/// `FIELD75_VISION_GAME` 的解析结果。VALORANT 已屏蔽：无论写 `valorant`/`val`/`vv` 都按 `Off` 处理，
/// 绝不自动切回按进程名探测（否则开着无畏契约时又会被识别）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GameChoice {
    DeltaForce,
    Off,
    Auto,
}

fn game_choice(raw: Option<&str>) -> GameChoice {
    match raw.map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default().as_str() {
        "deltaforce" | "delta" | "df" => GameChoice::DeltaForce,
        "off" | "0" | "none" => GameChoice::Off,
        // VALORANT 屏幕视觉已屏蔽（用户反馈不好用，2026-12-18）。
        "valorant" | "val" | "vv" => GameChoice::Off,
        _ => GameChoice::Auto,
    }
}

fn game_target() -> Option<&'static str> {
    match game_choice(std::env::var("FIELD75_VISION_GAME").ok().as_deref()) {
        GameChoice::DeltaForce => Some("deltaforce"),
        GameChoice::Off => None,
        GameChoice::Auto => {
            if deltaforce_running() {
                Some("deltaforce")
            } else {
                None
            }
        }
    }
}

/// 启动视觉识别后台线程（每 `FIELD75_VISION_FPS`（默认 5）抓一帧主屏分析）。
pub fn spawn(hub: Arc<Hub>) {
    thread::spawn(move || vision_loop(hub));
}

fn vision_loop(hub: Arc<Hub>) {
    let fps = env_f32("FIELD75_VISION_FPS", 5.0).clamp(1.0, 15.0);
    let interval = Duration::from_secs_f32(1.0 / fps);
    let mut capturer: Option<crate::screen::ScreenCapturer> = None;
    let mut detector: Option<Detector> = None;
    let mut game = String::new();
    let mut audio_tap: Option<crate::game_audio::GameAudioTap> = None;
    let mut audio_retry = Instant::now();
    let mut audio_error: Option<String> = None;
    let (mut frames, mut fps_frames) = (0u64, 0u32);
    let mut fps_t0 = Instant::now();
    let mut fps_val = 0.0f32;
    loop {
        let (enabled, source) = (
            *hub.game_enabled.lock().unwrap(),
            *hub.game_source.lock().unwrap(),
        );
        let generation = hub.generation();
        if !enabled {
            detector = None;
            audio_tap = None;
            game.clear();
            *hub.vision.lock().unwrap() = VisionStatus {
                running: false,
                game: String::new(),
                detail: "游戏联动已关闭".into(),
                frames,
                fps: 0.0,
            };
            thread::sleep(Duration::from_millis(400));
            continue;
        }
        if !crate::games::vision_needed(enabled, source) {
            // 只有明确选中「三角洲行动」页签才抓屏 / 采环回音频；其他页签或关闭时彻底停手。
            detector = None;
            audio_tap = None;
            game.clear();
            *hub.vision.lock().unwrap() = VisionStatus {
                running: false,
                game: String::new(),
                detail: "未选择「三角洲行动」页签，屏幕视觉未启用".into(),
                frames,
                fps: 0.0,
            };
            thread::sleep(Duration::from_millis(150));
            continue;
        }
        let Some(target) = game_target() else {
            detector = None;
            audio_tap = None;
            game.clear();
            *hub.vision.lock().unwrap() = VisionStatus {
                running: false,
                game: String::new(),
                detail: "未检测到「三角洲行动」进程".into(),
                frames,
                fps: 0.0,
            };
            thread::sleep(Duration::from_millis(800));
            continue;
        };
        if game != target {
            game = String::from(target);
            // VALORANT 已屏蔽：这里只会是三角洲行动。
            detector = Some(Detector::DeltaForce(DeltaForceDetector::new()));
            capturer = None;
        }
        if game != "deltaforce" {
            audio_tap = None;
        } else if !audio_tap.as_ref().is_some_and(|t| !t.is_dead()) {
            audio_tap = None;
            let now = Instant::now();
            if now >= audio_retry {
                match crate::game_audio::GameAudioTap::start() {
                    Ok(t) => {
                        audio_tap = Some(t);
                        audio_error = None;
                    }
                    Err(e) => {
                        audio_retry = now + Duration::from_secs(5);
                        if audio_error.is_none() {
                            eprintln!("[vision] 稀有物资音频采集不可用：{e}");
                            audio_error = Some(e);
                        }
                    }
                }
            }
        }

        // 抓屏（失败会重建 GDI 资源一次）
        let grab = |capturer: &mut Option<crate::screen::ScreenCapturer>| -> Result<Frame, String> {
            if let Some(c) = capturer.as_mut() {
                if c.grab().is_err() {
                    *capturer = None;
                }
            }
            if capturer.is_none() {
                let mut c = crate::screen::ScreenCapturer::new()?;
                c.grab()?;
                *capturer = Some(c);
            }
            let (buf, sw, sh) = capturer.as_ref().unwrap().frame();
            if sw <= 1 || sh <= 1 || buf.is_empty() {
                return Err("屏幕尺寸无效".into());
            }
            Ok(Frame::from_bgra_2560(buf, sw as usize, sh as usize))
        };
        let frame = match grab(&mut capturer) {
            Ok(f) => f,
            Err(e) => {
                *hub.vision.lock().unwrap() = VisionStatus {
                    running: false,
                    game: game.clone(),
                    detail: e,
                    frames,
                    fps: 0.0,
                };
                thread::sleep(Duration::from_millis(700));
                continue;
            }
        };
        let t0 = Instant::now();
        let mut res = detector.as_mut().unwrap().detect(&frame, t0);
        if let Some(tap) = audio_tap.as_ref() {
            if let Some(wave) = tap.window_16k() {
                let evs = detector.as_mut().unwrap().detect_audio(&wave, Instant::now());
                res.events.extend(evs);
            }
        } else if game == "deltaforce" && audio_error.is_some() {
            res.detail.push_str(" · 音频采集不可用");
        }
        frames += 1;
        fps_frames += 1;
        if fps_t0.elapsed() >= Duration::from_millis(1000) {
            fps_val = fps_frames as f32 / fps_t0.elapsed().as_secs_f32();
            fps_t0 = Instant::now();
            fps_frames = 0;
        }
        // 这一帧识别/采样可能耗时；期间关闭游戏联动或切换来源都会推进 generation，
        // 旧结果连同状态一起丢弃，避免旧的 "running" 覆盖新状态或把旧事件写进灯效。
        if hub.generation() != generation {
            continue;
        }
        {
            let mut st = hub.vision.lock().unwrap();
            *st = VisionStatus {
                running: true,
                game: game.clone(),
                detail: res.detail,
                frames,
                fps: fps_val,
            };
        }
        for ev in res.events {
            let color = crate::games::color_for(ev.kind);
            hub.push_game_event_for(generation, ev.kind, &ev.label, color, ev.duration);
        }
        let spent = t0.elapsed();
        if spent < interval {
            thread::sleep(interval - spent);
        }
    }
}

/// 单张截图诊断：`FIELD75_VISION_PROBE=<png/jpg>`（`FIELD75_VISION_GAME=deltaforce|off`）。
/// VALORANT 已屏蔽：`FIELD75_VISION_GAME=valorant*` 直接报错，未指定时只跑三角洲行动诊断。
pub fn probe_image(path: &str) -> Result<(), String> {
    let img = image::open(path).map_err(|e| format!("打开截图失败：{e}"))?.to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let frame = Frame::from_rgb_2560(img.as_raw(), w, h);
    let which = std::env::var("FIELD75_VISION_GAME")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(which.as_str(), "valorant" | "val" | "vv") {
        return Err("VALORANT 屏幕视觉已屏蔽（2026-12-18 用户要求），请用 FIELD75_VISION_GAME=deltaforce".into());
    }
    if !matches!(which.as_str(), "off" | "0" | "none") {
        let d = DeltaForceDetector::new();
        println!("=== 三角洲行动 图标诊断（输入 {}×{} → 2560×1440）===", w, h);
        for line in d.probe(&frame) {
            println!("{line}");
        }
    }
    Ok(())
}

/// 回放工具的目标解析：只支持三角洲行动；VALORANT 已屏蔽（显式报错，不静默改跑别的）。
fn replay_target(game: &str) -> Result<&'static str, String> {
    match game.trim().to_ascii_lowercase().as_str() {
        "deltaforce" | "delta" | "df" => Ok("deltaforce"),
        "valorant" | "val" | "vv" => {
            Err("VALORANT 屏幕视觉已屏蔽（2026-12-18 用户要求），回放只支持 deltaforce".into())
        }
        other => Err(format!("未知的视觉回放目标 {other:?}（只支持 deltaforce）")),
    }
}

/// 回放一个按文件名排序的图片目录（视频抽帧后的逐帧状态机测试）：按 `fps` 推进时间并打印所有事件。
pub fn replay_dir(dir: &str, fps: f32, game: &str) -> Result<(), String> {
    replay_target(game)?;
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("打开目录失败 {dir}: {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .map(|x| {
                    x.eq_ignore_ascii_case("png")
                        || x.eq_ignore_ascii_case("jpg")
                        || x.eq_ignore_ascii_case("jpeg")
                })
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err("目录里没有 png/jpg 图片".into());
    }
    let fps = fps.max(0.1);
    let interval = Duration::from_secs_f32(1.0 / fps);
    let mut det = Detector::DeltaForce(DeltaForceDetector::new());
    let base = Instant::now();
    let mut ev_count = 0usize;
    let mut last_detail = String::new();
    let step = (fps.round() as usize).max(1);
    for (i, path) in files.iter().enumerate() {
        let img = image::open(path)
            .map_err(|e| format!("打开 {} 失败：{e}", path.display()))?
            .to_rgb8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        let frame = Frame::from_rgb_2560(img.as_raw(), w, h);
        let t = base + interval.mul_f64(i as f64);
        let res = det.detect(&frame, t);
        for ev in &res.events {
            ev_count += 1;
            println!("[t={:.2}s f{}] {} : {}", i as f32 / fps, i, ev.kind, ev.label);
        }
        if res.detail != last_detail && i % step == 0 {
            eprintln!("  [t={:.1}s] {}", i as f32 / fps, res.detail);
            last_detail = res.detail;
        }
    }
    println!("replay done: {} frames @ {:.1}fps, {} events (game=deltaforce)", files.len(), fps, ev_count);
    Ok(())
}

// ---------------------------------------------------------------------------
// 测试：用内嵌素材拼合成 2560×1440 画面，验证匹配 / 状态机
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn dark_frame() -> Frame {
        Frame::from_rgb_2560(&vec![8u8; BASE_W * BASE_H * 3], BASE_W, BASE_H)
    }

    fn paint_luma(frame: &mut Frame, tpl: &LumaTpl, x: i32, y: i32, scale: f32) {
        for yy in 0..tpl.h {
            for xx in 0..tpl.w {
                let px = x + xx as i32;
                let py = y + yy as i32;
                if px < 0 || py < 0 || px >= frame.w as i32 || py >= frame.h as i32 {
                    continue;
                }
                let l = (tpl.luma[yy * tpl.w + xx] * scale).clamp(0.0, 255.0) as u8;
                frame.put_rgb(px as usize, py as usize, [l, l, l]);
            }
        }
    }

    fn draw_hero(frame: &mut Frame, hero_idx: usize, x_off: i32) {
        let a = val_assets();
        let sc = &a.cfg.skill_config.skill_icon;
        let hero = &a.heroes[hero_idx];
        for i in 0..4usize {
            let sx = sc.x + i as i32 * sc.block_width + x_off;
            paint_luma(frame, &hero.skills[i], sx, sc.y, 1.0);
        }
    }

    fn find_hero(name: &str) -> usize {
        val_assets().heroes.iter().position(|h| h.name == name).unwrap()
    }

    #[test]
    fn hero_identification_from_skill_bar() {
        for (name, xoff) in [("jett", 10), ("sage", 0), ("chamber", 6)] {
            let hi = find_hero(name);
            let mut f = dark_frame();
            draw_hero(&mut f, hi, xoff);
            let d = ValorantDetector::new();
            let m = d.identify(&f).unwrap_or_else(|| panic!("failed to identify {name}"));
            assert_eq!(m.hero, hi, "{name} identified as {}", val_assets().heroes[m.hero].name);
        }
    }

    #[test]
    fn skill_release_triggers_on_icon_darkening() {
        let hi = find_hero("jett");
        let mut f = dark_frame();
        draw_hero(&mut f, hi, 8);
        let d = ValorantDetector::new();
        let m = d.identify(&f).unwrap();
        let mut det = ValorantDetector::new();
        let now = Instant::now();
        det.set_hero(m, &f, now);
        for i in 0..3 {
            let r = det.detect(&f, now + Duration::from_millis(150 * i));
            assert!(r.events.iter().all(|e| e.kind != "valorant_skill"));
        }
        // 槽 2（index 1）图标变暗到 30%（模拟释放后进入冷却）
        let slot = det.slots[1].clone().unwrap();
        let a = val_assets();
        let tpl = &a.heroes[hi].skills[1];
        for yy in 0..slot.h {
            for xx in 0..slot.w {
                let px = (slot.x + xx as i32).clamp(0, BASE_W as i32 - 1) as usize;
                let py = (slot.y + yy as i32).clamp(0, BASE_H as i32 - 1) as usize;
                let l = (tpl.luma[yy * tpl.w + xx] * 0.3) as u8;
                f.put_rgb(px, py, [l, l, l]);
            }
        }
        let t = now + Duration::from_millis(800);
        let r1 = det.detect(&f, t);
        let r2 = det.detect(&f, t + Duration::from_millis(150));
        let all: Vec<_> = r1.events.into_iter().chain(r2.events).collect();
        let skill: Vec<_> = all.iter().filter(|e| e.kind == "valorant_skill").collect();
        assert_eq!(skill.len(), 1, "expected one skill event, got {all:?}");
        assert!(skill[0].label.contains("技能 2"), "label={}", skill[0].label);
    }

    fn kill_rgba(idx: usize) -> Vec<u8> {
        let mut r = Reader::new(KILL_BIN);
        r.take(4).unwrap();
        let _n = r.u32().unwrap();
        for _ in 0..idx {
            r.take(KILL_POINTS * 4).unwrap();
        }
        r.take(KILL_POINTS * 4).unwrap().to_vec()
    }

    #[test]
    fn kill_badge_template_triggers_after_two_frames() {
        let mut det = ValorantDetector::new();
        let base = dark_frame();
        let now = Instant::now();
        let r0 = det.detect(&base, now);
        assert!(r0.events.iter().all(|e| e.kind != "valorant_kill"));

        // 把 70×70 模板放大 4× 贴进 kill_area（模拟徽章出现）
        let mut f = base.clone();
        let rgba = kill_rgba(0); // default_1_kill.png 排在第 0 个？不依赖顺序，只要与模板 #0 一致
        let area = &val_assets().kill_area;
        for y in 0..70 {
            for x in 0..70 {
                let o = (y * 70 + x) * 4;
                if rgba[o + 3] <= 80 {
                    continue;
                }
                let l = luma(rgba[o], rgba[o + 1], rgba[o + 2]).round().clamp(0.0, 255.0) as u8;
                for dy in 0..4 {
                    for dx in 0..4 {
                        let px = area.x + x as i32 * 4 + dx;
                        let py = area.y + y as i32 * 4 + dy;
                        f.put_rgb(px as usize, py as usize, [l, l, l]);
                    }
                }
            }
        }
        let r1 = det.detect(&f, now + Duration::from_millis(200));
        let r2 = det.detect(&f, now + Duration::from_millis(350));
        let all: Vec<_> = r1.events.into_iter().chain(r2.events).collect();
        assert!(
            all.iter().any(|e| e.kind == "valorant_kill"),
            "expected kill event, got {all:?}"
        );
    }

    #[test]
    fn spike_icon_template_triggers() {
        let mut det = ValorantDetector::new();
        let a = val_assets();
        let mut f = dark_frame();
        let area = &a.spike_area;
        // 用真实 RGB 画 Spike 图标（红色掩码匹配；画成灰度不会命中）。
        let mut r = Reader::new(SPIKE_BIN);
        r.take(4).unwrap();
        let sw = r.u32().unwrap() as usize;
        let sh = r.u32().unwrap() as usize;
        let rgb = r.take(sw * sh * 3).unwrap().to_vec();
        // 真实画面里 Spike 红三角约是模板的 3 倍（Hive 模板 34×31，1600p 实测 ~106×108）。
        for yy in 0..sh {
            for xx in 0..sw {
                let o = (yy * sw + xx) * 3;
                for oy in 0..3 {
                    for ox in 0..3 {
                        f.put_rgb(
                            (area.x + 4 + xx as i32 * 3 + ox) as usize,
                            (area.y + 3 + yy as i32 * 3 + oy) as usize,
                            [rgb[o], rgb[o + 1], rgb[o + 2]],
                        );
                    }
                }
            }
        }
        let now = Instant::now();
        let r1 = det.detect(&f, now);
        let r2 = det.detect(&f, now + Duration::from_millis(150));
        let all: Vec<_> = r1.events.into_iter().chain(r2.events).collect();
        assert!(
            all.iter().any(|e| e.kind == "valorant_spike_planted"),
            "expected spike event, got {all:?}"
        );
    }

    /// 用户实机日志：`valorant_spike_planted` 每轮误报十几次。根因是旧评分只算红掩码 IoU，
    /// 而模板红色填充率本身就是 0.48 ≥ 阈值 0.4 —— 整块纯红（受伤红晕、低血量红边、红背景）都能过。
    /// 新评分用深红二值形状一致性（实拍图标 0.72–0.92；纯红块只有模板红色占比 0.34）。
    #[test]
    fn spike_red_block_and_pink_vignette_do_not_trigger() {
        let now = Instant::now();

        // 1) 整个 Spike ROI = 饱和纯红块（红晕/低血量红边的极端情况）
        let area = val_assets().spike_area.clone();
        let mut det = ValorantDetector::new();
        let mut f = dark_frame();
        for y in 0..area.height {
            for x in 0..area.width {
                f.put_rgb((area.x + x) as usize, (area.y + y) as usize, [220, 30, 30]);
            }
        }
        let mut ev = Vec::new();
        for i in 0..4 {
            ev.extend(det.detect(&f, now + Duration::from_millis(200 * i)).events);
        }
        assert!(ev.is_empty(), "solid red ROI should not trigger spike: {ev:?}");

        // 2) 粉红受伤红晕（R 高但 G/B 也高）—— 深红掩码直接为 0
        let mut det = ValorantDetector::new();
        let mut f = dark_frame();
        for y in 0..area.height {
            for x in 0..area.width {
                f.put_rgb((area.x + x) as usize, (area.y + y) as usize, [235, 120, 115]);
            }
        }
        let mut ev = Vec::new();
        for i in 0..4 {
            ev.extend(det.detect(&f, now + Duration::from_millis(200 * i)).events);
        }
        assert!(ev.is_empty(), "pink vignette should not trigger spike: {ev:?}");
    }

    /// 2026-12-18 用户要求屏蔽 VALORANT：环境变量写 valorant / val / vv 都按 Off 处理，
    /// 不会落入「按进程名自动探测」；回放工具显式传 valorant 直接报错；只支持 deltaforce。
    #[test]
    fn valorant_vision_is_blocked() {
        for raw in [Some("valorant"), Some("VALORANT"), Some(" val "), Some("vv"), Some("off")] {
            assert_eq!(game_choice(raw), GameChoice::Off, "FIELD75_VISION_GAME={raw:?} 应被屏蔽");
        }
        assert_eq!(game_choice(Some("deltaforce")), GameChoice::DeltaForce);
        assert_eq!(game_choice(Some("df")), GameChoice::DeltaForce);
        assert_eq!(game_choice(None), GameChoice::Auto);
        // Auto 只检查三角洲行动进程；即便正在跑 VALORANT 也不会返回 valorant。
        assert_ne!(game_target(), Some("valorant"));
        for raw in ["valorant", "VAL", "vv"] {
            let err = replay_target(raw).expect_err("valorant replay must be blocked");
            assert!(err.contains("已屏蔽"), "{err}");
        }
        assert_eq!(replay_target("deltaforce"), Ok("deltaforce"));
        assert!(replay_target("cs2").is_err());
    }

    #[test]
    fn onnx_models_run_on_synthetic_crops() {
        let blank = dark_frame();
        let g = resize_gray_roi(&blank, &val_assets().kill_area, 128, 128);
        let v: Vec<f32> = g.iter().map(|&x| x / 255.0).collect();
        let p_blank = crate::onnx_infer::kill_score(&v).expect("kill onnx");
        assert!(p_blank < 0.2, "blank kill prob {p_blank}");
        // 同一张击杀徽章贴图
        let mut f = dark_frame();
        let rgba = kill_rgba(0);
        let area = &val_assets().kill_area;
        for y in 0..70 {
            for x in 0..70 {
                let o = (y * 70 + x) * 4;
                if rgba[o + 3] <= 80 {
                    continue;
                }
                let l = luma(rgba[o], rgba[o + 1], rgba[o + 2]).round().clamp(0.0, 255.0) as u8;
                for dy in 0..4 {
                    for dx in 0..4 {
                        let px = area.x + x as i32 * 4 + dx;
                        let py = area.y + y as i32 * 4 + dy;
                        f.put_rgb(px as usize, py as usize, [l, l, l]);
                    }
                }
            }
        }
        let g = resize_gray_roi(&f, &val_assets().kill_area, 128, 128);
        let v: Vec<f32> = g.iter().map(|&x| x / 255.0).collect();
        let p_badge = crate::onnx_infer::kill_score(&v).expect("kill onnx");
        assert!(p_badge > 0.5, "badge kill prob {p_badge}");
        // 空白 HP 区 → 三个头都是「空位」类 10
        let hg = resize_gray_roi(&blank, &val_assets().hp_area, 64, 32);
        let hv: Vec<f32> = hg.iter().map(|&x| x / 255.0).collect();
        let raw = crate::onnx_infer::hp_raw(&hv).expect("hp onnx");
        assert_eq!(crate::onnx_infer::hp_decode(&raw), None);
    }

    #[test]
    fn round_ocr_text_keywords() {
        assert_eq!(classify_round_text("VICTORY"), Some(true));
        assert_eq!(classify_round_text("DEFEAT"), Some(false));
        assert_eq!(classify_round_text("回合胜利"), Some(true));
        assert_eq!(classify_round_text("失败"), Some(false));
        assert_eq!(classify_round_text(""), None);
    }

    #[test]
    fn deltaforce_text_rules() {
        assert!(classify_df_ocr("破解成功", "CRACKED", "破解成功"));
        assert!(classify_df_ocr("破解成功", "CRACKED", "CRACKED!"));
        assert!(classify_df_ocr("撤离成功", "EXTRACTED", "EXTRACTED"));
        assert!(!classify_df_ocr("破解成功", "CRACKED", "撤离成功"));
        assert!(classify_df_lobby("开始游戏"));
        assert!(classify_df_lobby("START"));
        assert!(classify_df_lobby("GAME"));
        assert!(classify_df_lobby("大厅游戏"));
        assert!(!classify_df_lobby("准备"));
        assert!(!classify_df_lobby(""));
    }

    #[test]
    fn valorant_damage_arc_points_left() {
        let mut f = dark_frame();
        let (cx, cy) = (BASE_W as f32 / 2.0, BASE_H as f32 / 2.0);
        let r = 410.0f32;
        let y0 = (cy - r - 12.0).max(0.0) as usize;
        let y1 = (cy + r + 12.0).min(BASE_H as f32 - 1.0) as usize;
        let x0 = (cx - r - 12.0).max(0.0) as usize;
        let x1 = (cx + r + 12.0).min(BASE_W as f32 - 1.0) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                if (d - r).abs() <= 5.0 {
                    let ang = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
                    if (ang - 270.0).abs() <= 15.0 {
                        f.put_rgb(x, y, [220, 40, 40]);
                    }
                }
            }
        }
        let d = ValorantDetector::new();
        let arc = d.damage_arc(&f).expect("arc detected");
        assert_eq!(arc_dir_label(arc.0), "左", "angle={} pts={}", arc.0, arc.1);
        assert!(arc.1 >= 600, "pts={}", arc.1);
        assert!(d.damage_arc(&dark_frame()).is_none());
    }

    #[test]
    fn deltaforce_rare_loot_state_machine() {
        let mut d = DeltaForceDetector::new();
        let t0 = Instant::now();
        assert!(d.apply_rare_score(0.3, t0).is_empty());
        let ev = d.apply_rare_score(0.85, t0 + Duration::from_millis(200));
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "deltaforce_rare_loot");
        // 没降到 rearm 阈值以下不重新武装
        assert!(d.apply_rare_score(0.9, t0 + Duration::from_millis(900)).is_empty());
        assert!(d.apply_rare_score(0.2, t0 + Duration::from_millis(1000)).is_empty());
        let ev2 = d.apply_rare_score(0.85, t0 + Duration::from_millis(1600));
        assert_eq!(ev2.len(), 1, "rearmed event");
        // 大厅里抑制
        assert!(d.apply_rare_score(0.2, t0 + Duration::from_millis(1700)).is_empty());
        d.lobby = true;
        assert!(d.apply_rare_score(0.9, t0 + Duration::from_millis(2500)).is_empty());
    }

    #[test]
    fn rare_loot_onnx_runs() {
        let wave = vec![0.0f32; 32000];
        let raw = crate::onnx_infer::rare_loot_raw(&wave).expect("rare_loot onnx");
        let p = crate::onnx_infer::rare_loot_score(&wave).expect("rare_loot score");
        assert!(raw.is_finite(), "raw={raw}");
        assert!(p.is_finite() && (0.0..=1.0).contains(&p), "raw={raw} p={p}");
    }

    #[test]
    fn game_audio_tap_starts_without_panicking() {
        match crate::game_audio::GameAudioTap::start() {
            Ok(tap) => {
                let t0 = Instant::now();
                let mut got = false;
                while t0.elapsed() < Duration::from_millis(4500) {
                    if tap.window_16k().is_some() {
                        got = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                eprintln!(
                    "[test] GameAudioTap started (device rate ok), window_16k={got}, buffered={}",
                    tap.buffered()
                );
            }
            Err(e) => eprintln!("[test] GameAudioTap skipped: {e}"),
        }
    }

    fn load_probe_bgra(name: &str, tw: usize, th: usize) -> (Vec<u8>, usize, usize) {
        let path = format!("{}/../design-src/crops/{}", env!("CARGO_MANIFEST_DIR"), name);
        let img = image::open(&path)
            .unwrap_or_else(|e| panic!("open {path}: {e}"))
            .to_rgb8();
        let (iw, ih) = (img.width() as usize, img.height() as usize);
        let raw = img.as_raw();
        let mut out = vec![0u8; tw * th * 4];
        for y in 0..th {
            let sy = y * ih / th;
            for x in 0..tw {
                let sx = x * iw / tw;
                let o = (y * tw + x) * 4;
                let p = &raw[(sy * iw + sx) * 3..];
                out[o] = p[2];
                out[o + 1] = p[1];
                out[o + 2] = p[0];
                out[o + 3] = 255;
            }
        }
        (out, tw, th)
    }

    /// 忽略的 OCR 模型/ONNX Runtime 对比基准：
    /// `FIELD75_OCR_MODEL=<onnx>` `FIELD75_OCR_DICT=<dict.txt>` `FIELD75_OCR_BGR=1` `ORT_DYLIB_PATH=<dll>`
    /// `cargo test --release ocr_model_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn ocr_model_bench() {
        let crops = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("design-src")
            .join("crops");
        let load = |p: std::path::PathBuf| -> Frame {
            let img = image::open(&p)
                .unwrap_or_else(|e| panic!("打开 {} 失败：{e}", p.display()))
                .to_rgb8();
            Frame::from_rgb_2560(img.as_raw(), img.width() as usize, img.height() as usize)
        };
        let val2 = load(crops.join("vision-probe-valorant2.png"));
        let f27 = load(crops.join("val-video").join("f_27.0.png"));
        let df = load(crops.join("vision-probe-deltaforce2-1080p.png"));
        let a = val_assets();
        let ta = a.cfg.round_config.as_ref().unwrap().text_area.clone();
        let wide = RoiCfg { x: 1020, y: 195, width: 520, height: 170 };
        let safe = df_rect_roi((742.0, 349.0, 147.0, 32.0));
        let extract = df_rect_roi((320.0, 266.0, 640.0, 122.0));
        let lobby = df_rect_roi((92.0, 29.0, 74.0, 35.0));
        let c_val2 = crop_rgb_roi(&val2, &ta);
        let c_f27_ta = crop_rgb_roi(&f27, &ta);
        let c_f27_wide = crop_rgb_roi(&f27, &wide);
        let c_safe = crop_rgb_roi(&df, &safe);
        let c_extract = crop_rgb_roi(&df, &extract);
        let c_lobby = crop_rgb_roi(&df, &lobby);
        println!(
            "OCR_BENCH model={:?} dict={:?} bgr={:?}",
            std::env::var("FIELD75_OCR_MODEL").ok(),
            std::env::var("FIELD75_OCR_DICT").ok(),
            std::env::var("FIELD75_OCR_BGR").ok()
        );
        let bench = |label: &str, rgb: &[u8], w: usize, h: usize, n: usize| {
            let mut text = String::new();
            for _ in 0..2 {
                text = crate::onnx_infer::ocr_text(rgb, w, h).unwrap();
            }
            let t = Instant::now();
            for _ in 0..n {
                let _ = crate::onnx_infer::ocr_text(rgb, w, h).unwrap();
            }
            println!(
                "OCR {label}: {:.2} ms/call  (tw={}, {w}x{h}, text={text:?})",
                t.elapsed().as_secs_f64() * 1000.0 / n as f64,
                (((w as f32 * 48.0 / h as f32).round() as usize).clamp(32, 640))
            );
        };
        bench("val2_ta", &c_val2, ta.width as usize, ta.height as usize, 20);
        bench("f27_ta", &c_f27_ta, ta.width as usize, ta.height as usize, 20);
        bench("f27_wide", &c_f27_wide, wide.width as usize, wide.height as usize, 20);
        bench("delta_safe", &c_safe, safe.width as usize, safe.height as usize, 20);
        bench("delta_extract", &c_extract, extract.width as usize, extract.height as usize, 20);
        bench("delta_lobby", &c_lobby, lobby.width as usize, lobby.height as usize, 20);
        for tw in [64usize, 100, 147, 221, 252, 320, 640] {
            let rgb = vec![10u8; tw * 48 * 3];
            bench("sweep", &rgb, tw, 48, 20);
        }
    }

    /// 忽略的性能探针：`cargo test bench_timing -- --ignored --nocapture`。
    #[test]
    #[ignore]
    fn bench_timing() {
        let t = Instant::now();
        for _ in 0..20 {
            let _ = crate::onnx_infer::rare_loot_score(&vec![0.0f32; 32000]).unwrap();
        }
        eprintln!("rare_loot onnx avg {:?}", t.elapsed() / 20);
        let g = vec![0.1f32; 128 * 128];
        let t = Instant::now();
        for _ in 0..50 {
            let _ = crate::onnx_infer::kill_score(&g).unwrap();
        }
        eprintln!("kill onnx avg {:?}", t.elapsed() / 50);
        let h = vec![0.1f32; 32 * 64];
        let t = Instant::now();
        for _ in 0..50 {
            let _ = crate::onnx_infer::hp_raw(&h).unwrap();
        }
        eprintln!("hp onnx avg {:?}", t.elapsed() / 50);
        let rgb = vec![20u8; 640 * 244 * 3];
        let t = Instant::now();
        for _ in 0..10 {
            let _ = crate::onnx_infer::ocr_text(&rgb, 640, 244).unwrap();
        }
        eprintln!(
            "ocr crop 640x244 (input ~126x48) onnx avg {:?}",
            t.elapsed() / 10
        );
        // 帧包装：原生 1080p BGRA 复制（不再整屏重采样）
        let (val_bgra, sw, sh) = load_probe_bgra("vision-probe-valorant2.png", 1920, 1080);
        let t = Instant::now();
        for _ in 0..20 {
            let _ = Frame::from_bgra_2560(&val_bgra, sw, sh);
        }
        eprintln!("frame copy 1080p BGRA avg {:?}", t.elapsed() / 20);

        // VALORANT：合成 1080p 原生图（jett 技能栏/徽章/100 血/VICTORY）连续 20 帧（200ms/帧）
        let base = Instant::now();
        let mut d = ValorantDetector::new();
        let _ = d.detect(&Frame::from_bgra_2560(&val_bgra, sw, sh), base);
        let mut total = Duration::ZERO;
        for i in 0..20 {
            let frame = Frame::from_bgra_2560(&val_bgra, sw, sh);
            let ts = Instant::now();
            let r = d.detect(&frame, base + Duration::from_millis(200 * (i + 1) as u64));
            total += ts.elapsed();
            if i == 0 {
                eprintln!(
                    "valorant frame events={:?} detail={}",
                    r.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
                    r.detail
                );
            }
        }
        eprintln!(
            "valorant native detect avg {:?} => {:.1} fps (detect only)",
            total / 20,
            20.0 / total.as_secs_f64().max(1e-9)
        );

        // 三角洲：图标 + OCR + rare_loot 音频
        let (df_bgra, sw2, sh2) = load_probe_bgra("vision-probe-deltaforce2.png", 1920, 1080);
        let base = Instant::now();
        let mut dd = DeltaForceDetector::new();
        let _ = dd.detect(&Frame::from_bgra_2560(&df_bgra, sw2, sh2), base);
        let mut total = Duration::ZERO;
        for i in 0..20 {
            let frame = Frame::from_bgra_2560(&df_bgra, sw2, sh2);
            let ts = Instant::now();
            let r = dd.detect(&frame, base + Duration::from_millis(200 * (i + 1) as u64));
            total += ts.elapsed();
            if i == 0 {
                eprintln!(
                    "delta frame events={:?} detail={}",
                    r.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
                    r.detail
                );
            }
        }
        eprintln!(
            "delta native detect avg {:?} => {:.1} fps (detect only)",
            total / 20,
            20.0 / total.as_secs_f64().max(1e-9)
        );
        let wave = vec![0.0f32; 32000];
        let t = Instant::now();
        for _ in 0..20 {
            let _ = dd.audio_step(&wave, base);
        }
        eprintln!("delta rare_loot audio avg {:?} per 200ms frame-budget", t.elapsed() / 20);
    }

    #[test]
    fn frame_uniform_scale_16_10_mapping() {
        // 逻辑像素 (1002,1308) 在 2560×1600 下按 HUD 等比缩放映射到原生 (971,1453)。
        let (w, h) = (2560usize, 1600usize);
        let mut rgb = vec![8u8; w * h * 3];
        let o = (1453usize * w + 971usize) * 3;
        rgb[o] = 255;
        rgb[o + 1] = 255;
        rgb[o + 2] = 255;
        let f = Frame::from_rgb_2560(&rgb, w, h);
        assert_eq!(f.rgb_at(1002, 1308), [255, 255, 255], "16:10 等比 HUD 映射");
        assert_eq!(f.rgb_at(1001, 1308), [8, 8, 8]);
    }

    #[test]
    fn hp_digits_decode_to_number() {
        assert_eq!(crate::onnx_infer::hp_decode(&[(1, 0.0), (0, 0.0), (0, 0.0)]), Some(100));
        assert_eq!(crate::onnx_infer::hp_decode(&[(0, 0.0), (3, 0.0), (10, 0.0)]), Some(3));
        assert_eq!(crate::onnx_infer::hp_decode(&[(10, 0.0), (10, 0.0), (10, 0.0)]), None);
    }

    #[test]
    fn deltaforce_icon_matches_by_white_glyph_shape() {
        let a = df_assets();
        let icon = a
            .icons
            .iter()
            .position(|i| i.name == "headshot_kill")
            .expect("headshot_kill icon");
        let mut f = dark_frame();
        // 80×80 白色 glyph（从 64×64 alpha 最近邻放大）
        let (ox, oy, size) = (1500i32, 260i32, 80usize);
        for y in 0..size {
            for x in 0..size {
                let tx = x * 64 / size;
                let ty = y * 64 / size;
                if a.icons[icon].alpha[ty * 64 + tx] > 0.45 {
                    f.put_rgb((ox + x as i32) as usize, (oy + y as i32) as usize, [255, 255, 255]);
                }
            }
        }
        let mut det = DeltaForceDetector::new();
        let now = Instant::now();
        let r1 = det.detect(&f, now);
        let r2 = det.detect(&f, now + Duration::from_millis(150));
        let all: Vec<_> = r1.events.into_iter().chain(r2.events).collect();
        assert!(
            all.iter().any(|e| e.kind == "deltaforce_headshot_kill"),
            "expected deltaforce_headshot_kill, got {all:?} matches={:?}",
            df_matches(&f).iter().map(|m| (m.icon, m.score)).collect::<Vec<_>>()
        );
    }
}
