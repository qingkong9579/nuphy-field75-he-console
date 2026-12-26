//! 迈从 M HUB 公开云端社区的只读客户端 + 灯效转换。
//!
//! 只访问官方 Web 客户端同款公开列表接口：
//!   POST https://www.maicong.cn/mchose/cloud/community
//! 只处理灯光类目 1002（静态逐键）与 1003（GIF 帧灯）。
//! 不登录、不携带 cookie/token、不调用上传/分享/删除接口。

use std::collections::{BTreeMap, HashMap};
use std::io::{BufWriter, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::model::Model;
use crate::media;

pub const CLOUD_MODELS: [&str; 4] = ["Ace 75", "G75 V2", "GT 75", "Jet 75"];
const API_URL: &str = "https://www.maicong.cn/mchose/cloud/community";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub const GIF_W: u32 = 320;
pub const GIF_H: u32 = 240;
pub const MAX_GIF_FRAMES: usize = 240;
const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
const MAX_UNPACKED: usize = 64 * 1024 * 1024;
const MAX_RESPONSE: usize = 32 * 1024 * 1024;
const CANCELLED: &str = "云端请求已取消";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum CloudKind {
    Still,
    Gif,
}

impl CloudKind {
    pub fn category2(self) -> u32 {
        match self {
            Self::Still => 1002,
            Self::Gif => 1003,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Still => "静态灯光",
            Self::Gif => "GIF 灯效",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Self::Still => "静态",
            Self::Gif => "GIF",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CloudContent {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(rename = "dataScope", default)]
    pub data_scope: Option<String>,
    #[serde(rename = "shareCode", default)]
    pub share_code: Option<String>,
    #[serde(rename = "__compressBase64__", default)]
    pub compressed: Option<String>,
    #[serde(default)]
    pub frames: Option<serde_json::Value>,
    #[serde(rename = "createName", default)]
    pub create_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CloudItem {
    #[serde(default)]
    pub id: u64,
    #[serde(rename = "createName", default)]
    pub create_name: Option<String>,
    #[serde(rename = "deviceName", default)]
    pub device_name: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(rename = "downNum", default)]
    pub down_num: Option<u64>,
    #[serde(rename = "likeNum", default)]
    pub like_num: Option<u64>,
    #[serde(rename = "collectNum", default)]
    pub collect_num: Option<u64>,
    #[serde(rename = "category2", default)]
    pub category2: Option<u32>,
    #[serde(default)]
    pub content: Option<CloudContent>,
}

impl CloudItem {
    pub fn title(&self) -> String {
        self.content
            .as_ref()
            .and_then(|c| c.name.as_deref())
            .and_then(|s| clean_text(s, 64))
            .unwrap_or_else(|| format!("预设 #{}", self.id))
    }
    pub fn author(&self) -> String {
        self.create_name
            .as_deref()
            .or_else(|| self.content.as_ref().and_then(|c| c.create_name.as_deref()))
            .and_then(|s| clean_text(s, 32))
            .unwrap_or_else(|| "匿名作者".to_string())
    }
    pub fn device(&self) -> String {
        self.device_name
            .as_deref()
            .and_then(|s| clean_text(s, 24))
            .unwrap_or_else(|| "未知型号".to_string())
    }
}

/// 本地收藏一条云端预设所需的最小持久化结构（含原始载荷，离线也能预览/导入）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudFavorite {
    pub kind: CloudKind,
    pub item: CloudItem,
}

/// 社区标题/作者是远端可控文本：压平换行和空白，去掉双向控制符/零宽字符，再限制长度，
/// 避免卡片布局被撑坏或场景名里出现不可见控制码。
fn clean_text(raw: &str, max_chars: usize) -> Option<String> {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        let code = ch as u32;
        let invisible = matches!(
            code,
            0x061C | 0x200B | 0x200E | 0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        );
        if invisible {
            continue;
        }
        if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > max_chars {
        let mut cut: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        cut.push('…');
        Some(cut)
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Deserialize)]
struct CloudResponse {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    data: Option<CloudData>,
}

#[derive(Deserialize)]
struct CloudData {
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    list: Vec<CloudItem>,
}

pub struct CloudPage {
    pub total: u64,
    pub items: Vec<CloudItem>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawFrame {
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    data: Vec<RawLed>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawLed {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "selectColor", default)]
    select_color: Option<String>,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Deserialize)]
struct InnerFrames {
    #[serde(default)]
    frames: Vec<RawFrame>,
}

pub fn fetch_page_query(
    model: &str,
    kind: CloudKind,
    page: u32,
    size: u32,
    keyword: &str,
) -> Result<CloudPage, String> {
    let payload = serde_json::json!({
        "category1": 1,
        "category2": kind.category2(),
        "deviceName": [model],
        "tag": "",
        "keyword": keyword.trim(),
        "sort": 2,
        "page": page,
        "size": size.clamp(1, 100),
    });
    let agent = ureq::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(UA)
        .build();
    let response = agent
        .post(API_URL)
        .set("Accept", "application/json, text/plain, */*")
        .set("Content-Type", "application/json")
        .set("Origin", "https://www.mchose.com.cn")
        .set("Referer", "https://www.mchose.com.cn/")
        .send_string(&payload.to_string());
    let response = match response {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return Err(format!("迈从云端返回 HTTP {code}")),
        Err(e) => return Err(format!("无法连接迈从云端：{e}")),
    };
    let mut reader = response.into_reader();
    let mut raw_body = Vec::new();
    reader
        .by_ref()
        .take((MAX_RESPONSE + 1) as u64)
        .read_to_end(&mut raw_body)
        .map_err(|e| format!("读取云端响应失败：{e}"))?;
    if raw_body.len() > MAX_RESPONSE {
        return Err(format!(
            "云端响应超过 {} MiB 上限",
            MAX_RESPONSE / (1024 * 1024)
        ));
    }
    let body = String::from_utf8(raw_body).map_err(|_| "云端响应不是 UTF-8".to_string())?;
    let parsed: CloudResponse = serde_json::from_str(&body)
        .map_err(|e| format!("云端响应解析失败：{e}"))?;
    if parsed.code != 200 {
        return Err(format!(
            "迈从云端业务码 {}：{}",
            parsed.code,
            parsed.message.unwrap_or_else(|| "请求失败".into())
        ));
    }
    let data = parsed.data.ok_or_else(|| "云端响应缺少 data".to_string())?;
    let total = data.total.unwrap_or(data.list.len() as u64);
    Ok(CloudPage { total, items: data.list })
}

// ---------------------------------------------------------------------------
// ZIP（仅 data.json 单文件） + base64 解码
// ---------------------------------------------------------------------------

fn u16_le(b: &[u8], off: usize) -> Option<usize> {
    Some(u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]) as usize)
}

fn u32_le(b: &[u8], off: usize) -> Option<usize> {
    Some(u32::from_le_bytes([
        *b.get(off)?,
        *b.get(off + 1)?,
        *b.get(off + 2)?,
        *b.get(off + 3)?,
    ]) as usize)
}

fn zip_read_data_json(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 22 || &bytes[..4] != b"PK\x03\x04" {
        return Err("压缩载荷不是 ZIP".into());
    }
    // 找 End Of Central Directory（末尾最多 22 + 65535 字节注释）
    let tail_start = bytes.len().saturating_sub(65_557);
    let eocd = (tail_start..=bytes.len().saturating_sub(4))
        .rev()
        .find(|&i| bytes.get(i..i + 4) == Some(b"PK\x05\x06"))
        .ok_or_else(|| "ZIP 缺少目录结尾".to_string())?;
    let entries = u16_le(bytes, eocd + 10).ok_or("ZIP 目录损坏")?;
    let mut cd = u32_le(bytes, eocd + 16).ok_or("ZIP 目录损坏")?;
    for _ in 0..entries {
        if bytes.get(cd..cd + 4) != Some(b"PK\x01\x02") {
            return Err("ZIP 中央目录损坏".into());
        }
        let method = u16_le(bytes, cd + 10).ok_or("ZIP 目录损坏")?;
        let comp_size = u32_le(bytes, cd + 20).ok_or("ZIP 目录损坏")?;
        let uncomp_size = u32_le(bytes, cd + 24).ok_or("ZIP 目录损坏")?;
        let name_len = u16_le(bytes, cd + 28).ok_or("ZIP 目录损坏")?;
        let extra_len = u16_le(bytes, cd + 30).ok_or("ZIP 目录损坏")?;
        let comment_len = u16_le(bytes, cd + 32).ok_or("ZIP 目录损坏")?;
        let local = u32_le(bytes, cd + 42).ok_or("ZIP 目录损坏")?;
        let name = bytes.get(cd + 46..cd + 46 + name_len).ok_or("ZIP 目录越界")?;
        if name == b"data.json" {
            if comp_size > MAX_ARCHIVE || uncomp_size > MAX_UNPACKED {
                return Err("云端压缩数据超过大小上限".into());
            }
            if bytes.get(local..local + 4) != Some(b"PK\x03\x04") {
                return Err("ZIP 本地文件头损坏".into());
            }
            let ln = u16_le(bytes, local + 26).ok_or("ZIP 头损坏")?;
            let le = u16_le(bytes, local + 28).ok_or("ZIP 头损坏")?;
            let start = local + 30 + ln + le;
            let packed = bytes.get(start..start + comp_size).ok_or("ZIP 数据越界")?;
            let mut out = Vec::with_capacity(uncomp_size.min(MAX_UNPACKED));
            match method {
                0 => out.extend_from_slice(packed),
                8 => {
                    let mut decoder = flate2::read::DeflateDecoder::new(Cursor::new(packed));
                    decoder
                        .by_ref()
                        .take((MAX_UNPACKED + 1) as u64)
                        .read_to_end(&mut out)
                        .map_err(|e| format!("ZIP 解压失败：{e}"))?;
                }
                other => return Err(format!("不支持的 ZIP 压缩方法 {other}")),
            }
            if out.len() > MAX_UNPACKED {
                return Err("解压后的预设超过大小上限".into());
            }
            return String::from_utf8(out).map_err(|_| "data.json 不是 UTF-8".into());
        }
        cd += 46 + name_len + extra_len + comment_len;
    }
    Err("ZIP 内缺少 data.json".into())
}

fn decode_frames(content: &CloudContent) -> Result<Vec<RawFrame>, String> {
    let inner = if let Some(b64) = content.compressed.as_deref() {
        if b64.len() > MAX_ARCHIVE * 2 {
            return Err("云端压缩载荷过大".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| "云端压缩载荷不是合法 base64".to_string())?;
        if bytes.len() > MAX_ARCHIVE {
            return Err("云端压缩载荷过大".into());
        }
        let json = zip_read_data_json(&bytes)?;
        serde_json::from_str::<InnerFrames>(&json).map_err(|e| format!("内层 data.json 解析失败：{e}"))?
    } else if let Some(frames) = content.frames.as_ref() {
        InnerFrames {
            frames: serde_json::from_value(frames.clone())
                .map_err(|e| format!("帧数据解析失败：{e}"))?,
        }
    } else {
        return Err("内容既无压缩载荷也无帧数据".into());
    };
    if inner.frames.is_empty() {
        return Err("预设没有帧".into());
    }
    Ok(inner.frames)
}

// ---------------------------------------------------------------------------
// 键名 / 目标灯位映射
// ---------------------------------------------------------------------------

const LETTER_ROLES: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z",
];
const DIGIT_ROLES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const F_ROLES: [&str; 12] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];

fn hid_role(code: i64) -> Option<&'static str> {
    match code {
        4..=29 => Some(LETTER_ROLES[(code - 4) as usize]),
        30..=39 => Some(DIGIT_ROLES[(code - 30) as usize]),
        40 => Some("enter"),
        41 => Some("esc"),
        42 => Some("backspace"),
        43 => Some("tab"),
        44 => Some("space"),
        45 => Some("minus"),
        46 => Some("equal"),
        47 => Some("lbracket"),
        48 => Some("rbracket"),
        49 => Some("backslash"),
        51 => Some("semicolon"),
        52 => Some("quote"),
        53 => Some("grave"),
        54 => Some("comma"),
        55 => Some("period"),
        56 => Some("slash"),
        57 => Some("caps"),
        58..=69 => Some(F_ROLES[(code - 58) as usize]),
        70 => Some("prtsc"),
        74 => Some("home"),
        75 => Some("pgup"),
        76 => Some("del"),
        77 => Some("end"),
        78 => Some("pgdn"),
        79 => Some("right"),
        80 => Some("left"),
        81 => Some("down"),
        82 => Some("up"),
        224 => Some("lctrl"),
        225 => Some("lshift"),
        226 => Some("lalt"),
        227 => Some("win"),
        228 => Some("rctrl"),
        229 => Some("rshift"),
        230 => Some("ralt"),
        300..=303 => Some("space"),
        1 => Some("fn"),
        _ => None,
    }
}

fn name_role(name: &str) -> Option<&'static str> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    let low = n.to_lowercase();
    if low.starts_with("side") {
        return None;
    }
    if let Some(rest) = low.strip_prefix("space") {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            return Some("space");
        }
    }
    match n {
        "↑" => return Some("up"),
        "↓" => return Some("down"),
        "←" => return Some("left"),
        "→" => return Some("right"),
        _ => {}
    }
    if n.len() == 1 {
        let b = n.as_bytes()[0];
        if b.is_ascii_uppercase() {
            return Some(LETTER_ROLES[(b - b'A') as usize]);
        }
        if b.is_ascii_lowercase() {
            return Some(LETTER_ROLES[(b - b'a') as usize]);
        }
        if b.is_ascii_digit() {
            return Some(DIGIT_ROLES[(b - b'0') as usize]);
        }
    }
    let first = n.split_whitespace().next().unwrap_or(n);
    if first.len() == 1 && first.is_ascii() {
        let b = first.as_bytes()[0];
        if let Some(sym) = match b {
            b'-' => Some("minus"),
            b'=' => Some("equal"),
            b'[' => Some("lbracket"),
            b']' => Some("rbracket"),
            b'\\' => Some("backslash"),
            b';' => Some("semicolon"),
            b'\'' => Some("quote"),
            b'`' => Some("grave"),
            b',' => Some("comma"),
            b'.' => Some("period"),
            b'/' => Some("slash"),
            _ => None,
        } {
            return Some(sym);
        }
        if b.is_ascii_uppercase() {
            return Some(LETTER_ROLES[(b - b'A') as usize]);
        }
        if b.is_ascii_lowercase() {
            return Some(LETTER_ROLES[(b - b'a') as usize]);
        }
        if b.is_ascii_digit() {
            return Some(DIGIT_ROLES[(b - b'0') as usize]);
        }
    }
    let compact: String = low.chars().filter(|c| *c != ' ' && *c != '-').collect();
    match compact.as_str() {
        "esc" | "escape" => Some("esc"),
        "tab" => Some("tab"),
        "caps" | "capslock" => Some("caps"),
        "enter" | "return" => Some("enter"),
        "backspace" => Some("backspace"),
        "delete" | "del" => Some("del"),
        "home" => Some("home"),
        "end" => Some("end"),
        "pgup" | "pageup" => Some("pgup"),
        "pgdn" | "pagedown" => Some("pgdn"),
        "prtsc" | "prtscn" | "printscreen" => Some("prtsc"),
        "win" | "windows" => Some("win"),
        "fn" | "fn1" => Some("fn"),
        "shift" => Some("shift"),
        "ctrl" | "control" => Some("ctrl"),
        "alt" => Some("alt"),
        _ => None,
    }
}

fn resolve_role(code: Option<i64>, explicit_name: Option<&str>) -> Option<&'static str> {
    let mut role = explicit_name
        .and_then(name_role)
        .or_else(|| code.and_then(hid_role));
    if let Some(r) = role {
        role = match r {
            "shift" => Some(if code == Some(229) { "rshift" } else { "lshift" }),
            "ctrl" => Some(if code == Some(228) { "rctrl" } else { "lctrl" }),
            "alt" => Some(if code == Some(230) { "ralt" } else { "lalt" }),
            other => Some(other),
        };
    }
    role
}

fn target_role(label: &str, x: f32) -> Option<&'static str> {
    if matches!(label, "Shift" | "Ctrl" | "Alt") {
        let side = if x < 5.0 { "l" } else { "r" };
        return Some(match (side, label) {
            ("l", "Shift") => "lshift",
            ("r", "Shift") => "rshift",
            ("l", "Ctrl") => "lctrl",
            ("r", "Ctrl") => "rctrl",
            (_, "Alt") => {
                if side == "l" {
                    "lalt"
                } else {
                    "ralt"
                }
            }
            _ => return None,
        });
    }
    match label {
        "" => return Some("space"),
        "⌫" => return Some("backspace"),
        "Esc" => return Some("esc"),
        "Tab" => return Some("tab"),
        "Caps" => return Some("caps"),
        "Enter" => return Some("enter"),
        "Win" => return Some("win"),
        "Fn" => return Some("fn"),
        "PrtSc" => return Some("prtsc"),
        "Del" => return Some("del"),
        "Home" => return Some("home"),
        "End" => return Some("end"),
        "PgUp" => return Some("pgup"),
        "PgDn" => return Some("pgdn"),
        "↑" => return Some("up"),
        "↓" => return Some("down"),
        "←" => return Some("left"),
        "→" => return Some("right"),
        "`" => return Some("grave"),
        "-" => return Some("minus"),
        "=" => return Some("equal"),
        "[" => return Some("lbracket"),
        "]" => return Some("rbracket"),
        "\\" => return Some("backslash"),
        ";" => return Some("semicolon"),
        "'" => return Some("quote"),
        "," => return Some("comma"),
        "." => return Some("period"),
        "/" => return Some("slash"),
        _ => {}
    }
    if label.len() == 1 {
        let b = label.as_bytes()[0];
        if b.is_ascii_uppercase() {
            return Some(LETTER_ROLES[(b - b'A') as usize]);
        }
        if b.is_ascii_digit() {
            return Some(DIGIT_ROLES[(b - b'0') as usize]);
        }
    }
    if let Some(n) = label.strip_prefix('F').and_then(|s| s.parse::<usize>().ok()) {
        if (1..=12).contains(&n) {
            return Some(F_ROLES[n - 1]);
        }
    }
    None
}

pub struct TargetMap {
    pub role_to_led: HashMap<&'static str, usize>,
    pub led_positions: Vec<Option<(f32, f32)>>,
}

impl TargetMap {
    pub fn from_model(model: &Model) -> Result<Self, String> {
        let mut role_to_led = HashMap::new();
        for k in &model.keys {
            let Some(led) = k.led else { continue };
            let role = target_role(&k.label, k.x)
                .ok_or_else(|| format!("Field75HE 模型出现未知键帽：{}", k.label))?;
            if role_to_led.insert(role, led).is_some() {
                return Err(format!("Field75HE 模型角色重复：{role}"));
            }
        }
        if role_to_led.len() != 83 {
            return Err(format!("Field75HE 目标映射应为 83 键，实际 {}", role_to_led.len()));
        }
        Ok(Self { role_to_led, led_positions: model.led_positions() })
    }
}

fn parse_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

struct MappedFrame {
    colors: Vec<[u8; 3]>,
    unmapped: Vec<(i64, String)>,
    invalid: usize,
    mapped_entries: usize,
}

fn map_frame(frame: &RawFrame, target: &TargetMap) -> MappedFrame {
    let mut sums = [[0u32; 3]; 88];
    let mut counts = [0u32; 88];
    let mut unmapped: BTreeMap<i64, String> = BTreeMap::new();
    let mut invalid = 0usize;
    let mut mapped_entries = 0usize;
    for entry in &frame.data {
        let code = entry.code;
        let color_s = if entry.select_color.is_some() {
            entry.select_color.as_deref()
        } else {
            entry.color.as_deref()
        };
        let Some(color) = color_s.and_then(parse_color) else {
            invalid += 1;
            continue;
        };
        if code.is_some_and(|c| c >= 400) {
            continue; // sideLight* / side2Light*：本机没有侧灯
        }
        let role = resolve_role(code, entry.name.as_deref());
        let Some(led) = role.and_then(|r| target.role_to_led.get(r).copied()) else {
            let c = code.unwrap_or(-1);
            let n = entry
                .name
                .clone()
                .or_else(|| code.and_then(hid_role).map(|r| r.to_string()))
                .unwrap_or_default();
            unmapped.insert(c, n);
            continue;
        };
        sums[led][0] += color[0] as u32;
        sums[led][1] += color[1] as u32;
        sums[led][2] += color[2] as u32;
        counts[led] += 1;
        mapped_entries += 1;
    }
    let mut colors = vec![[0u8; 3]; 88];
    for led in 0..88 {
        let c = counts[led];
        if c > 0 {
            colors[led] = [
                ((sums[led][0] + c / 2) / c) as u8,
                ((sums[led][1] + c / 2) / c) as u8,
                ((sums[led][2] + c / 2) / c) as u8,
            ];
        }
    }
    MappedFrame { colors, unmapped: unmapped.into_iter().collect(), invalid, mapped_entries }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        Err(CANCELLED.to_string())
    } else {
        Ok(())
    }
}

fn normalise_cs(ms: f64) -> u16 {
    let v = if ms.is_finite() && ms > 0.0 { ms } else { 16.0 };
    (((v / 10.0) + 0.5).floor() as i64).clamp(2, 200) as u16
}

fn resample_timeline(
    frames: Vec<Vec<[u8; 3]>>,
    durations_ms: &[f64],
    max_frames: usize,
) -> (Vec<Vec<[u8; 3]>>, Vec<u16>, Vec<String>) {
    let n_src = frames.len();
    let max_frames = max_frames.max(1);
    let mut notes = Vec::new();
    if n_src <= max_frames {
        let mut clamped = 0;
        let durs: Vec<u16> = durations_ms
            .iter()
            .map(|&d| {
                let raw = if d.is_finite() && d > 0.0 { d } else { 16.0 };
                let expected = ((raw / 10.0) + 0.5).floor() as i64;
                let cs = normalise_cs(d);
                if cs as i64 != expected {
                    clamped += 1;
                }
                cs
            })
            .collect();
        if clamped > 0 {
            notes.push("部分帧延时被原生 20–2000ms 边界钳制".to_string());
        }
        return (frames, durs, notes);
    }
    let mut safe: Vec<f64> = durations_ms
        .iter()
        .map(|&d| if d.is_finite() && d > 0.0 { d } else { 16.0 })
        .collect();
    safe.resize(n_src, 16.0);
    let total: f64 = safe.iter().sum();
    let mut cum = Vec::with_capacity(n_src);
    let mut acc = 0.0;
    for d in &safe {
        acc += *d;
        cum.push(acc);
    }
    let mut out = Vec::with_capacity(max_frames);
    for i in 0..max_frames {
        let t = (i as f64 + 0.5) * total / max_frames as f64;
        let idx = cum.partition_point(|&x| x <= t).min(n_src - 1);
        out.push(frames[idx].clone());
    }
    let total_cs = (((total / 10.0) + 0.5).floor() as usize).max(2 * max_frames);
    let base = total_cs / max_frames;
    let rem = total_cs % max_frames;
    let mut durs = Vec::with_capacity(max_frames);
    for i in 0..max_frames {
        durs.push((base + usize::from(i < rem)) as u16);
    }
    notes.push(format!(
        "原 {n_src} 帧超过原生上限 {max_frames}，已保时长重采样到 {max_frames} 帧"
    ));
    (out, durs, notes)
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct Draft {
    pub id: u64,
    pub title: String,
    pub device: String,
    pub author: String,
    pub share_code: String,
    pub kind: CloudKind,
    pub frames: Vec<Vec<[u8; 3]>>,
    pub delays_cs: Vec<u16>,
    pub source_frames: usize,
    pub duration_ms: u64,
    pub notes: Vec<String>,
    pub unmapped: Vec<String>,
    pub invalid_colors: usize,
}

impl Draft {
    pub fn scene_name(&self) -> String {
        format!("迈从·{} · {}", self.title, self.device)
    }
    pub fn build(item: &CloudItem, model: &Model) -> Result<Self, String> {
        Self::build_inner(item, model, None)
    }
    fn build_cancellable(
        item: &CloudItem,
        model: &Model,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        Self::build_inner(item, model, cancel)
    }
    fn build_inner(item: &CloudItem, model: &Model, cancel: Option<&AtomicBool>) -> Result<Self, String> {
        check_cancel(cancel)?;
        let target = TargetMap::from_model(model)?;
        let content = item.content.as_ref().ok_or_else(|| "缺少 content".to_string())?;
        if content.data_scope.as_deref() != Some("LightingEffectProfile") {
            return Err(format!("不是灯光配置（dataScope={:?}）", content.data_scope));
        }
        let kind = match item.category2 {
            Some(1002) => CloudKind::Still,
            Some(1003) => CloudKind::Gif,
            other => return Err(format!("不是灯光类目（category2={other:?}）")),
        };
        let expected_type = match kind {
            CloudKind::Still => "still",
            CloudKind::Gif => "gif",
        };
        if content.kind.as_deref() != Some(expected_type) {
            return Err(format!("类目与内容类型不符（type={:?}）", content.kind));
        }
        let raw_frames = decode_frames(content)?;
        check_cancel(cancel)?;
        let source_frames = raw_frames.len();
        let mut mapped = Vec::with_capacity(source_frames);
        let mut durations = Vec::with_capacity(source_frames);
        let mut unmapped_map: BTreeMap<i64, String> = BTreeMap::new();
        let mut invalid = 0usize;
        let mut raw_entries = 0usize;
        let mut mapped_entries = 0usize;
        // 静态只取首帧；GIF 全部映射。
        let take = if kind == CloudKind::Still { 1 } else { raw_frames.len() };
        for (fi, fr) in raw_frames.iter().take(take).enumerate() {
            if fi % 32 == 0 {
                check_cancel(cancel)?;
            }
            let m = map_frame(fr, &target);
            raw_entries += fr.data.len();
            mapped_entries += m.mapped_entries;
            for u in m.unmapped {
                unmapped_map.entry(u.0).or_insert(u.1);
            }
            invalid += m.invalid;
            mapped.push(m.colors);
            durations.push(fr.duration.unwrap_or(16.0));
        }
        // 有原始条目但一条都落不到 Field75 的键盘灯（例如只配置了侧灯、或全是无 LED 的
        // 功能键）时不能当成正常全黑场景导入；真正空帧的「全熄灭」静态仍允许。
        if raw_entries > 0 && mapped_entries == 0 {
            return Err("预设没有可映射到 Field75 的键盘灯色（可能只有侧灯）".into());
        }
        check_cancel(cancel)?;
        let (frames, delays_cs, notes) = if kind == CloudKind::Still {
            (mapped, vec![0u16], Vec::new())
        } else {
            resample_timeline(mapped, &durations, MAX_GIF_FRAMES)
        };
        let duration_ms = if kind == CloudKind::Still {
            0
        } else {
            delays_cs.iter().map(|&d| d as u64 * 10).sum()
        };
        Ok(Self {
            id: item.id,
            title: item.title(),
            device: item.device(),
            author: item.author(),
            share_code: content
                .share_code
                .clone()
                .or_else(|| item.tag.clone())
                .unwrap_or_default(),
            kind,
            frames,
            delays_cs,
            source_frames,
            duration_ms,
            notes,
            unmapped: unmapped_map
                .into_iter()
                .map(|(c, n)| if n.is_empty() { c.to_string() } else { format!("{c}:{n}") })
                .collect(),
            invalid_colors: invalid,
        })
    }

    pub fn scene_rate(&self) -> u32 {
        match self.kind {
            CloudKind::Still => 40,
            CloudKind::Gif => 60,
        }
    }
}

#[derive(Clone)]
pub struct CloudCard {
    pub item: CloudItem,
    pub kind: CloudKind,
    /// 后台线程已解码好的草稿；预览/导入直接复用，避免在 UI 线程重新解压解帧。
    pub draft: Option<Draft>,
    pub title: String,
    pub author: String,
    pub device: String,
    pub scene_name: String,
    pub preview: Vec<[u8; 3]>,
    /// 静态预设的首帧完整 88 色，用于识别旧版已安装的同内容场景（不参与渲染）。
    pub fingerprint: Option<Vec<[u8; 3]>>,
    pub frames: usize,
    pub duration_ms: u64,
    pub available: bool,
    pub decode_error: Option<String>,
}

pub struct CloudFeed {
    pub total: u64,
    pub cards: Vec<CloudCard>,
}

fn preview_colors(frames: &[Vec<[u8; 3]>]) -> Vec<[u8; 3]> {
    let best = frames
        .iter()
        .max_by_key(|f| f.iter().filter(|c| **c != [0, 0, 0]).count())
        .cloned()
        .unwrap_or_default();
    let mut freq: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for c in &best {
        if *c != [0, 0, 0] {
            *freq.entry(*c).or_insert(0) += 1;
        }
    }
    let mut pairs: Vec<([u8; 3], usize)> = freq.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<[u8; 3]> = pairs.into_iter().take(3).map(|(c, _)| c).collect();
    if out.is_empty() {
        out.push([72, 70, 66]);
    }
    while out.len() < 3 {
        let last = *out.last().unwrap();
        out.push([last[0] / 2, last[1] / 2, last[2] / 2]);
    }
    out
}

pub fn load_feed_query(
    model: &Model,
    model_name: &str,
    kind: CloudKind,
    page: u32,
    size: u32,
    keyword: &str,
    cancel: Option<&AtomicBool>,
) -> Result<CloudFeed, String> {
    let page_data = fetch_page_query(model_name, kind, page, size, keyword)?;
    check_cancel(cancel)?;
    let cards = build_cards_inner(model, &page_data.items, kind, cancel)?;
    Ok(CloudFeed { total: page_data.total, cards })
}

/// 把原始列表条目解码成卡片（含 3 色预览、帧数、时长）；单条损坏只标记该卡片不可用。
#[cfg(test)]
pub fn build_cards(model: &Model, items: &[CloudItem], kind: CloudKind) -> Vec<CloudCard> {
    build_cards_inner(model, items, kind, None).unwrap_or_default()
}

/// 按调用方给定类目解码单条（本地收藏用；收藏记录保存了加入时的 kind）。
pub fn build_card(model: &Model, item: &CloudItem, kind: CloudKind) -> CloudCard {
    make_card(model, item, kind, None).unwrap_or_else(|_| CloudCard {
        item: item.clone(),
        kind,
        draft: None,
        title: item.title(),
        author: item.author(),
        device: item.device(),
        scene_name: format!("迈从·{} · {}", item.title(), item.device()),
        preview: vec![[72, 70, 66], [110, 106, 98], [44, 46, 42]],
        fingerprint: None,
        frames: 0,
        duration_ms: 0,
        available: false,
        decode_error: Some(CANCELLED.to_string()),
    })
}

fn build_cards_inner(
    model: &Model,
    items: &[CloudItem],
    kind: CloudKind,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<CloudCard>, String> {
    let mut cards = Vec::with_capacity(items.len());
    for item in items {
        check_cancel(cancel)?;
        cards.push(make_card(model, item, kind, cancel)?);
    }
    Ok(cards)
}

fn make_card(
    model: &Model,
    item: &CloudItem,
    kind: CloudKind,
    cancel: Option<&AtomicBool>,
) -> Result<CloudCard, String> {
    let unusable = |message: String| CloudCard {
        item: item.clone(),
        kind,
        draft: None,
        title: item.title(),
        author: item.author(),
        device: item.device(),
        scene_name: format!("迈从·{} · {}", item.title(), item.device()),
        preview: vec![[72, 70, 66], [110, 106, 98], [44, 46, 42]],
        fingerprint: None,
        frames: 0,
        duration_ms: 0,
        available: false,
        decode_error: Some(message),
    };
    match Draft::build_cancellable(item, model, cancel) {
        Ok(draft) if draft.kind != kind => Ok(unusable(
            "云端返回的预设类目与列表筛选不一致".into(),
        )),
        Ok(draft) => Ok(CloudCard {
            item: item.clone(),
            kind,
            title: draft.title.clone(),
            author: draft.author.clone(),
            device: draft.device.clone(),
            scene_name: draft.scene_name(),
            preview: preview_colors(&draft.frames),
            fingerprint: if draft.kind == CloudKind::Still {
                draft.frames.first().cloned()
            } else {
                None
            },
            frames: if kind == CloudKind::Gif { draft.source_frames } else { 1 },
            duration_ms: draft.duration_ms,
            available: true,
            decode_error: None,
            draft: Some(draft),
        }),
        Err(e) if e == CANCELLED => Err(CANCELLED.to_string()),
        Err(e) => Ok(unusable(e)),
    }
}

// ---------------------------------------------------------------------------
// GIF 写出（严格调色板，不经过有损 NeuQuant）
// ---------------------------------------------------------------------------

struct Canvas {
    positions: Vec<(usize, f32, f32)>,
    owner: Vec<u8>,
}

impl Canvas {
    fn new(target: &TargetMap) -> Self {
        let w = GIF_W as usize;
        let h = GIF_H as usize;
        let positions: Vec<(usize, f32, f32)> = target
            .led_positions
            .iter()
            .enumerate()
            .filter_map(|(led, p)| p.map(|(u, v)| (led, u, v)))
            .collect();
        let mut owner = vec![0u8; w * h];
        let mut k = 0;
        for y in 0..h {
            let v = y as f32 / (h - 1) as f32;
            for x in 0..w {
                let u = x as f32 / (w - 1) as f32;
                let mut best = 1e9f32;
                let mut best_led = 0u8;
                for &(led, pu, pv) in &positions {
                    let du = u - pu;
                    let dv = v - pv;
                    let d = du * du + dv * dv;
                    if d < best {
                        best = d;
                        best_led = led as u8;
                    }
                }
                owner[k] = best_led;
                k += 1;
            }
        }
        let _ = (w, h);
        Self { positions, owner }
    }
}

/// 把 Draft 的 GIF 写到 `path`，并用原生 media.rs 的加载/采样路径逐帧逐灯自检。
pub fn write_gif(draft: &Draft, model: &Model, path: &Path) -> Result<(), String> {
    if draft.kind != CloudKind::Gif {
        return Err("只有 GIF 草稿可以写 GIF".into());
    }
    if draft.frames.is_empty() || draft.frames.len() > MAX_GIF_FRAMES {
        return Err(format!("GIF 帧数非法：{}", draft.frames.len()));
    }
    let target = TargetMap::from_model(model)?;
    let canvas = Canvas::new(&target);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建素材目录：{e}"))?;
    }
    // 临时文件仍保留 .gif 扩展名，media.rs 才会按 GIF 解码做自检。
    let tmp = path.with_extension("tmp.gif");
    struct TempCleanup {
        path: PathBuf,
        armed: bool,
    }
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
    let mut cleanup = TempCleanup { path: tmp.clone(), armed: false };
    let file = std::fs::File::create(&tmp).map_err(|e| format!("无法创建 GIF：{e}"))?;
    cleanup.armed = true;
    let mut encoder = gif::Encoder::new(BufWriter::new(file), GIF_W as u16, GIF_H as u16, &[])
        .map_err(|e| format!("GIF 编码器初始化失败：{e}"))?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(|e| format!("GIF 循环设置失败：{e}"))?;
    for (fi, colors) in draft.frames.iter().enumerate() {
        if colors.len() != 88 {
            return Err(format!("帧 {fi} 灯色数量不是 88"));
        }
        // 颜色→调色板索引必须先按排序后的颜色统一编号，再写像素；不能按首次出现顺序编号
        // 却按 BTreeMap 排序输出调色板，否则红/粉/白会整体错位。
        let mut ordered: Vec<[u8; 3]> = canvas
            .positions
            .iter()
            .map(|&(led, _, _)| colors[led])
            .collect();
        ordered.sort_unstable();
        ordered.dedup();
        let mut cmap: BTreeMap<[u8; 3], u8> = BTreeMap::new();
        for (idx, c) in ordered.into_iter().enumerate() {
            cmap.insert(c, idx as u8);
        }
        if cmap.len() > 256 {
            return Err("单帧颜色超过 GIF 256 色".into());
        }
        let mut palette = Vec::with_capacity(cmap.len() * 3);
        for c in cmap.keys() {
            palette.extend_from_slice(c);
        }
        let mut indices = Vec::with_capacity(canvas.owner.len());
        for &led in &canvas.owner {
            indices.push(cmap[&colors[led as usize]]);
        }
        let mut frame = gif::Frame::from_palette_pixels(
            GIF_W as u16,
            GIF_H as u16,
            indices,
            palette,
            None,
        );
        frame.delay = draft.delays_cs.get(fi).copied().unwrap_or(4);
        encoder
            .write_frame(&frame)
            .map_err(|e| format!("GIF 写帧失败：{e}"))?;
    }
    let mut writer = encoder
        .into_inner()
        .map_err(|e| format!("GIF 收尾失败：{e}"))?;
    writer.flush().map_err(|e| format!("GIF 落盘失败：{e}"))?;
    drop(writer);
    // 先在临时文件上用原生加载器/采样公式逐帧逐灯 + 延时自检；失败只删临时文件，
    // 不会碰掉同目录里可能已被旧场景引用的有效 GIF。全部通过后才原子替换到最终路径。
    verify_saved_gif(draft, &target, &tmp)?;
    std::fs::rename(&tmp, path).map_err(|e| format!("GIF 替换失败：{e}"))?;
    cleanup.armed = false;
    Ok(())
}

fn verify_saved_gif(draft: &Draft, target: &TargetMap, path: &Path) -> Result<(), String> {
    let asset = media::load_media(path).map_err(|e| format!("GIF 自检无法读回：{e}"))?;
    if asset.frames.len() != draft.frames.len() {
        return Err(format!(
            "GIF 自检帧数不符：解码 {}，期望 {}",
            asset.frames.len(),
            draft.frames.len()
        ));
    }
    for (fi, (frame, want)) in asset.frames.iter().zip(draft.frames.iter()).enumerate() {
        let want_delay = u32::from(draft.delays_cs.get(fi).copied().unwrap_or(4)) * 10;
        if frame.delay_ms != want_delay {
            return Err(format!(
                "GIF 自检延迟不符：帧 {fi} 解码 {}ms，期望 {want_delay}ms",
                frame.delay_ms
            ));
        }
        for (led, pos) in target.led_positions.iter().enumerate() {
            let Some((u, v)) = pos else { continue };
            let got = media::sample_frame(frame, *u, *v, 1.0);
            if got != want[led] {
                return Err(format!(
                    "GIF 自检失败：帧 {fi} 灯 {led} 采样 {got:?} ≠ 期望 {:?}",
                    want[led]
                ));
            }
        }
    }
    let want_total = draft.delays_cs.iter().map(|&d| u32::from(d) * 10).sum::<u32>();
    if asset.total_ms != want_total {
        return Err(format!(
            "GIF 自检总时长不符：解码 {}ms，期望 {want_total}ms",
            asset.total_ms
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_mapping_matches_field75_layout() {
        let model = Model::load();
        let target = TargetMap::from_model(&model).unwrap();
        assert_eq!(target.role_to_led.len(), 83);
        assert_eq!(target.role_to_led.get("space"), Some(&80));
        assert_eq!(target.role_to_led.get("lshift"), Some(&81));
        assert_eq!(target.role_to_led.get("rshift"), Some(&32));
        assert_eq!(target.role_to_led.get("lctrl"), Some(&15));
        assert_eq!(target.role_to_led.get("rctrl"), Some(&7));
        assert_eq!(target.role_to_led.get("esc"), Some(&41));
        assert_eq!(resolve_role(Some(4), None), Some("a"));
        assert_eq!(resolve_role(Some(229), Some("Shift")), Some("rshift"));
        assert_eq!(resolve_role(Some(300), Some("space1")), Some("space"));
        assert_eq!(resolve_role(Some(1), Some("FN1")), Some("fn"));
        assert_eq!(resolve_role(Some(49), Some("\\ |")), Some("backslash"));
        assert_eq!(resolve_role(Some(73), None), None);
    }

    #[test]
    fn color_parse_and_timeline_resample() {
        assert_eq!(parse_color("#ff0080"), Some([255, 0, 128]));
        assert_eq!(parse_color("0A1b2C"), Some([10, 27, 44]));
        assert_eq!(parse_color("#xyz"), None);
        // 3 帧压到 2 帧：总时长保留，取中点所在原帧。
        let f = |n: u8| vec![vec![[n, 0, 0]]; 1];
        let frames = vec![vec![[1u8, 0, 0]; 88], vec![[2u8, 0, 0]; 88], vec![[3u8, 0, 0]; 88]];
        let (out, durs, notes) = resample_timeline(frames, &[40.0, 40.0, 40.0], 2);
        assert_eq!(out.len(), 2);
        assert_eq!(durs, vec![6, 6]);
        assert_eq!(out[0][0], [1, 0, 0]);
        assert_eq!(out[1][0], [3, 0, 0]);
        assert_eq!(notes.len(), 1);
        assert_eq!(normalise_cs(16.0), 2);
        assert_eq!(normalise_cs(40.0), 4);
        let _ = f;
    }

    fn raw_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../mhub-presets")
    }

    fn raw_unique_items() -> BTreeMap<(u32, u64), CloudItem> {
        let mut out = BTreeMap::new();
        for entry in std::fs::read_dir(raw_dir().join("raw")).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("community-") || !name.ends_with(".json") {
                continue;
            }
            let value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
            let items: Vec<CloudItem> =
                serde_json::from_value(value["data"]["list"].clone()).unwrap();
            for item in items {
                if let Some(cat) = item.category2 {
                    out.entry((cat, item.id)).or_insert(item);
                }
            }
        }
        out
    }

    #[test]
    fn remote_text_is_flattened_and_bidi_stripped() {
        assert_eq!(
            clean_text("  粉色\n\t爱心\u{202e} 作者  ", 32).as_deref(),
            Some("粉色 爱心 作者")
        );
        assert_eq!(clean_text("ACE75黑金  低调有内涵", 64).as_deref(), Some("ACE75黑金  低调有内涵"));
        assert_eq!(clean_text("\u{200b} \n \t", 32), None);
        assert_eq!(clean_text("123456789", 6).as_deref(), Some("12345…"));
    }

    /// 真实数据里既有「只有侧灯/空帧」的 GIF，也有旧版按索引存色值的 Jet75 静态；
    /// 这些条目只能各自标记为不可用或全熄灭，不能 panic，也不能拖垮整页。
    #[test]
    fn malformed_real_presets_are_contained() {
        if !raw_dir().join("raw").is_dir() {
            eprintln!("skip: local mhub-presets/raw research fixtures are not distributed");
            return;
        }
        let raw = raw_unique_items();
        let model = Model::load();

        // #75679 是直存 frames:[{data:[]}] 的静态：合法解析为 88 个全黑（全熄灭）。
        let empty = raw.get(&(1002, 75679)).expect("raw empty static fixture");
        let draft = Draft::build(empty, &model).expect("empty still remains an all-off valid draft");
        assert_eq!(draft.frames.len(), 1);
        assert!(draft.frames[0].iter().all(|c| *c == [0, 0, 0]));

        // #20307 是旧版 128 个 hex 字符串的静态：Rust 解析应报可读错误、卡片不可用。
        let legacy = raw.get(&(1002, 20307)).expect("raw legacy static fixture");
        let err = Draft::build(legacy, &model).err().expect("legacy indexed format is unsupported");
        assert!(err.contains("解析失败"), "unexpected error: {err}");

        // 只有侧灯（code>=400）、没有任何 Field75 键盘灯的预设应判不可用，而不是假装成全黑。
        let side_only = CloudItem {
            id: 1,
            category2: Some(1002),
            content: Some(CloudContent {
                name: Some("仅侧灯".into()),
                kind: Some("still".into()),
                data_scope: Some("LightingEffectProfile".into()),
                frames: Some(serde_json::json!([{"data": [
                    {"code": 400, "name": "sideLight0", "selectColor": "#ff0000"},
                    {"code": 409, "name": "sideLight9", "selectColor": "#00ff00"}
                ]}])),
                ..Default::default()
            }),
            ..Default::default()
        };
        let err = Draft::build(&side_only, &model).err().expect("side-only preset must be unavailable");
        assert!(err.contains("侧灯"), "unexpected error: {err}");

        let items: Vec<CloudItem> = vec![empty.clone(), legacy.clone(), side_only];
        let cards = build_cards(&model, &items, CloudKind::Still);
        assert_eq!(cards.len(), 3);
        assert!(cards[0].available);
        assert!(!cards[1].available);
        assert!(!cards[2].available);
    }

    /// 逐条对比离线 Python 参考实现生成的 56 条库：标题/作者/型号、帧数、总时长、未映射统计与静态 88 色。
    #[test]
    fn selected_fixtures_match_python_reference_library() {
        if !raw_dir().join("converted").is_dir() {
            eprintln!("skip: local mhub-presets/converted research fixtures are not distributed");
            return;
        }
        let raw = raw_unique_items();
        let model = Model::load();
        let base = raw_dir().join("converted");
        let library: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(base.join("library.json")).unwrap()).unwrap();
        let scenes: Vec<crate::Scene> =
            serde_json::from_str(&std::fs::read_to_string(base.join("scenes.json")).unwrap()).unwrap();
        let entries = library["items"].as_array().expect("library items");
        assert_eq!(entries.len(), 56);
        for (entry_index, entry) in entries.iter().enumerate() {
            let src = &entry["source"];
            let cat = src["category2"].as_u64().unwrap() as u32;
            let id = src["id"].as_u64().unwrap();
            let item = raw.get(&(cat, id)).unwrap_or_else(|| panic!("raw item {cat}/{id} missing"));
            let draft = Draft::build(item, &model).unwrap_or_else(|e| panic!("{cat}/{id} failed: {e}"));
            assert_eq!(draft.scene_name(), entry["scene_name"].as_str().unwrap(), "name {id}");
            assert_eq!(draft.title, src["title"].as_str().unwrap(), "title {id}");
            assert_eq!(draft.author, src["author"].as_str().unwrap(), "author {id}");
            assert_eq!(draft.device, src["device"].as_str().unwrap(), "device {id}");
            let stats = &entry["stats"];
            assert_eq!(draft.unmapped.len() as u64, stats["unmapped_count"].as_u64().unwrap(), "unmapped {id}");
            assert_eq!(draft.invalid_colors as u64, stats["invalid_colors"].as_u64().unwrap(), "invalid {id}");
            if entry["kind"] == "gif" {
                assert_eq!(draft.kind, CloudKind::Gif);
                assert_eq!(draft.source_frames as u64, stats["source_frames"].as_u64().unwrap(), "source frames {id}");
                assert_eq!(draft.frames.len() as u64, stats["output_frames"].as_u64().unwrap(), "output frames {id}");
                assert_eq!(draft.duration_ms, stats["duration_ms"].as_u64().unwrap(), "duration {id}");
                assert_eq!(draft.delays_cs.len(), draft.frames.len(), "delays {id}");
                let py_notes: Vec<String> = stats["notes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect();
                assert_eq!(draft.notes, py_notes, "notes {id}");
            } else {
                assert_eq!(draft.kind, CloudKind::Still);
                assert_eq!(draft.frames.len(), 1);
                // 参考库的 items 与 scenes.json 一一同序（同名不同 ID 的条目也各有独立下标）。
                let py_scene = &scenes[entry_index];
                assert_eq!(py_scene.name, draft.scene_name(), "scene order {id}");
                assert_eq!(py_scene.custom.as_ref(), draft.frames.first(), "colors {id}");
            }
        }
    }
}
