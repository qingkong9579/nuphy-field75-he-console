//! 云端预设 → Field75 HE V2 逐键缩略预览的纯逻辑。
//!
//! 迈从社区的原始预设面向它自己的多种配列；[`crate::mhub::Draft`] 已把灯位
//! 转成 Field75 HE V2 的 88 个灯槽。这里只决定「此刻显示哪一帧」和「每个
//! 实体键帽怎么着色」，UI 用真实 `model.keys` 坐标把结果画成这台键盘。
//! 与官网缩略图的共同点：预览是完整键盘 + 逐键颜色，不是三色条或抽象色卡。
//! 不同点（也是本应用专属）：外形、空槽与 83 个可编程灯位属于 Field75 HE V2。

use crate::mhub::CloudKind;
use crate::model;

/// 卡片预览的目标宽度（逻辑像素，1× 缩放）。高度由本机布局纵横比计算。
pub const PREVIEW_WIDTH: f32 = 232.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapStyle {
    pub fill: [u8; 3],
    pub legend: [u8; 3],
    /// 实体键有独立可寻址 LED；G1–G8 / Vol- / ☀+ 为 false。
    pub programmable: bool,
    /// 本帧携带非黑色。黑色/缺省槽显示未点的实体键色，而不是伪装成彩色灯。
    pub lit: bool,
}

fn mix(base: [u8; 3], top: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
    [f(base[0], top[0]), f(base[1], top[1]), f(base[2], top[2])]
}

fn luma(c: [u8; 3]) -> u32 {
    (c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114) / 1000
}

/// 继承主界面的实体配色：橙色 Esc / Enter / 方向键、浅色功能 / 修饰键、深色字母区；
/// 已点亮的 LED 取转换后的原始 RGB，以高占比混合到键帽底色上，保留一点实体键帽个性。
/// 黑色表示转换结果里此槽未配置/熄灭，回到未点亮键帽色。
pub fn cap_style(label: &str, led: Option<usize>, colors: &[[u8; 3]]) -> CapStyle {
    let Some(led) = led else {
        // 无独立 RGB 的物理键：比可编程键更灰、更低调，不因转换结果而变色。
        let base = match label {
            "G1" | "G2" | "G3" | "G4" | "G5" | "G6" | "G7" | "G8" => [0x5b, 0x59, 0x54],
            _ => [0x55, 0x53, 0x4e], // Vol- / ☀+
        };
        return CapStyle {
            fill: base,
            legend: [0xde, 0xda, 0xd1],
            programmable: false,
            lit: false,
        };
    };

    let (base, tint) = if model::is_orange_key(label) {
        ([0xe8, 0x4a, 0x12], 0.86)
    } else if model::is_white_key(label) {
        ([0xf1, 0xef, 0xe9], 0.90)
    } else {
        ([0x3a, 0x3c, 0x38], 0.93)
    };
    let color = colors.get(led).copied().unwrap_or([0, 0, 0]);
    let lit = color != [0, 0, 0];
    let fill = if lit { mix(base, color, tint) } else { base };
    CapStyle {
        fill,
        // 小键帽字样只有 5px 左右，浅底更早切深字，避免亮绿/青底上的白字发虚。
        legend: if luma(fill) >= 120 { [0x26, 0x25, 0x22] } else { [0xff, 0xfb, 0xf2] },
        programmable: true,
        lit,
    }
}

/// 一帧在 10 ms 单位（百分之一秒）延迟表里的持续时长；缺失或非法回退 40 ms。
fn delay_ms(delays_cs: &[u16], idx: usize) -> u64 {
    let cs = delays_cs.get(idx).copied().unwrap_or(4).max(2);
    u64::from(cs) * 10
}

/// GIF 缩略循环播放的当前帧。按转换后每帧真实延迟定时，非固定帧率；
/// 与官网一样多张卡片共用同一时间基准，但每张按自己的延迟走。
pub fn gif_frame_index(frame_count: usize, delays_cs: &[u16], elapsed_ms: u64) -> usize {
    if frame_count <= 1 {
        return 0;
    }
    let total: u64 = (0..frame_count).map(|i| delay_ms(delays_cs, i)).sum();
    if total == 0 {
        return 0;
    }
    let mut pos = elapsed_ms % total;
    for i in 0..frame_count {
        let d = delay_ms(delays_cs, i);
        if pos < d {
            return i;
        }
        pos -= d;
    }
    frame_count - 1
}

/// 选择卡片缩略图当前帧。静态预设永远第一帧；GIF 仅在动效开启时随时间轮播。
/// 未解码/不可用卡片返回 None，由 UI 画一个变暗的空键盘轮廓。
pub fn visible_frame<'a>(
    frames: &'a [Vec<[u8; 3]>],
    delays_cs: &[u16],
    kind: CloudKind,
    elapsed_ms: u64,
    animate: bool,
) -> Option<&'a [[u8; 3]]> {
    if frames.is_empty() {
        return None;
    }
    let idx = match kind {
        CloudKind::Still => 0,
        CloudKind::Gif if animate => gif_frame_index(frames.len(), delays_cs, elapsed_ms),
        CloudKind::Gif => 0,
    };
    frames.get(idx).map(Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_frame_selection_respects_each_converted_delay_and_wraps() {
        // 50 ms + 30 ms = 80 ms 周期；不是平均分帧。
        let delays = [5, 3];
        for (elapsed, want) in [
            (0, 0),
            (49, 0),
            (50, 1),
            (79, 1),
            (80, 0),
            (109, 0),
            (130, 1),
            (160, 0),
            (10_079, 1),
        ] {
            assert_eq!(gif_frame_index(2, &delays, elapsed), want, "elapsed={elapsed}");
        }
    }

    #[test]
    fn gif_frame_selection_handles_single_frame_bad_delays_and_static() {
        assert_eq!(gif_frame_index(0, &[], 999), 0);
        assert_eq!(gif_frame_index(1, &[0], 999), 0);
        // 延迟缺失/0 回退 40 ms，不允许零宽帧卡住或除零。
        assert_eq!(gif_frame_index(2, &[0, 3], 19), 0);
        assert_eq!(gif_frame_index(2, &[0, 3], 20), 1);
        assert_eq!(gif_frame_index(2, &[0, 3], 40), 1);
        assert_eq!(gif_frame_index(2, &[0, 3], 50), 0);
        assert_eq!(gif_frame_index(2, &[5], 49), 0);
        assert_eq!(gif_frame_index(2, &[5], 50), 1);
        assert_eq!(gif_frame_index(2, &[5], 89), 1);
        assert_eq!(gif_frame_index(2, &[5], 90), 0);

        let frames = vec![vec![[255, 0, 0]; 88], vec![[0, 255, 0]; 88]];
        assert_eq!(
            visible_frame(&frames, &[5, 3], CloudKind::Still, 55, true).unwrap()[0],
            [255, 0, 0]
        );
        assert_eq!(
            visible_frame(&frames, &[5, 3], CloudKind::Gif, 55, true).unwrap()[0],
            [0, 255, 0]
        );
        assert_eq!(
            visible_frame(&frames, &[5, 3], CloudKind::Gif, 55, false).unwrap()[0],
            [255, 0, 0],
            "缩略动效关闭时 GIF 也固定首帧"
        );
        assert!(visible_frame(&[], &[], CloudKind::Gif, 0, true).is_none());
    }

    #[test]
    fn keycap_colors_follow_converted_led_slots_and_nonled_stays_physical() {
        let mut colors = vec![[0u8; 3]; 88];
        colors[41] = [255, 0, 0]; // Esc
        colors[0] = [0, 222, 176]; // J
        colors[80] = [255, 255, 255]; // Space
        let esc = cap_style("Esc", Some(41), &colors);
        assert!(esc.lit && esc.programmable);
        assert!(esc.fill[0] > 230 && esc.fill[1] < 80, "红色应主导 Esc: {:?}", esc.fill);
        assert_eq!(esc.legend, [0xff, 0xfb, 0xf2]);

        let j = cap_style("J", Some(0), &colors);
        assert!(j.lit && j.fill[1] > 190 && j.fill[0] < 60, "J 用槽 0: {:?}", j.fill);
        assert_eq!(j.legend, [0x26, 0x25, 0x22], "fill={:?} luma={}", j.fill, luma(j.fill));

        let g1 = cap_style("G1", None, &colors);
        assert!(!g1.programmable && !g1.lit);
        let blank = cap_style("G1", None, &[]);
        assert_eq!(g1, blank, "无 RGB 的功能键不读取任何灯效槽");
        assert_eq!(g1.fill, [0x5b, 0x59, 0x54]);

        let off = vec![[0u8; 3]; 88];
        let off_j = cap_style("J", Some(0), &off);
        assert!(!off_j.lit, "黑色是未点亮，不能标成已配置彩灯");
        assert_eq!(off_j.fill, [0x3a, 0x3c, 0x38], "未点亮的普通键回到深色键帽底");
    }
}
