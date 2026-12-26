//! 任意颜色取色器的纯计算部分：HSV ↔ RGB888、HEX / 十进制通道解析。
//! 不依赖 GPUI，便于对每个输入模型做单元测试；UI 事件在 main.rs。

/// RGB888 → HSV：H 为 0..360 度，S / V 为 0..1。灰色 / 黑色的 H 无定义，返回 0。
pub fn rgb_to_hsv(rgb: [u8; 3]) -> [f32; 3] {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let s = if max == 0.0 { 0.0 } else { delta / max };
    let mut h = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    } * 60.0;
    if h >= 360.0 {
        h -= 360.0;
    }
    [h, s, max]
}

/// HSV → RGB888：H 自动归一化到 0..360，S / V 限制到 0..1，四舍五入回 8 bit。
pub fn hsv_to_rgb(hsv: [f32; 3]) -> [u8; 3] {
    let h = if hsv[0].is_finite() { hsv[0].rem_euclid(360.0) } else { 0.0 };
    let s = if hsv[1].is_finite() { hsv[1].clamp(0.0, 1.0) } else { 0.0 };
    let v = if hsv[2].is_finite() { hsv[2].clamp(0.0, 1.0) } else { 0.0 };
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

/// 解析 `#RGB` / `#RRGGBB`，`#` 可省略；不接受 alpha、符号或其它字符。
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let raw = text.trim();
    let s = raw.strip_prefix('#').unwrap_or(raw);
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    match s.len() {
        3 => {
            let bytes = s.as_bytes();
            let r = nibble(bytes[0])?;
            let g = nibble(bytes[1])?;
            let b = nibble(bytes[2])?;
            Some([r * 17, g * 17, b * 17])
        }
        6 => {
            let bytes = s.as_bytes();
            let pair = |a: usize| -> Option<u8> {
                Some((nibble(bytes[a])? << 4) | nibble(bytes[a + 1])?)
            };
            Some([pair(0)?, pair(2)?, pair(4)?])
        }
        _ => None,
    }
}

pub fn hex_code(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// RGB 通道文本框：只接受十进制 0..255（允许首尾空白）。
pub fn parse_channel(text: &str) -> Option<u8> {
    let s = text.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u16>().ok().filter(|n| *n <= 255).map(|n| n as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_primaries_and_arbitrary_color() {
        assert_eq!(hsv_to_rgb([0.0, 1.0, 1.0]), [255, 0, 0]);
        assert_eq!(hsv_to_rgb([120.0, 1.0, 1.0]), [0, 255, 0]);
        assert_eq!(hsv_to_rgb([240.0, 1.0, 1.0]), [0, 0, 255]);
        assert_eq!(hsv_to_rgb([210.0, 0.5, 0.8]), [102, 153, 204]);
        assert_eq!(hsv_to_rgb([360.0, 1.0, 1.0]), [255, 0, 0]);
        assert_eq!(hsv_to_rgb([-120.0, 1.0, 1.0]), [0, 0, 255]);
        assert_eq!(hsv_to_rgb([77.0, 0.0, 0.5]), [128, 128, 128]);
        assert_eq!(hsv_to_rgb([77.0, 1.0, 0.0]), [0, 0, 0]);
    }

    #[test]
    fn rgb_to_hsv_expected_values() {
        assert_eq!(rgb_to_hsv([255, 0, 0]), [0.0, 1.0, 1.0]);
        let green = rgb_to_hsv([0, 255, 0]);
        assert_eq!([green[1], green[2]], [1.0, 1.0]);
        assert!((green[0] - 120.0).abs() < 1e-4);
        let blue = rgb_to_hsv([0, 0, 255]);
        assert_eq!([blue[1], blue[2]], [1.0, 1.0]);
        assert!((blue[0] - 240.0).abs() < 1e-4);
        assert_eq!(rgb_to_hsv([128, 128, 128]), [0.0, 0.0, 128.0 / 255.0]);
        assert_eq!(rgb_to_hsv([0, 0, 0]), [0.0, 0.0, 0.0]);
        let magenta = rgb_to_hsv([255, 0, 255]);
        assert!((magenta[0] - 300.0).abs() < 1e-4);
    }

    #[test]
    fn rgb_hsv_roundtrip_covers_all_byte_channels() {
        // 代表性网格 + 全部通道极值；不要求无彩色 RGB 的 H 保留（H 在黑色/灰色无意义）。
        for r in [0u8, 1, 2, 7, 16, 51, 64, 85, 127, 128, 170, 200, 254, 255] {
            for g in [0u8, 1, 3, 18, 64, 102, 128, 153, 220, 255] {
                for b in [0u8, 1, 5, 17, 63, 119, 128, 204, 254, 255] {
                    let rgb = [r, g, b];
                    assert_eq!(hsv_to_rgb(rgb_to_hsv(rgb)), rgb, "roundtrip {rgb:?}");
                }
            }
        }
    }

    #[test]
    fn hex_accepts_short_long_optional_hash_and_case() {
        assert_eq!(parse_hex("#3a7bd5"), Some([0x3a, 0x7b, 0xd5]));
        assert_eq!(parse_hex("3A7BD5"), Some([0x3a, 0x7b, 0xd5]));
        assert_eq!(parse_hex(" #abc "), Some([0xaa, 0xbb, 0xcc]));
        assert_eq!(parse_hex("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_hex("#000"), Some([0, 0, 0]));
        assert_eq!(parse_hex("#3A7BD5"), Some([58, 123, 213]));
        for bad in ["", "#", "#f", "#1234", "#12345", "#1234567", "#GGGGGG", "##fff", "rgb(1,2,3)", "-ffffff"] {
            assert_eq!(parse_hex(bad), None, "should reject {bad:?}");
        }
        assert_eq!(hex_code([0x3a, 0x7b, 0xd5]), "#3A7BD5");
    }

    #[test]
    fn rgb_channels_accept_only_zero_to_255_decimals() {
        assert_eq!(parse_channel("0"), Some(0));
        assert_eq!(parse_channel(" 123 "), Some(123));
        assert_eq!(parse_channel("255"), Some(255));
        assert_eq!(parse_channel("0007"), Some(7));
        for bad in ["", "256", "999", "-1", "+1", "0x10", "12.5", "abc", "1 2", "²"] {
            assert_eq!(parse_channel(bad), None, "should reject {bad:?}");
        }
    }
}
