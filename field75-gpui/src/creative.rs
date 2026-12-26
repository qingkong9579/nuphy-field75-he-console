//! 灵感工坊的本地大脑：文字 → 配方 → 逐灯帧；云端种子变奏；音乐质感画像与推荐。
//!
//! 大模型只提供受约束的 JSON（色板 / 构图 / 动势 / 参数），从不执行模型代码，也不让模型
//! 直接生成数百帧 RGB。真正画面由这里的确定性采样器在 Field75 的 88 槽上算出。
//! 未配置 `FIELD75_AI_API_KEY` 时自动使用本地灵感引擎；AI 出错时也可回退，不阻塞预览。

use std::collections::VecDeque;
use std::io::Read;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::audio::AudioFrame;
use crate::color_picker::{hsv_to_rgb, parse_hex, rgb_to_hsv};
use crate::engine::EffectKind;
use crate::mhub::{CloudKind, Draft};
use crate::model::Model;

pub const ANIMATION_FPS_DELAY_MS: u16 = 80;
const MAX_RESPONSE: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreativeMode {
    Static,
    Animation,
}
impl CreativeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "静态预设",
            Self::Animation => "动态动画",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Flow,
    Ripple,
    Sparkle,
    Pulse,
}
impl Motion {
    fn label(self) -> &'static str {
        match self {
            Self::Flow => "流光",
            Self::Ripple => "涟漪",
            Self::Sparkle => "星点闪烁",
            Self::Pulse => "呼吸脉冲",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "flow" | "stream" => Some(Self::Flow),
            "ripple" | "wave" => Some(Self::Ripple),
            "sparkle" | "twinkle" | "stars" => Some(Self::Sparkle),
            "pulse" | "breath" => Some(Self::Pulse),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motif {
    None,
    Heart,
    Stars,
    Waves,
    Aurora,
}
impl Motif {
    fn label(self) -> &'static str {
        match self {
            Self::None => "光场渐变",
            Self::Heart => "爱心",
            Self::Stars => "星野",
            Self::Waves => "声浪",
            Self::Aurora => "极光带",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "gradient" => Some(Self::None),
            "heart" | "love" => Some(Self::Heart),
            "stars" | "starfield" | "sparkles" => Some(Self::Stars),
            "waves" | "wave" => Some(Self::Waves),
            "aurora" | "ribbon" | "ribbons" => Some(Self::Aurora),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Recipe {
    pub title: String,
    pub description: String,
    pub mode: CreativeMode,
    /// 背景（负形）、主色、次色、强调色。
    pub palette: [[u8; 3]; 4],
    pub motion: Motion,
    pub motif: Motif,
    pub speed: f32,
    pub intensity: f32,
    pub seed: u64,
}

#[derive(Clone, Debug)]
pub struct GeneratedPreset {
    pub title: String,
    pub description: String,
    pub mode: CreativeMode,
    /// "本地灵感引擎" / "AI 编导" / "本地变奏" / "AI 变奏"
    pub provider: String,
    pub seed: u64,
    pub parent_cloud_id: Option<u64>,
    pub parent_title: Option<String>,
    pub recipe: Option<Recipe>,
    pub frames: Vec<Vec<[u8; 3]>>,
    pub delays_ms: Vec<u16>,
}
impl GeneratedPreset {
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }
    pub fn duration_ms(&self) -> u32 {
        self.delays_ms.iter().map(|d| u32::from(*d)).sum()
    }
    /// 缩略预览取中段帧（动画已经离开全黑起始帧），主键应用仍使用全部转换帧。
    pub fn poster_frame(&self) -> &[[u8; 3]] {
        self.frames
            .get(self.frames.len() / 3)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
    pub fn to_draft(&self, id: u64) -> Draft {
        let kind = match self.mode {
            CreativeMode::Static => CloudKind::Still,
            CreativeMode::Animation => CloudKind::Gif,
        };
        let delays_cs = self.delays_ms.iter().map(|ms| (*ms / 10).max(2)).collect();
        Draft {
            id,
            title: self.title.clone(),
            device: "灵感工坊".into(),
            author: self.provider.clone(),
            share_code: String::new(),
            kind,
            frames: self.frames.clone(),
            delays_cs,
            source_frames: self.frames.len(),
            duration_ms: u64::from(self.duration_ms()),
            notes: Vec::new(),
            unmapped: Vec::new(),
            invalid_colors: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiProtocol {
    OpenAi,
    Anthropic,
    Gemini,
}

#[derive(Clone, Copy, Debug)]
pub struct AiProviderPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub protocol: AiProtocol,
    pub base_url: &'static str,
    pub default_model: &'static str,
    /// 本地 / 自建服务可不填密钥；云端预设通常必填。
    pub key_optional: bool,
    pub hint: &'static str,
}

/// 常用服务预设。所有云端预设都走各自官方 API 或官方 OpenAI 兼容入口；
/// 自定义可填任意 https 网关或本机 loopback。
pub const AI_PROVIDERS: &[AiProviderPreset] = &[
    AiProviderPreset { id: "magpie", name: "Magpie（本机）", protocol: AiProtocol::OpenAi, base_url: "http://127.0.0.1:3425/v1", default_model: "auto/deepseek-v4.1-flash", key_optional: true, hint: "本机 Magpie AI 网关 · 自动路由 / 聚合模型，无需 API Key" },
    AiProviderPreset { id: "deepseek", name: "DeepSeek", protocol: AiProtocol::OpenAi, base_url: "https://api.deepseek.com/v1", default_model: "deepseek-chat", key_optional: false, hint: "深度求索 · 官方 OpenAI 兼容接口" },
    AiProviderPreset { id: "qwen", name: "通义千问 Qwen", protocol: AiProtocol::OpenAi, base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1", default_model: "qwen-plus", key_optional: false, hint: "阿里云百炼 DashScope 兼容模式" },
    AiProviderPreset { id: "kimi", name: "Kimi / Moonshot", protocol: AiProtocol::OpenAi, base_url: "https://api.moonshot.cn/v1", default_model: "moonshot-v1-8k", key_optional: false, hint: "月之暗面开放平台" },
    AiProviderPreset { id: "glm", name: "智谱 GLM", protocol: AiProtocol::OpenAi, base_url: "https://open.bigmodel.cn/api/paas/v4", default_model: "glm-4-flash", key_optional: false, hint: "智谱开放平台 · 模型列表 / 对话" },
    AiProviderPreset { id: "siliconflow", name: "硅基流动 SiliconFlow", protocol: AiProtocol::OpenAi, base_url: "https://api.siliconflow.cn/v1", default_model: "deepseek-ai/DeepSeek-V3", key_optional: false, hint: "聚合托管 · 以 /models 实时结果为准" },
    AiProviderPreset { id: "openai", name: "OpenAI", protocol: AiProtocol::OpenAi, base_url: "https://api.openai.com/v1", default_model: "gpt-4o-mini", key_optional: false, hint: "OpenAI Platform 官方 API" },
    AiProviderPreset { id: "anthropic", name: "Anthropic Claude", protocol: AiProtocol::Anthropic, base_url: "https://api.anthropic.com/v1", default_model: "claude-sonnet-4-20250514", key_optional: false, hint: "原生 Messages API · x-api-key + anthropic-version" },
    AiProviderPreset { id: "gemini", name: "Google Gemini", protocol: AiProtocol::Gemini, base_url: "https://generativelanguage.googleapis.com/v1beta", default_model: "gemini-2.0-flash", key_optional: false, hint: "原生 generateContent · x-goog-api-key" },
    AiProviderPreset { id: "openrouter", name: "OpenRouter", protocol: AiProtocol::OpenAi, base_url: "https://openrouter.ai/api/v1", default_model: "openai/gpt-4o-mini", key_optional: false, hint: "多模型聚合网关，模型 ID 带厂商前缀" },
    AiProviderPreset { id: "ollama", name: "Ollama（本机）", protocol: AiProtocol::OpenAi, base_url: "http://127.0.0.1:11434/v1", default_model: "qwen2.5:7b", key_optional: true, hint: "本机 Ollama 的 OpenAI 兼容端口，通常无需密钥" },
    AiProviderPreset { id: "custom", name: "自定义 OpenAI 兼容", protocol: AiProtocol::OpenAi, base_url: "https://api.openai.com/v1", default_model: "gpt-4o-mini", key_optional: true, hint: "自建 OneAPI / LiteLLM / 企业网关；仅允许 HTTPS 或本机 loopback" },
];

pub fn provider_preset(id: &str) -> &'static AiProviderPreset {
    AI_PROVIDERS.iter().find(|p| p.id == id).unwrap_or(&AI_PROVIDERS[0])
}

/// 原生协议适配：界面拿到可用模型列表或调用生成都走同一套已校验配置。
#[derive(Clone, Debug)]
pub struct AiConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub protocol: AiProtocol,
}
impl AiConfig {
    /// 向后兼容的环境变量入口（界面保存的配置优先）；不写入场景 / 日志，不内置共享密钥。
    pub fn from_env() -> Option<Self> {
        let api_key = std::env::var("FIELD75_AI_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty())?;
        let base_url = std::env::var("FIELD75_AI_BASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://api.openai.com/v1".into());
        let model = std::env::var("FIELD75_AI_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "gpt-4o-mini".into());
        let protocol = match std::env::var("FIELD75_AI_PROTOCOL").ok().as_deref() {
            Some("anthropic") => AiProtocol::Anthropic,
            Some("gemini") => AiProtocol::Gemini,
            _ => AiProtocol::OpenAi,
        };
        Some(Self { api_key: api_key.trim().into(), base_url: base_url.trim().trim_end_matches('/').into(), model: model.trim().into(), protocol })
    }
    pub fn validate_base(&self) -> Result<(), String> {
        let base = self.base_url.as_str();
        let parsed = url::Url::parse(base)
            .map_err(|_| "Base URL 格式无效；只允许 https:// 或本机 http://127.0.0.1 / localhost".to_string())?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("Base URL 不能包含用户名或密码".into());
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err("Base URL 不能包含查询参数或片段".into());
        }
        match parsed.scheme() {
            "https" => Ok(()),
            "http" => {
                let loopback = match parsed.host() {
                    Some(url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
                    Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
                    _ => false,
                };
                if loopback && parsed.port().is_some() {
                    Ok(())
                } else {
                    Err("本机明文 http 仅允许 http://127.0.0.1:<端口> 或 http://localhost:<端口>".into())
                }
            }
            _ => Err("Base URL 只允许 https:// 或本机 http://127.0.0.1 / localhost".into()),
        }
    }
    pub fn sanitized_model(&self) -> String {
        self.model.trim().trim_start_matches("models/").to_string()
    }
    fn endpoint(&self) -> Result<String, String> {
        self.validate_base()?;
        let base = self.base_url.trim_end_matches('/');
        if self.protocol == AiProtocol::Gemini && self.sanitized_model().is_empty() {
            return Err("Gemini 需要模型名".into());
        }
        Ok(match self.protocol {
            AiProtocol::OpenAi => format!("{base}/chat/completions"),
            AiProtocol::Anthropic => format!("{base}/messages"),
            AiProtocol::Gemini => format!("{base}/models/{}:generateContent", self.sanitized_model()),
        })
    }
    fn models_endpoint(&self) -> Result<String, String> {
        self.validate_base()?;
        let base = self.base_url.trim_end_matches('/');
        Ok(match self.protocol {
            AiProtocol::OpenAi | AiProtocol::Anthropic => format!("{base}/models"),
            AiProtocol::Gemini => format!("{base}/models?pageSize=200"),
        })
    }
}

fn connect(req: ureq::Request, cfg: &AiConfig) -> ureq::Request {
    match cfg.protocol {
        AiProtocol::OpenAi => {
            if cfg.api_key.trim().is_empty() { req } else { req.set("Authorization", &format!("Bearer {}", cfg.api_key.trim())) }
        }
        AiProtocol::Anthropic => {
            req.set("x-api-key", cfg.api_key.trim()).set("anthropic-version", "2023-06-01")
        }
        AiProtocol::Gemini => req.set("x-goog-api-key", cfg.api_key.trim()),
    }
}

fn http_json(method: &str, req: ureq::Request, body: Option<&str>, limit: u64) -> Result<serde_json::Value, String> {
    let result = match method {
        "GET" => req.call(),
        _ => req.send_string(body.unwrap_or("{}")),
    };
    let response = match result {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return Err(format!("接口 HTTP {code}（请核对密钥、模型与余额/权限）")),
        Err(e) => return Err(format!("无法连接接口：{e}")),
    };
    let mut buf = Vec::new();
    response.into_reader().take(limit + 1).read_to_end(&mut buf).map_err(|e| format!("读取响应失败：{e}"))?;
    if buf.len() as u64 > limit { return Err("接口响应过大".into()); }
    serde_json::from_slice(&buf).map_err(|e| format!("响应不是有效 JSON：{e}"))
}

/// 查询当前服务真正可用的模型，而不是把过期列表写死在界面里。
pub fn fetch_models(cfg: &AiConfig) -> Result<Vec<String>, String> {
    if cfg.api_key.trim().is_empty() && cfg.protocol != AiProtocol::OpenAi {
        return Err("此服务需要 API Key".into());
    }
    let mut url = cfg.models_endpoint()?;
    if cfg.protocol == AiProtocol::Anthropic { url.push_str("?limit=100"); }
    let agent = ureq::builder().timeout(Duration::from_secs(25)).user_agent(concat!("Field75HE-Console/", env!("CARGO_PKG_VERSION"))).build();
    let req = connect(agent.get(&url), cfg);
    let value = http_json("GET", req, None, 2 * 1024 * 1024)?;
    let mut models = Vec::new();
    match cfg.protocol {
        AiProtocol::OpenAi => {
            if let Some(arr) = value.get("data").and_then(|v| v.as_array()).or_else(|| value.as_array()) {
                for item in arr {
                    let id = item.get("id").and_then(|v| v.as_str()).or_else(|| item.as_str());
                    if let Some(id) = id.filter(|s| !s.trim().is_empty()) { models.push(id.trim().to_string()); }
                }
            }
        }
        AiProtocol::Anthropic => {
            if let Some(arr) = value.get("data").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(id) = item.get("id").and_then(|v| v.as_str()) { models.push(id.to_string()); }
                }
            }
        }
        AiProtocol::Gemini => {
            if let Some(arr) = value.get("models").and_then(|v| v.as_array()) {
                for item in arr {
                    let supports = item.get("supportedGenerationMethods").and_then(|v| v.as_array())
                        .is_none_or(|m| m.iter().any(|x| x.as_str() == Some("generateContent")));
                    if let Some(name) = item.get("name").and_then(|v| v.as_str()).filter(|_| supports) {
                        models.push(name.trim_start_matches("models/").to_string());
                    }
                }
            }
        }
    }
    models.sort();
    models.dedup();
    if models.is_empty() { return Err("服务返回了响应，但没有可用模型（检查账号权限或模型列表字段）".into()); }
    models.truncate(300);
    Ok(models)
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])]
}
fn scale(c: [u8; 3], k: f32) -> [u8; 3] {
    c.map(|v| (v as f32 * k).round().clamp(0.0, 255.0) as u8)
}
fn hash64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}
fn rand01(seed: u64) -> f32 {
    (hash64(seed) >> 40) as f32 / ((1u64 << 24) as f32)
}

fn color_hint(text: &str) -> Option<([u8; 3], [u8; 3])> {
    let table: &[(&[&str], [u8; 3], [u8; 3])] = &[
        (&["深海", "海", "蓝", "blue", "ocean", "星蓝", "冰川"], [32, 112, 255], [0, 214, 255]),
        (&["粉", "樱", "桃", "玫", "pink", "love", "甜"], [255, 86, 158], [255, 206, 225]),
        (&["落日", "夕阳", "橘", "橙", "暖", "sunset", "orange", "秋"], [255, 92, 32], [255, 190, 72]),
        (&["紫", "罗兰", "葡萄", "紫罗兰", "purple", "violet"], [142, 82, 255], [220, 140, 255]),
        (&["极光", "薄荷", "绿", "森", "aurora", "green", "青"], [0, 218, 152], [92, 230, 255]),
        (&["红", "炽", "火", "新年", "red", "燃烧"], [255, 48, 64], [255, 154, 74]),
        (&["白", "雪", "月", "霜", "银", "white", "silver", "雾"], [180, 206, 255], [248, 250, 255]),
        (&["金", "黄", "琥珀", "gold", "yellow", "柠檬"], [255, 184, 32], [255, 240, 154]),
    ];
    // 取前两个命中的色词，保留“橘红到紫罗兰”这类双色关系。
    let mut found: Vec<(usize, ([u8; 3], [u8; 3]))> = Vec::new();
    for (idx, (_, c1, c2)) in table.iter().enumerate() {
        let pos = table[idx].0.iter().filter_map(|k| text.find(k)).min();
        if let Some(pos) = pos {
            found.push((pos, (*c1, *c2)));
        }
    }
    found.sort_by_key(|(p, _)| *p);
    found.first().map(|(_, pair)| *pair)
}

fn local_recipe(prompt: &str, mode: CreativeMode, seed: u64) -> Recipe {
    let p = prompt.trim();
    let lower = p.to_lowercase();
    let mut hints = Vec::new();
    for block in ["深海", "海", "蓝", "蓝调", "冰川", "blue", "ocean", "星蓝", "粉", "樱", "桃", "玫", "pink", "love", "甜", "落日", "夕阳", "橘", "橙", "暖", "sunset", "orange", "秋", "紫", "罗兰", "葡萄", "purple", "violet", "极光", "薄荷", "绿", "森", "aurora", "green", "青", "红", "炽", "火", "red", "白", "雪", "月", "霜", "银", "white", "silver", "雾", "金", "黄", "琥珀", "gold", "yellow"] {
        if let Some(pos) = lower.find(block) {
            hints.push((pos, block));
        }
    }
    hints.sort_by_key(|(pos, _)| *pos);
    let mut picked: Vec<([u8; 3], [u8; 3])> = Vec::new();
    for (_, block) in hints {
        if let Some(pair) = color_hint(block) {
            if picked.last().map(|(c, _)| *c) != Some(pair.0) {
                picked.push(pair);
            }
            if picked.len() == 3 { break; }
        }
    }
    let fallback = [
        ([32, 112, 255], [0, 214, 255]),
        ([255, 92, 32], [255, 190, 72]),
        ([142, 82, 255], [255, 110, 196]),
        ([0, 218, 152], [92, 230, 255]),
        ([255, 86, 158], [255, 206, 225]),
        ([255, 184, 32], [255, 240, 154]),
    ];
    if picked.is_empty() {
        picked.push(fallback[(seed as usize) % fallback.len()]);
    }
    let primary = picked[0].0;
    let secondary = if picked.len() > 1 { picked[1].0 } else { picked[0].1 };
    let accent = if picked.len() > 2 { picked[2].0 } else { mix(picked.last().unwrap().1, [255, 255, 255], 0.38) };
    let background = mix(scale(primary, 0.16), [4, 6, 14], 0.48);
    let motif = if lower.contains("心") || lower.contains("love") || lower.contains("heart") {
        Motif::Heart
    } else if lower.contains("极光") || lower.contains("aurora") {
        Motif::Aurora
    } else if lower.contains("海") || lower.contains("波") || lower.contains("wave") {
        Motif::Waves
    } else if lower.contains("星") || lower.contains("萤") || lower.contains("闪") || lower.contains("spark") {
        Motif::Stars
    } else {
        Motif::None
    };
    let motion = if lower.contains("涟漪") || lower.contains("扩散") || lower.contains("ripple") {
        Motion::Ripple
    } else if lower.contains("闪") || lower.contains("星") || lower.contains("萤") || lower.contains("spark") {
        Motion::Sparkle
    } else if lower.contains("脉冲") || lower.contains("呼吸") || lower.contains("心跳") || lower.contains("pulse") {
        Motion::Pulse
    } else if lower.contains("流") || lower.contains("飘") || lower.contains("旋") {
        Motion::Flow
    } else {
        [Motion::Flow, Motion::Ripple, Motion::Sparkle, Motion::Pulse][(seed as usize >> 3) % 4]
    };
    let speed: f32 = if lower.contains("慢") || lower.contains("缓") { 0.6 } else if lower.contains("快") || lower.contains("急") { 1.5 } else { 1.0 };
    let intensity: f32 = if lower.contains("暗") || lower.contains("柔") { 0.6 } else if lower.contains("亮") || lower.contains("烈") { 1.0 } else { 0.86 };
    let base_title = if p.is_empty() { "无题星火".to_string() } else { truncate_chars(p, 14) };
    let title = format!("{} · {}", base_title, match mode { CreativeMode::Static => motif.label(), CreativeMode::Animation => motion.label() });
    let description = format!(
        "{} · {} · {}驱动 · 速度 {:.1}×",
        if mode == CreativeMode::Animation { "连续动画" } else { "静态构图" },
        motif.label(), motion.label(), speed
    );
    Recipe { title, description, mode, palette: [background, primary, secondary, accent], motion, motif, speed: speed.clamp(0.5, 2.0), intensity: intensity.clamp(0.3, 1.0), seed }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let clean: String = s.trim().chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= max { clean } else {
        let mut out: String = clean.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn ramp(p: [[u8; 3]; 4], t: f32) -> [u8; 3] {
    let t = t.rem_euclid(1.0);
    if t < 0.34 { mix(p[1], p[2], t / 0.34) }
    else if t < 0.72 { mix(p[2], p[3], (t - 0.34) / 0.38) }
    else { mix(p[3], p[1], (t - 0.72) / 0.28) }
}

fn heart_value(_r: &Recipe, u: f32, v: f32, phase: f32, animated: bool) -> f32 {
    let aspect = 2.53_f32;
    let pulse = if animated { 0.92 + 0.10 * (phase * std::f32::consts::TAU * 0.5).sin().abs() } else { 1.0 };
    let hx = (u - 0.5) * aspect / (0.72 * pulse);
    let hy = -(v - 0.49) / (0.43 * pulse);
    let a = hx * hx + hy * hy - 1.0;
    a * a * a - hx * hx * hy * hy * hy
}

/// 在给定相位上采样一条配方，返回 88 槽 RGB（5 个空槽与未映射键保持黑）。
fn sample_recipe(r: &Recipe, model: &Model, frame: usize, frames: usize) -> Vec<[u8; 3]> {
    let animated = r.mode == CreativeMode::Animation;
    let phase = if animated { frame as f32 / frames.max(1) as f32 } else { (r.seed % 1000) as f32 / 1000.0 };
    let tau = std::f32::consts::TAU;
    let positions = model.led_positions();
    let mut out = vec![[0u8; 3]; model.canvas_count];
    for (i, pos) in positions.iter().enumerate() {
        let Some((u, v)) = pos else { continue };
        let (u, v) = (*u, *v);
        let seed = r.seed ^ (i as u64).wrapping_mul(0x9e3779b9);
        // 基础色彩场
        let mut t = match r.motion {
            Motion::Flow => 0.20 + 0.55 * u + 0.16 * (1.0 - v) + 0.17 * (u * 4.2 - v * 2.5 + phase * tau).sin(),
            Motion::Ripple => {
                let d = ((u - 0.5).powi(2) * 1.4 + (v - 0.5).powi(2)).sqrt();
                0.24 + 0.46 * u + 0.24 * (d * 15.0 - phase * tau).sin()
            }
            Motion::Sparkle => 0.12 + 0.46 * (1.0 - v) + 0.18 * (u * 3.0 + phase * tau).sin(),
            Motion::Pulse => {
                let breath = 0.5 + 0.5 * (phase * tau).sin();
                0.18 + 0.46 * u + 0.17 * breath + 0.06 * (v * 9.0 + u * 2.0).sin()
            }
        };
        t = t.rem_euclid(1.0);
        let mut col = ramp(r.palette, t);
        if animated {
            match r.motion {
                Motion::Ripple => {
                    let d = ((u - 0.5).powi(2) * 1.3 + (v - 0.5).powi(2)).sqrt();
                    let ring = (0.5 + 0.5 * (d * 20.0 - phase * tau)).powf(3.0);
                    col = mix(col, r.palette[3], ring * 0.48 * r.intensity);
                }
                Motion::Sparkle => {
                    let rnd = rand01(seed);
                    let cycles = 1.0 + ((hash64(seed ^ 0x51ed) % 3) as f32);
                    let tw = (phase * tau * cycles + rnd * tau).sin().max(0.0).powf(7.0);
                    col = mix(col, mix(r.palette[3], [255, 255, 255], 0.35), tw * 0.95 * r.intensity);
                }
                Motion::Pulse => {
                    let g = (0.5 + 0.5 * (phase * tau).sin()).powf(2.2);
                    let dark = mix(r.palette[0], r.palette[1], 0.22);
                    col = mix(dark, col, (0.48 + 0.52 * g * r.intensity).clamp(0.0, 1.0));
                }
                Motion::Flow => {
                    let streak = (0.5 + 0.5 * (u * 9.0 + v * 3.0 - phase * tau)).powf(5.0);
                    col = mix(col, r.palette[3], streak * 0.30 * r.intensity);
                }
            }
        }
        // 空间主题
        match r.motif {
            Motif::Heart => {
                let hv = heart_value(r, u, v, phase, animated);
                let glow = (-hv.abs() * 4.5).exp();
                let inside = (hv <= 0.0).then(|| {
                    let center = 1.0 - (((u - 0.5) * 1.65).powi(2) + ((v - 0.47) * 2.15).powi(2)).sqrt().min(1.0);
                    mix(r.palette[1], r.palette[3], (0.28 + 0.58 * center).clamp(0.0, 1.0))
                });
                col = match inside {
                    Some(c) => mix(c, col, 0.12 + 0.08 * r.intensity),
                    None => mix(mix(r.palette[0], r.palette[1], 0.10), r.palette[2], glow * 0.65 * r.intensity),
                };
            }
            Motif::Stars => {
                let rnd = rand01(seed ^ 0xa53c9e1);
                if rnd > 0.48 {
                    let cycles = 1.0 + ((hash64(seed ^ 0x77aa) % 3) as f32);
                    let tw = if animated { (phase * tau * cycles + rnd * 14.0).sin().max(0.0).powf(4.0) } else { 0.45 + rnd * 0.55 };
                    let dark_tint = mix(r.palette[0], col, 0.30 + 0.25 * (1.0 - v));
                    col = mix(dark_tint, mix(r.palette[3], [255, 255, 255], 0.32), (tw * 0.86 * r.intensity).clamp(0.0, 1.0));
                } else {
                    col = mix(col, r.palette[0], 0.20);
                }
            }
            Motif::Waves => {
                let wave = (0.5 + 0.5 * ((v * 9.0) + (u * 5.0 - phase * tau).sin() * 1.8).sin()).powf(2.5);
                col = mix(col, r.palette[3], wave * 0.56 * r.intensity);
            }
            Motif::Aurora => {
                let ribbon = ((u * 6.5 - v * 5.0 + phase * tau).sin() * 0.5 + 0.5).powf(3.0);
                let ribbon2 = ((u * 3.5 + v * 8.0 - phase * tau * 0.996).sin() * 0.5 + 0.5).powf(5.0);
                let rich = mix(r.palette[1], r.palette[2], (0.15 + 0.7 * (v - 0.0) + 0.15 * ribbon).clamp(0.0, 1.0));
                col = mix(mix(r.palette[0], rich, 0.38 + 0.30 * r.intensity), r.palette[3], (ribbon * 0.46 + ribbon2 * 0.34) * r.intensity);
            }
            Motif::None => {}
        }
        // 强度主要控制暗部深浅，而不是把完整配色硬压成灰。
        let floor = mix(r.palette[0], col, 0.30);
        col = mix(floor, col, (0.58 + 0.42 * r.intensity).clamp(0.0, 1.0));
        out[i] = col;
    }
    out
}

pub fn preset_from_recipe(recipe: Recipe, provider: &str, parent_cloud_id: Option<u64>, parent_title: Option<String>, model: &Model) -> GeneratedPreset {
    let count = match recipe.mode { CreativeMode::Static => 1, CreativeMode::Animation => 24 };
    let frames: Vec<_> = (0..count).map(|f| sample_recipe(&recipe, model, f, count)).collect();
    let delay = if recipe.mode == CreativeMode::Static { 1000 } else { ((ANIMATION_FPS_DELAY_MS as f32) / recipe.speed.clamp(0.5, 2.0)).round().clamp(30.0, 240.0) as u16 };
    let delays_ms = vec![delay; frames.len()];
    GeneratedPreset {
        title: recipe.title.clone(), description: recipe.description.clone(), mode: recipe.mode,
        provider: provider.into(), seed: recipe.seed, parent_cloud_id, parent_title, recipe: Some(recipe), frames, delays_ms,
    }
}

pub fn generate_local(prompt: &str, mode: CreativeMode, seed: u64, model: &Model) -> GeneratedPreset {
    let recipe = local_recipe(prompt, mode, seed);
    preset_from_recipe(recipe, "本地灵感引擎", None, None, model)
}

#[derive(Deserialize)]
struct AiRecipeJson {
    #[serde(default)] title: Option<String>,
    #[serde(default)] description: Option<String>,
    #[serde(default)] palette: Vec<String>,
    #[serde(default)] motion: Option<String>,
    #[serde(default)] motif: Option<String>,
    #[serde(default)] speed: Option<f32>,
    #[serde(default)] intensity: Option<f32>,
}

fn strip_json_reply(raw: &str) -> &str {
    let raw = raw.trim();
    let raw = raw.strip_prefix("```json").or_else(|| raw.strip_prefix("```")).unwrap_or(raw);
    let raw = raw.strip_suffix("```").unwrap_or(raw).trim();
    match (raw.find('{'), raw.rfind('}')) {
        (Some(a), Some(b)) if b > a => &raw[a..=b],
        _ => raw,
    }
}

fn parse_ai_recipe(raw: &str, mode: CreativeMode, seed: u64, base: &Recipe) -> Result<Recipe, String> {
    let parsed: AiRecipeJson = serde_json::from_str(strip_json_reply(raw)).map_err(|e| format!("AI 配方不是有效 JSON：{e}"))?;
    if parsed.palette.len() < 4 { return Err("AI 配方 palette 少于 4 色".into()); }
    let mut palette = [[0u8; 3]; 4];
    for (dst, src) in palette.iter_mut().zip(parsed.palette.iter()) {
        *dst = parse_hex(src).ok_or_else(|| format!("AI 配方颜色无效：{src}"))?;
    }
    Ok(Recipe {
        title: truncate_chars(parsed.title.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&base.title), 28),
        description: truncate_chars(parsed.description.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&base.description), 96),
        mode,
        palette,
        motion: parsed.motion.as_deref().and_then(Motion::parse).unwrap_or(base.motion),
        motif: parsed.motif.as_deref().and_then(Motif::parse).unwrap_or(base.motif),
        speed: parsed.speed.unwrap_or(base.speed).clamp(0.5, 2.0),
        intensity: parsed.intensity.unwrap_or(base.intensity).clamp(0.3, 1.0),
        seed,
    })
}

fn ai_chat(cfg: &AiConfig, system: &str, user: &str) -> Result<String, String> {
    let endpoint = cfg.endpoint()?;
    let model_name = cfg.sanitized_model();
    let body = match cfg.protocol {
        AiProtocol::OpenAi => serde_json::json!({
            "model": model_name,
            "temperature": 0.75,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ]
        }),
        AiProtocol::Anthropic => serde_json::json!({
            "model": model_name,
            "max_tokens": 4096,
            "temperature": 0.75,
            "system": system,
            "messages": [{"role": "user", "content": user}]
        }),
        AiProtocol::Gemini => serde_json::json!({
            "system_instruction": {"parts": [{"text": system}]},
            "contents": [{"role": "user", "parts": [{"text": user}]}],
            "generationConfig": {"temperature": 0.75, "responseMimeType": "application/json"}
        }),
    }.to_string();
    let agent = ureq::builder().timeout(Duration::from_secs(45)).user_agent(concat!("Field75HE-Console/", env!("CARGO_PKG_VERSION"))).build();
    let request = connect(agent.post(&endpoint).set("Content-Type", "application/json"), cfg);
    let value = http_json("POST", request, Some(&body), MAX_RESPONSE)?;
    match cfg.protocol {
        AiProtocol::OpenAi => {
            value["choices"][0]["message"]["content"].as_str().map(|s| s.to_string())
                .ok_or_else(|| "AI 响应缺少 choices[0].message.content".into())
        }
        AiProtocol::Anthropic => {
            let parts = value["content"].as_array().ok_or("Anthropic 响应缺少 content")?;
            let text: String = parts.iter().filter_map(|p| {
                (p.get("type").and_then(|v| v.as_str()) == Some("text")).then(|| p.get("text").and_then(|v| v.as_str())).flatten()
            }).collect::<Vec<_>>().join("");
            if text.trim().is_empty() { Err("Anthropic 响应没有文本内容".into()) } else { Ok(text) }
        }
        AiProtocol::Gemini => {
            let parts = value["candidates"][0]["content"]["parts"].as_array().ok_or("Gemini 响应缺少 candidates[0].content.parts")?;
            let text = parts.iter().filter_map(|p| p.get("text").and_then(|v| v.as_str())).collect::<Vec<_>>().join("");
            if text.trim().is_empty() { Err("Gemini 响应没有文本内容".into()) } else { Ok(text) }
        }
    }
}

const RECIPE_SYSTEM: &str = "You are a lighting art director for an 83-LED compact mechanical keyboard. Reply with ONE JSON object only, no markdown. Schema: {\"title\":\"Chinese title <=16 chars\",\"description\":\"Chinese summary <=50 chars\",\"palette\":[\"#RRGGBB\",\"#RRGGBB\",\"#RRGGBB\",\"#RRGGBB\"],\"motion\":\"flow|ripple|sparkle|pulse\",\"motif\":\"none|heart|stars|waves|aurora\",\"speed\":0.5..2.0,\"intensity\":0.3..1.0}. palette order is background(dark negative space), primary, secondary, accent(highlight). Prefer rich saturated luminous key colours, avoid pure white/black dominance, maintain hue harmony. The local renderer will build all frames deterministically.";

pub fn generate_with_ai(prompt: &str, mode: CreativeMode, seed: u64, model: &Model, cfg: &AiConfig) -> Result<GeneratedPreset, String> {
    let base = local_recipe(prompt, mode, seed);
    let user = format!("Mode: {}. User lighting idea: {}\nSeed for deterministic variety: {}. Return the JSON recipe.", mode.label(), prompt.trim(), seed);
    let reply = ai_chat(cfg, RECIPE_SYSTEM, &user)?;
    let recipe = parse_ai_recipe(&reply, mode, seed, &base)?;
    Ok(preset_from_recipe(recipe, "AI 编导", None, None, model))
}

pub fn draft_summary(draft: &Draft) -> String {
    let (mut sr, mut sg, mut sb, mut n) = (0u64, 0u64, 0u64, 0u64);
    let mut coverage = 0u64;
    for frame in &draft.frames {
        for c in frame {
            if *c != [0, 0, 0] { sr += c[0] as u64; sg += c[1] as u64; sb += c[2] as u64; n += 1; coverage += 1; }
        }
    }
    let avg = if n > 0 { [ (sr / n) as u8, (sg / n) as u8, (sb / n) as u8 ] } else { [0,0,0] };
    let mut motion = 0u64;
    for pair in draft.frames.windows(2) {
        motion += pair[0].iter().zip(pair[1].iter()).map(|(a,b)| (a[0] as i32 - b[0] as i32).unsigned_abs() + (a[1] as i32 - b[1] as i32).unsigned_abs() + (a[2] as i32 - b[2] as i32).unsigned_abs()).sum::<u32>() as u64;
    }
    let total_slots = (draft.frames.len() * 88).max(1) as f64;
    format!("Original title: {}; device: {}; kind: {}; frames: {}; duration_ms: {}; lit coverage: {:.0}%; mean RGB #{:02X}{:02X}{:02X}; frame-to-frame change: {:.2} per channel", draft.title, draft.device, if draft.kind == CloudKind::Gif {"animated"} else {"still"}, draft.frames.len(), draft.duration_ms, coverage as f64 / total_slots * 100.0, avg[0], avg[1], avg[2], motion as f64 / total_slots)
}

#[derive(Clone, Debug, Deserialize)]
struct VariationPlanJson {
    #[serde(default)] title: Option<String>,
    #[serde(default)] description: Option<String>,
    hue_shift: f32,
    #[serde(default = "one")] saturation: f32,
    #[serde(default = "one")] brightness: f32,
    #[serde(default)] trail: f32,
    #[serde(default = "one")] tempo: f32,
}
fn one() -> f32 { 1.0 }
fn clamp_plan(mut plan: VariationPlanJson) -> VariationPlanJson {
    plan.hue_shift = plan.hue_shift.clamp(-180.0, 180.0);
    plan.saturation = plan.saturation.clamp(0.5, 1.55);
    plan.brightness = plan.brightness.clamp(0.65, 1.35);
    plan.trail = plan.trail.clamp(0.0, 0.55);
    plan.tempo = plan.tempo.clamp(0.6, 1.6);
    plan
}

fn local_variation_plan(prompt: &str, seed: u64, animated: bool) -> VariationPlanJson {
    let p = prompt.to_lowercase();
    let hue = if p.contains("冰") || p.contains("蓝") || p.contains("海") || p.contains("青") || p.contains("冷") { 205.0 }
        else if p.contains("紫") { 275.0 }
        else if p.contains("绿") || p.contains("薄荷") || p.contains("森") { 118.0 }
        else if p.contains("橙") || p.contains("金") || p.contains("暖") || p.contains("落日") { 34.0 }
        else if p.contains("粉") || p.contains("玫") || p.contains("樱") { 318.0 }
        else { [28.0, -34.0, 78.0, 142.0, 205.0, 286.0][(seed as usize) % 6] };
    VariationPlanJson {
        title: None,
        description: None,
        hue_shift: hue,
        saturation: if p.contains("霓虹") || p.contains("浓") || p.contains("鲜") { 1.24 } else if p.contains("柔") || p.contains("淡") { 0.84 } else { 1.06 },
        brightness: if p.contains("暗") || p.contains("深夜") { 0.86 } else if p.contains("亮") { 1.08 } else { 1.0 },
        trail: if animated && (p.contains("拖尾") || p.contains("余晖") || p.contains("流光") || p.contains("trail")) { 0.34 } else { 0.0 },
        tempo: if p.contains("快") { 1.28 } else if p.contains("慢") { 0.76 } else { 1.0 },
    }
}

fn apply_plan(draft: &Draft, plan: &VariationPlanJson, provider: &str, seed: u64) -> GeneratedPreset {
    let mut transformed: Vec<Vec<[u8; 3]>> = draft.frames.iter().map(|frame| frame.iter().map(|c| {
        if *c == [0,0,0] { return *c; }
        let [h, s, v] = rgb_to_hsv(*c);
        let hue = (h + plan.hue_shift).rem_euclid(360.0);
        hsv_to_rgb([hue, (s * plan.saturation).clamp(0.0, 1.0), (v * plan.brightness).clamp(0.0, 1.0)])
    }).collect()).collect();
    if plan.trail > 0.0 && transformed.len() > 1 {
        for f in 1..transformed.len() {
            let prev = transformed[f - 1].clone();
            for i in 0..transformed[f].len().min(prev.len()) {
                transformed[f][i] = mix(transformed[f][i], prev[i], plan.trail * 0.72);
            }
        }
    }
    let mode = if draft.kind == CloudKind::Gif { CreativeMode::Animation } else { CreativeMode::Static };
    let delays_ms: Vec<u16> = match mode {
        CreativeMode::Static => vec![1000],
        CreativeMode::Animation => draft.delays_cs.iter().map(|cs| ((u32::from(*cs) * 10) as f32 / plan.tempo).round().clamp(30.0, 240.0) as u16).collect(),
    };
    let base_title = truncate_chars(&draft.title, 14);
    let title = truncate_chars(plan.title.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&format!("{base_title} · 变奏")), 30);
    let description = truncate_chars(plan.description.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(&format!("基于 #{}「{}」· 色相 {:+.0}° · 饱和 {:.2}× · 亮度 {:.2}× · 流速 {:.2}×{}", draft.id, draft.title, plan.hue_shift, plan.saturation, plan.brightness, plan.tempo, if plan.trail > 0.0 { " · 带余晖" } else { "" })), 120);
    GeneratedPreset { title, description, mode, provider: provider.into(), seed, parent_cloud_id: Some(draft.id), parent_title: Some(draft.title.clone()), recipe: None, frames: transformed, delays_ms }
}

pub fn vary_local(draft: &Draft, prompt: &str, seed: u64) -> GeneratedPreset {
    let plan = clamp_plan(local_variation_plan(prompt, seed, draft.kind == CloudKind::Gif));
    apply_plan(draft, &plan, "本地变奏", seed)
}

const VARIATION_SYSTEM: &str = "You are a lighting art director creating a derivative of a converted mechanical-keyboard preset. Reply with ONE JSON object only, no markdown. Schema: {\"title\":\"Chinese name <=16 chars\",\"description\":\"Chinese <=50 chars\",\"hue_shift\":-180..180,\"saturation\":0.5..1.55,\"brightness\":0.65..1.35,\"trail\":0..0.55,\"tempo\":0.6..1.6}. The source frames stay the base: the deterministic local engine rotates HSV, applies saturation/brightness, optionally adds temporal trails and scales delays. Use trail>0 only for animated presets. Respect the user's wish while keeping the original motif recognizable.";

pub fn vary_with_ai(draft: &Draft, prompt: &str, seed: u64, cfg: &AiConfig) -> Result<GeneratedPreset, String> {
    let base = clamp_plan(local_variation_plan(prompt, seed, draft.kind == CloudKind::Gif));
    let user = format!("{}\nUser wish for the derivative: {}", draft_summary(draft), if prompt.trim().is_empty() { "surprise me with a tasteful palette shift" } else { prompt.trim() });
    let reply = ai_chat(cfg, VARIATION_SYSTEM, &user)?;
    let mut plan: VariationPlanJson = serde_json::from_str(strip_json_reply(&reply)).map_err(|e| format!("AI 变奏计划无效：{e}"))?;
    if !plan.hue_shift.is_finite() || !plan.saturation.is_finite() || !plan.brightness.is_finite() || !plan.trail.is_finite() || !plan.tempo.is_finite() {
        return Err("AI 变奏计划包含非有限数".into());
    }
    if base.title.is_some() && plan.title.is_none() { plan.title = base.title; }
    let plan = clamp_plan(plan);
    Ok(apply_plan(draft, &plan, "AI 变奏", seed))
}

/// 后台线程用：有 BYOK 时尝试 AI，失败回退本地并附带简短说明；没有密钥直接本地生成。
pub fn generate_smart(prompt: &str, mode: CreativeMode, seed: u64, model: &Model, cfg: Option<AiConfig>) -> (GeneratedPreset, Option<String>) {
    if let Some(cfg) = cfg {
        match generate_with_ai(prompt, mode, seed, model, &cfg) {
            Ok(p) => return (p, None),
            Err(e) => return (generate_local(prompt, mode, seed, model), Some(format!("AI 未成功，已回退本地生成：{}", truncate_chars(&e, 72)))),
        }
    }
    (generate_local(prompt, mode, seed, model), None)
}

pub fn vary_smart(draft: &Draft, prompt: &str, seed: u64, cfg: Option<AiConfig>) -> (GeneratedPreset, Option<String>) {
    if let Some(cfg) = cfg {
        match vary_with_ai(draft, prompt, seed, &cfg) {
            Ok(p) => return (p, None),
            Err(e) => return (vary_local(draft, prompt, seed), Some(format!("AI 未成功，已回退本地变奏：{}", truncate_chars(&e, 72)))),
        }
    }
    (vary_local(draft, prompt, seed), None)
}

/// 写入 `ai-settings.json` 的非秘密字段；API Key 永不进入这个结构或日志。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiStoredSettings {
    pub provider: String,
    pub protocol: AiProtocol,
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub models: Vec<String>,
}

fn powershell_dpapi(script: &str, input: &str) -> Result<String, String> {
    use std::io::Write;
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut child = Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn().map_err(|e| format!("无法启动 Windows 凭据保护：{e}"))?;
    child.stdin.take().ok_or("凭据保护 stdin 不可用")?.write_all(input.as_bytes()).map_err(|e| format!("写入凭据保护失败：{e}"))?;
    let out = child.wait_with_output().map_err(|e| format!("等待凭据保护失败：{e}"))?;
    if !out.status.success() {
        return Err(format!("Windows 凭据保护失败：{}", String::from_utf8_lossy(&out.stderr).trim().chars().take(120).collect::<String>()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// 使用当前 Windows 用户的 DPAPI 加密 API Key；密文只能同一用户 / 机器解密。
pub fn protect_secret(secret: &str) -> Result<String, String> {
    use base64::Engine;
    if secret.is_empty() { return Err("API Key 为空".into()); }
    let script = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $b=[Convert]::FromBase64String([Console]::In.ReadToEnd().Trim()); $p=[System.Security.Cryptography.ProtectedData]::Protect($b,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($p))";
    powershell_dpapi(script, &base64::engine::general_purpose::STANDARD.encode(secret.as_bytes()))
}

pub fn unprotect_secret(cipher: &str) -> Result<String, String> {
    use base64::Engine;
    let script = "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Security; $b=[Convert]::FromBase64String([Console]::In.ReadToEnd().Trim()); $p=[System.Security.Cryptography.ProtectedData]::Unprotect($b,$null,[System.Security.Cryptography.DataProtectionScope]::CurrentUser); [Console]::Out.Write([Convert]::ToBase64String($p))";
    let plain = powershell_dpapi(script, cipher.trim())?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(plain.trim()).map_err(|_| "已保存的密钥解码失败".to_string())?;
    String::from_utf8(bytes).map_err(|_| "已保存的密钥不是有效 UTF-8".to_string())
}

#[derive(Clone, Copy, Debug)]
pub struct AudioInsight {
    pub brightness: f32,
    pub flatness: f32,
    pub pulse: f32,
    pub energy: f32,
}
impl AudioInsight {
    pub fn warmth(self) -> f32 { (1.0 - self.brightness).clamp(0.0, 1.0) }
    pub fn texture(self) -> f32 { (self.flatness / 0.55).clamp(0.0, 1.0) }
}
pub fn audio_insight(audio: &AudioFrame) -> AudioInsight {
    AudioInsight { brightness: audio.brightness.clamp(0.0,1.0), flatness: audio.flatness.clamp(0.0,1.0), pulse: audio.beat_strength.clamp(0.0,1.0), energy: audio.energy.clamp(0.0,1.0) }
}

/// 推荐使用的稳定滑窗帧数（分析器约 30 Hz，150 帧约 5 秒）。
pub const RECOMMENDATION_WINDOW_FRAMES: usize = 150;
/// 滑窗填满后每新增这么多帧重算一次展示排序，约 1 秒，避免每帧重排按钮。
pub const RECOMMENDATION_PUBLISH_EVERY: usize = 30;

#[derive(Clone, Copy, Debug, Default)]
struct AudioProfile {
    brightness: f32,
    flatness: f32,
    pulse: f32,
    energy: f32,
    bass: f32,
}

impl AudioProfile {
    fn from_frame(audio: &AudioFrame) -> Self {
        Self {
            brightness: audio.brightness.clamp(0.0, 1.0),
            flatness: audio.flatness.clamp(0.0, 1.0),
            pulse: audio.beat_strength.clamp(0.0, 1.0),
            energy: audio.energy.clamp(0.0, 1.0),
            bass: audio.bass.clamp(0.0, 1.0),
        }
    }

    fn mean(samples: &VecDeque<Self>) -> Self {
        let n = samples.len().max(1) as f32;
        let mut out = Self::default();
        for s in samples {
            out.brightness += s.brightness;
            out.flatness += s.flatness;
            out.pulse += s.pulse;
            out.energy += s.energy;
            out.bass += s.bass;
        }
        out.brightness /= n;
        out.flatness /= n;
        out.pulse /= n;
        out.energy /= n;
        out.bass /= n;
        out
    }
}

/// 音乐推荐的稳定滑窗：先积累 150 帧（约 5 秒），之后每 30 帧（约 1 秒）才刷新展示排序。
///
/// UI 点击时必须应用界面上显示的那条 [`AudioRecommendation`]，不能拿排序索引重新计算，
/// 否则窗口刷新或停止采集的瞬间可能把按钮指向另一条方案。
#[derive(Clone, Debug, Default)]
pub struct AudioAdvisor {
    samples: VecDeque<AudioProfile>,
    stable: Vec<AudioRecommendation>,
    since_publish: usize,
}

impl AudioAdvisor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 清空滑窗与当前展示的候选；返回是否确实清掉了内容。
    pub fn reset(&mut self) -> bool {
        let changed = !self.samples.is_empty() || !self.stable.is_empty();
        self.samples.clear();
        self.stable.clear();
        self.since_publish = 0;
        changed
    }

    /// 每来一帧音频调用一次。返回 true 表示展示的推荐结果发生了变化。
    pub fn observe(&mut self, audio: &AudioFrame) -> bool {
        if !audio.active || !audio.music_active {
            return self.reset();
        }
        if self.samples.len() == RECOMMENDATION_WINDOW_FRAMES {
            self.samples.pop_front();
        }
        self.samples.push_back(AudioProfile::from_frame(audio));
        self.since_publish = self.since_publish.saturating_add(1);
        if self.samples.len() < RECOMMENDATION_WINDOW_FRAMES {
            return false;
        }
        if !self.stable.is_empty() && self.since_publish < RECOMMENDATION_PUBLISH_EVERY {
            return false;
        }
        self.since_publish = 0;
        let mean = AudioProfile::mean(&self.samples);
        self.stable = recommend_from_values(mean.brightness, mean.flatness, mean.pulse, mean.energy, mean.bass);
        true
    }

    pub fn filled(&self) -> usize {
        self.samples.len()
    }

    pub fn ready(&self) -> bool {
        self.samples.len() >= RECOMMENDATION_WINDOW_FRAMES && !self.stable.is_empty()
    }

    pub fn recommendations(&self) -> &[AudioRecommendation] {
        &self.stable
    }
}

#[derive(Clone, Debug)]
pub struct AudioRecommendation {
    pub title: &'static str,
    pub effect: EffectKind,
    pub from: [u8; 3],
    pub to: [u8; 3],
    pub accent: [u8; 3],
    pub speed: f32,
    pub sensitivity: f32,
    pub score: f32,
    pub reason: String,
}

/// 低层声学特征到现有灯效/配色的可解释映射；不是乐器/曲风分类器，也不声称精确识别音色。
#[cfg(test)]
pub fn recommend_for_audio(audio: &AudioFrame) -> Vec<AudioRecommendation> {
    let x = audio_insight(audio);
    recommend_from_values(x.brightness, x.flatness, x.pulse, x.energy, audio.bass.clamp(0.0, 1.0))
}

fn recommend_from_values(b: f32, flatness: f32, p: f32, e: f32, bass: f32) -> Vec<AudioRecommendation> {
    let b = b.clamp(0.0, 1.0);
    let p = p.clamp(0.0, 1.0);
    let e = e.clamp(0.0, 1.0);
    let bass = bass.clamp(0.0, 1.0);
    let texture = (flatness.clamp(0.0, 1.0) / 0.55).clamp(0.0, 1.0);
    let warm = (1.0 - b).clamp(0.0, 1.0);
    let mut out = vec![
        AudioRecommendation {
            title: "霓虹频谱 · 清亮脉冲", effect: EffectKind::RhythmSpectrum,
            from: [0, 220, 255], to: [255, 64, 170], accent: [180, 244, 255],
            speed: (0.85 + p * 0.6).clamp(0.7, 1.7), sensitivity: (0.95 + b * 0.45).clamp(0.8, 1.6),
            score: 0.30 * b + 0.48 * p + 0.22 * e + 0.12 * texture,
            reason: format!("明亮度高 {:.0}% · 瞬态 {:.0}% → 冷青到品红的清晰频谱柱", b * 100.0, p * 100.0),
        },
        AudioRecommendation {
            title: "琥珀三频 · 暖厚律动", effect: EffectKind::BassTiles,
            from: [255, 112, 34], to: [0, 198, 255], accent: [255, 214, 92],
            speed: (0.75 + p * 0.45).clamp(0.6, 1.4), sensitivity: (0.9 + bass * 0.5).clamp(0.8, 1.6),
            score: 0.36 * warm + 0.46 * bass + 0.18 * e + 0.10 * p + 0.08,
            reason: format!("暖度 {:.0}% · 低频能量 {:.0}% → 琥珀与冷青互衬，低频驱动底层灯砖", warm * 100.0, bass * 100.0),
        },
        AudioRecommendation {
            title: "液态星云 · 舒缓流光", effect: EffectKind::LiquidMetal,
            from: [64, 112, 255], to: [208, 86, 255], accent: [0, 230, 208],
            speed: (0.70 + e * 0.25).clamp(0.6, 1.2), sensitivity: (0.8 + e * 0.35).clamp(0.8, 1.4),
            score: 0.42 * e * (1.0 - p * 0.65) + 0.32 * warm + 0.20 * (1.0 - texture) + 0.08,
            reason: format!("能量 {:.0}% · 冲击 {:.0}% · 音调性 {:.0}% → 蓝紫与薄荷光球缓慢融合", e * 100.0, p * 100.0, (1.0 - texture) * 100.0),
        },
        AudioRecommendation {
            title: "双束追光 · 舞台高光", effect: EffectKind::Spotlights,
            from: [0, 210, 255], to: [255, 214, 120], accent: [255, 80, 170],
            speed: (0.9 + p * 0.5).clamp(0.75, 1.55), sensitivity: (0.9 + p * 0.45).clamp(0.8, 1.5),
            score: 0.28 * b + 0.38 * p + 0.20 * texture + 0.10 * e + 0.04,
            reason: format!("高频亮度 {:.0}% · 宽带质感 {:.0}% → 青白主光与琥珀辅光随瞬态摇摆", b * 100.0, texture * 100.0),
        },
        AudioRecommendation {
            title: "呼吸琥珀 · 安静留白", effect: EffectKind::Breath,
            from: [255, 148, 64], to: [255, 92, 112], accent: [255, 228, 168],
            speed: (0.65 + e * 0.3).clamp(0.55, 1.1), sensitivity: 0.85,
            score: 0.40 * (1.0 - e) + 0.24 * (1.0 - p) + 0.16 * warm + 0.04,
            reason: format!("低能量 {:.0}% · 弱瞬态 → 低刺激的暖橙呼吸，适合安静段落", (1.0 - e) * 100.0),
        },
    ];
    for r in &mut out { if !r.score.is_finite() { r.score = 0.0; } }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(3);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_static_and_animation_are_deterministic_and_use_led_canvas() {
        let model = Model::load();
        let a = generate_local("深海蓝到薄荷青，像极光一样流动，少量星星闪烁", CreativeMode::Animation, 42, &model);
        let b = generate_local("深海蓝到薄荷青，像极光一样流动，少量星星闪烁", CreativeMode::Animation, 42, &model);
        assert_eq!(a.mode, CreativeMode::Animation);
        assert_eq!(a.frames.len(), 24);
        assert_eq!(a.frames[0].len(), 88);
        assert_eq!(a.frames[0], b.frames[0]);
        assert!(a.recipe.as_ref().unwrap().palette[1] != a.recipe.as_ref().unwrap().palette[2]);
        assert!(a.frames.iter().flatten().any(|c| *c != [0, 0, 0]));
        assert_ne!(a.frames[0], a.frames[8], "动画不同相位应真的变色");
        assert_eq!(a.frames[0][11], [0, 0, 0], "空槽保持黑");
        let still = generate_local("粉红糖樱爱心", CreativeMode::Static, 7, &model);
        assert_eq!(still.frames.len(), 1);
        assert_eq!(still.recipe.as_ref().unwrap().motif, Motif::Heart);
        assert!(still.frames[0].iter().filter(|c| **c != [0,0,0]).count() >= 83);
    }

    #[test]
    fn ai_recipe_is_schema_validated_and_clamped() {
        let base = local_recipe("蓝色星野", CreativeMode::Animation, 9);
        let raw = "```json\n{\"title\":\"星海回响\",\"description\":\"冰蓝与玫红交织的星野\",\"palette\":[\"#050A18\",\"#168CFF\",\"#FF4D9D\",\"#D6F4FF\"],\"motion\":\"sparkle\",\"motif\":\"stars\",\"speed\":9,\"intensity\":0.1}\n```";
        let r = parse_ai_recipe(raw, CreativeMode::Animation, 9, &base).unwrap();
        assert_eq!(r.title, "星海回响");
        assert_eq!(r.palette[2], [0xff, 0x4d, 0x9d]);
        assert_eq!(r.speed, 2.0);
        assert_eq!(r.intensity, 0.3);
        assert!(parse_ai_recipe("{\"palette\":[\"nope\"]}", CreativeMode::Static, 1, &base).is_err());
    }

    #[test]
    fn variation_preserves_source_geometry_and_records_parent() {
        let mut f = vec![[0u8; 3]; 88];
        f[0] = [255, 40, 40]; f[41] = [0, 180, 220];
        let draft = Draft { id: 77888, title: "测试心电图".into(), device: "Ace 75".into(), author: "t".into(), share_code: "abcd".into(), kind: CloudKind::Gif, frames: vec![f.clone(), { let mut g=f.clone(); g[0]=[200,10,20]; g }], delays_cs: vec![5,8], source_frames: 2, duration_ms: 130, notes: vec![], unmapped: vec![], invalid_colors: 0 };
        let v = vary_local(&draft, "冰蓝一点，带拖尾，慢一些", 123);
        assert_eq!(v.parent_cloud_id, Some(77888));
        assert_eq!(v.frames[0].len(), 88);
        assert_eq!(v.frames[0][11], [0,0,0], "未占用槽不变");
        assert!(v.frames[0][41] != f[41], "有效灯位应随色相计划改变");
        assert!(v.frames[0][0] != f[0]);
        assert_eq!(v.delays_ms.len(), 2);
        assert!(v.delays_ms[0] > 50, "慢一些应增加延迟");
        assert!(v.description.contains("拖尾") || v.delays_ms[0] > 50);
        assert_eq!(vary_local(&draft, "x", 9).frames[0][0], vary_local(&draft, "x", 9).frames[0][0]);
    }

    #[test]
    fn audio_recommendations_are_deterministic_and_respond_to_timbre() {
        let mut bright = AudioFrame::default();
        bright.active = true; bright.music_active = true; bright.energy = 0.72; bright.beat_strength = 0.8; bright.brightness = 0.82; bright.flatness = 0.3;
        let a = recommend_for_audio(&bright);
        assert_eq!(a.len(), 3);
        assert_eq!(a[0].effect, EffectKind::RhythmSpectrum);
        assert!(a[0].reason.contains("明亮度"));
        let mut warm = AudioFrame::default();
        warm.active = true; warm.music_active = true; warm.energy = 0.45; warm.bass=0.83; warm.beat_strength=0.15; warm.brightness=0.18; warm.flatness=0.12;
        let b = recommend_for_audio(&warm);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].effect, EffectKind::BassTiles);
        assert_ne!(a[0].effect, b[0].effect);
        assert!(b[0].score.is_finite() && b[0].speed.is_finite());
    }

    #[test]
    fn audio_advisor_waits_for_a_full_window_and_throttles_republishing() {
        let mut bright = AudioFrame::default();
        bright.active = true;
        bright.music_active = true;
        bright.energy = 0.72;
        bright.beat_strength = 0.8;
        bright.brightness = 0.82;
        bright.flatness = 0.3;
        let mut warm = AudioFrame::default();
        warm.active = true;
        warm.music_active = true;
        warm.energy = 0.45;
        warm.beat_strength = 0.15;
        warm.brightness = 0.18;
        warm.flatness = 0.12;
        warm.bass = 0.83;

        let mut advisor = AudioAdvisor::new();
        for _ in 0..RECOMMENDATION_WINDOW_FRAMES - 1 {
            assert!(!advisor.observe(&bright));
        }
        assert!(!advisor.ready(), "未满 150 帧不应展示候选");
        assert!(advisor.observe(&bright));
        assert!(advisor.ready());
        assert_eq!(advisor.filled(), RECOMMENDATION_WINDOW_FRAMES);
        assert_eq!(advisor.recommendations()[0].effect, EffectKind::RhythmSpectrum);

        for _ in 0..RECOMMENDATION_PUBLISH_EVERY - 1 {
            assert!(!advisor.observe(&bright), "发布间隔内不应重排");
        }
        assert!(advisor.observe(&bright), "每新增 30 帧才允许刷新排序");

        let mut changed = false;
        for _ in 0..RECOMMENDATION_WINDOW_FRAMES * 4 {
            advisor.observe(&warm);
            if advisor.recommendations()[0].effect == EffectKind::BassTiles {
                changed = true;
                break;
            }
        }
        assert!(changed, "持续的暖声/低频输入应能把稳定推荐切换到三频灯砖");

        let mut silent = bright;
        silent.music_active = false;
        assert!(advisor.observe(&silent));
        assert!(!advisor.ready());
        assert_eq!(advisor.filled(), 0);
        assert!(advisor.recommendations().is_empty());
    }

    #[test]
    fn base_url_validation_rejects_userinfo_and_remote_plain_http() {
        let cfg = |base: &str| AiConfig {
            api_key: "test-key".into(),
            base_url: base.into(),
            model: "test-model".into(),
            protocol: AiProtocol::OpenAi,
        };
        for ok in [
            "https://api.example.com/v1",
            "http://127.0.0.1:3425/v1",
            "http://localhost:11434/v1",
        ] {
            assert!(cfg(ok).validate_base().is_ok(), "{ok} should be allowed");
        }
        for bad in [
            "http://127.0.0.1:80@evil.example/v1",
            "http://localhost:80@evil.example/v1",
            "http://127.0.0.1.evil.example:80/v1",
            "http://example.com/v1",
            "http://127.0.0.1/v1",
            "http://localhost/v1",
            "https://user@example.com/v1",
            "https://api.example.com/v1?target=x",
            "https://api.example.com/v1#fragment",
            "file:///tmp/model",
        ] {
            assert!(cfg(bad).validate_base().is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn model_discovery_does_not_require_a_model_name() {
        let (port, h) = mock_http_once(serde_json::json!({"data": [{"id": "fresh-model"}]}), |req| {
            assert!(req.starts_with("GET /v1/models HTTP/1.1"));
        });
        let openai = AiConfig {
            api_key: "test-key".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: String::new(),
            protocol: AiProtocol::OpenAi,
        };
        assert_eq!(fetch_models(&openai).unwrap(), vec!["fresh-model"]);
        h.join().unwrap();

        let gemini = AiConfig {
            api_key: "test-key".into(),
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            model: String::new(),
            protocol: AiProtocol::Gemini,
        };
        assert!(gemini.models_endpoint().is_ok(), "模型列表不依赖已选模型");
        assert!(gemini.endpoint().is_err(), "真正生成仍必须提供 Gemini 模型名");
    }

    #[test]
    fn ai_chat_uses_configured_endpoint_and_validates_structured_reply() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = sock.read(&mut buf).unwrap();
                if n == 0 { break; }
                raw.extend_from_slice(&buf[..n]);
                if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..head_end]);
                    let need = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
                    }).unwrap_or(0);
                    if raw.len() >= head_end + 4 + need { break; }
                }
            }
            let text = String::from_utf8_lossy(&raw);
            assert!(text.starts_with("POST /v1/chat/completions HTTP/1.1"), "request line: {}", text.lines().next().unwrap_or(""));
            let lower = text.to_ascii_lowercase();
            assert!(lower.contains("authorization:") && lower.contains("test-key"), "BYOK header missing");
            assert!(text.contains("lighting art director"), "system prompt missing");
            let content = serde_json::json!({
                "title": "星海回响",
                "description": "冰蓝到薄荷的星野",
                "palette": ["#050A18", "#168CFF", "#00DFA0", "#D6F4FF"],
                "motion": "sparkle", "motif": "stars", "speed": 1.2, "intensity": 0.9
            }).to_string();
            let body = serde_json::json!({"choices":[{"message":{"content":content}}]}).to_string();
            write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let cfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1"), model: "local-mock".into(), protocol: AiProtocol::OpenAi };
        let model = Model::load();
        let p = generate_with_ai("冰蓝星海", CreativeMode::Animation, 55, &model, &cfg).unwrap();
        server.join().unwrap();
        assert_eq!(p.provider, "AI 编导");
        assert_eq!(p.title, "星海回响");
        assert_eq!(p.frames.len(), 24);
        assert_eq!(p.frames[0][11], [0, 0, 0]);
        assert_eq!(p.recipe.unwrap().motif, Motif::Stars);
        let insecure = AiConfig { api_key: "x".into(), base_url: "http://example.com/v1".into(), model: "m".into(), protocol: AiProtocol::OpenAi };
        assert!(insecure.endpoint().is_err(), "非本机明文模型地址应被拒绝");
    }

    fn mock_http_once<F>(response: serde_json::Value, check: F) -> (u16, std::thread::JoinHandle<()>)
    where
        F: FnOnce(&str) + Send + 'static,
    {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = sock.read(&mut buf).unwrap();
                if n == 0 { break; }
                raw.extend_from_slice(&buf[..n]);
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]);
                    let need = head.lines().find_map(|l| l.split_once(':').and_then(|(k, v)| k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten())).unwrap_or(0);
                    if raw.len() >= end + 4 + need { break; }
                }
            }
            check(&String::from_utf8_lossy(&raw));
            let body = response.to_string();
            write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        (port, handle)
    }

    #[test]
    fn model_listing_and_native_protocol_adapters_are_validated() {
        let recipe_text = "{\"title\":\"原生星海\",\"description\":\"测试构图\",\"palette\":[\"#050A18\",\"#168CFF\",\"#00DFA0\",\"#D6F4FF\"],\"motion\":\"flow\",\"motif\":\"aurora\",\"speed\":1.0,\"intensity\":0.8}";
        // OpenAI 兼容列表：GET /models，返回 data[].id
        let (port, h) = mock_http_once(serde_json::json!({"data":[{"id":"z-model"},{"id":"a-model"},{"id":"a-model"}]}), |req| {
            assert!(req.starts_with("GET /v1/models HTTP/1.1"));
            assert!(req.to_ascii_lowercase().contains("authorization:") && req.contains("test-key"));
        });
        let cfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1"), model: "a-model".into(), protocol: AiProtocol::OpenAi };
        assert_eq!(fetch_models(&cfg).unwrap(), vec!["a-model", "z-model"]);
        h.join().unwrap();
        // Anthropic：模型列表用 data[].id，原生对话解析 content[].text。
        let (port, h) = mock_http_once(serde_json::json!({"data":[{"id":"claude-test"}]}), |req| {
            assert!(req.starts_with("GET /v1/models?limit=100 HTTP/1.1"));
            let low = req.to_ascii_lowercase();
            assert!(low.contains("x-api-key:") && low.contains("test-key") && low.contains("anthropic-version:"));
        });
        let acfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1"), model: "claude-test".into(), protocol: AiProtocol::Anthropic };
        assert_eq!(fetch_models(&acfg).unwrap(), vec!["claude-test"]);
        h.join().unwrap();
        let (port, h) = mock_http_once(serde_json::json!({"content":[{"type":"text","text":recipe_text}]}), |req| {
            assert!(req.starts_with("POST /v1/messages HTTP/1.1"));
            assert!(req.contains("\"system\"") && req.contains("\"max_tokens\":4096") && req.contains("lighting art director"));
        });
        let acfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1"), model: "claude-test".into(), protocol: AiProtocol::Anthropic };
        let model = Model::load();
        let out = generate_with_ai("极光", CreativeMode::Animation, 3, &model, &acfg).unwrap();
        assert_eq!(out.title, "原生星海");
        h.join().unwrap();
        // Gemini：原生模型过滤 supportedGenerationMethods，名称去掉 models/ 前缀；对话解析 candidates[].parts[].text。
        let (port, h) = mock_http_once(serde_json::json!({"models":[{"name":"models/gemini-pro","supportedGenerationMethods":["generateContent"]},{"name":"models/text-embedding","supportedGenerationMethods":["embedContent"]}]}), |req| {
            assert!(req.starts_with("GET /v1beta/models?pageSize=200 HTTP/1.1"));
            let low = req.to_ascii_lowercase();
            assert!(low.contains("x-goog-api-key:") && low.contains("test-key"));
        });
        let gcfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1beta"), model: "gemini-pro".into(), protocol: AiProtocol::Gemini };
        assert_eq!(fetch_models(&gcfg).unwrap(), vec!["gemini-pro"]);
        h.join().unwrap();
        let (port, h) = mock_http_once(serde_json::json!({"candidates":[{"content":{"parts":[{"text":recipe_text}]}}]}), |req| {
            assert!(req.starts_with("POST /v1beta/models/gemini-pro:generateContent HTTP/1.1"));
            assert!(req.contains("system_instruction") && req.contains("responseMimeType"));
        });
        let gcfg = AiConfig { api_key: "test-key".into(), base_url: format!("http://127.0.0.1:{port}/v1beta"), model: "models/gemini-pro".into(), protocol: AiProtocol::Gemini };
        let out = generate_with_ai("极光", CreativeMode::Animation, 3, &model, &gcfg).unwrap();
        assert_eq!(out.title, "原生星海");
        h.join().unwrap();
    }

    #[test]
    fn saved_key_is_dpapi_protected_and_roundtrips() {
        let sample_value = format!("unit-{}-{}-秘密", 75, "fixture");
        let cipher = protect_secret(&sample_value).unwrap();
        assert!(!cipher.contains(&sample_value));
        assert_ne!(cipher, sample_value);
        assert_eq!(unprotect_secret(&cipher).unwrap(), sample_value);
        assert!(unprotect_secret("not-a-dpapi-blob").is_err());
    }

    #[test]
    fn magpie_preset_targets_local_openai_compatible_gateway_without_key() {
        let p = provider_preset("magpie");
        assert_eq!(p.id, "magpie");
        assert_eq!(p.protocol, AiProtocol::OpenAi);
        assert_eq!(p.base_url, "http://127.0.0.1:3425/v1");
        assert!(p.key_optional);
        assert!(p.default_model.starts_with("auto/"));
        let cfg = AiConfig { api_key: String::new(), base_url: p.base_url.into(), model: p.default_model.into(), protocol: p.protocol };
        assert_eq!(cfg.endpoint().unwrap(), "http://127.0.0.1:3425/v1/chat/completions");
        assert_eq!(cfg.models_endpoint().unwrap(), "http://127.0.0.1:3425/v1/models");
    }
}
