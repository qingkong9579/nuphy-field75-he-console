#![cfg_attr(all(windows, not(debug_assertions), not(test)), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod audio;
mod color_picker;
mod creative;
mod engine;
mod games;
mod game_audio;
mod foreground;
mod media;
mod mhub;
mod model;
mod onnx_infer;
mod preset_preview;
mod screen;
mod updater;
mod vision;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    canvas, deferred, div, img, point, px, relative, rgb, size, Bounds, Context, Div, DragMoveEvent, Empty,
    Entity, Focusable, FontWeight, Image, ImageFormat, InteractiveElement, KeyDownEvent, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Subscription, Task, TitlebarOptions, Window, WindowBounds,
    WindowControlArea, WindowOptions,
};
use gpui_kit::base::input::{Input, InputEvent as TextInputEvent, InputState};
use serde::{Deserialize, Serialize};

use audio::{AudioDevice, AudioMode, AudioSource};
use color_picker::{hex_code, hsv_to_rgb, parse_channel, parse_hex, rgb_to_hsv};
use engine::{
    effect_is_animated, effect_meta, is_audio, uses_gradient, uses_single_color, uses_speed,
    EffectKind, FrameSnapshot, Hub, LightState, TransportMode, EFFECTS,
};
use games::GameSource;
use model::Model;

const INK: u32 = 0x1c1c1a;
const INK_SOFT: u32 = 0x4e4c46;
const MUTED: u32 = 0x6f6d66;
const FAINT: u32 = 0x9c9a92;
const LINE: u32 = 0xcbc7be;
const LINE2: u32 = 0xdedad2;
const PAPER: u32 = 0xe7e4de;
const PANEL: u32 = 0xf7f5f0;
const CARD: u32 = 0xfbfaf7;
const MINT: u32 = 0x00a984;
const MINT_BRIGHT: u32 = 0x00deb0;
const CORAL: u32 = 0xc43a1e;
const CHROME: u32 = 0xe2dfd7;

/// 自绘标题栏高度；右侧三个系统按钮按 Windows 自己的尺寸（46×32）等比放大到整栏高。
const TITLEBAR_HEIGHT: f32 = 44.;
const CAPTION_BUTTON_WIDTH: f32 = 46.;

const SWATCHES: [[u8; 3]; 16] = [
    [0x00, 0xde, 0xb0],
    [0xff, 0x42, 0x00],
    [0xff, 0xb0, 0x20],
    [0xff, 0xd6, 0x0a],
    [0x30, 0xd1, 0x58],
    [0x00, 0xc2, 0xff],
    [0x5b, 0x6c, 0xff],
    [0xff, 0x2d, 0x95],
    [0xff, 0xff, 0xff],
    [0x1d, 0x1d, 0x1f],
    [0x70, 0x70, 0x70],
    [0x00, 0xff, 0xa3],
    [0x0a, 0x84, 0xff],
    [0xbf, 0x5a, 0xfa],
    [0xff, 0x37, 0x5f],
    [0x8e, 0x8e, 0x93],
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    From,
    To,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Param {
    Brightness,
    Speed,
    Rate,
    Angle,
    Sensitivity,
    BeatSens,
    Direction,
    Scale,
    Saturation,
    ExpansionRange,
    ExpansionSpeed,
    RadiusScale,
    PetalCount,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PickerKind {
    Input,
    Output,
}

#[derive(Clone, Serialize, Deserialize)]
struct Scene {
    name: String,
    effect: EffectKind,
    color: [u8; 3],
    from: [u8; 3],
    to: [u8; 3],
    angle: f32,
    speed: f32,
    brightness: u8,
    #[serde(default = "default_one")]
    sensitivity: f32,
    #[serde(default = "default_one")]
    beat_sens: f32,
    #[serde(default)]
    direction: u8,
    #[serde(default = "default_expansion_range")]
    expansion_range: f32,
    #[serde(default = "default_one")]
    expansion_speed: f32,
    #[serde(default = "default_one")]
    radius_scale: f32,
    #[serde(default = "default_petal_count")]
    petal_count: f32,
    #[serde(default = "default_palette")]
    palette: [[u8; 3]; 4],
    #[serde(default = "default_one")]
    scale: f32,
    #[serde(default = "default_one")]
    saturation: f32,
    /// 帧率上限（20–60）。旧 scenes.json 没这个字段时按默认 40 读入。
    #[serde(default = "default_rate")]
    rate: u32,
    /// 手绘的 88 个逐灯颜色（仅手绘场景写入）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custom: Option<Vec<[u8; 3]>>,
    /// 图片 / GIF 的本地路径；载入场景时尝试重新读取素材。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_path: Option<String>,
    /// 音频场景的采集源（麦克风 / 系统声音）；载入时恢复并尝试重新采集。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audio_source: Option<AudioMode>,
    /// 从迈从公开云端导入时记录的预设 ID。同名预设很多，用它区分“更新同一条”与“另存一条”；
    /// 旧 scenes.json 没有这个字段时按 None 读入。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cloud_id: Option<u64>,
    /// 前台自动切换绑定的小写 exe 文件名（例如 code.exe）；空表示不参与自动切换。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    auto_apps: Vec<String>,
}

fn default_one() -> f32 {
    1.0
}

fn default_rate() -> u32 {
    40
}

fn default_expansion_range() -> f32 {
    0.92
}

fn default_petal_count() -> f32 {
    8.0
}

/// 中心扩散的 4 色调色板（Hive 原色：红 / 紫 / 黄 / 绿，按半径循环）。
fn default_palette() -> [[u8; 3]; 4] {
    [
        [0xff, 0x00, 0x00],
        [0xbe, 0x00, 0xff],
        [0xff, 0xf5, 0x00],
        [0x00, 0xff, 0x46],
    ]
}

/// 音频律动的 Hive 原色（起点 → 终点；切换效果且用户没改过颜色时套用），与 12 月 18 日的版本一致：
/// 律动频谱 红→蓝（沿 x 渐变，各频段的颜色随音乐起伏亮起）、烟花 橙→白（中心高光纯白）、
/// 星芒 蓝↔红（花瓣旋转时颜色来回扫）；中心扩散用 4 色调色板（`LightState::palette`）。
/// 新三风格：三频灯砖 橙红→亮蓝、双束追光 冷蓝→暖金、霓虹像素 青绿→霓虹紫。
fn audio_default_colors(kind: EffectKind) -> Option<([u8; 3], [u8; 3])> {
    match kind {
        EffectKind::RhythmSpectrum => Some(([0xff, 0x00, 0x00], [0x00, 0x00, 0xff])),
        EffectKind::FireworkBurst => Some(([0xff, 0x5a, 0x1f], [0xff, 0xff, 0xff])),
        EffectKind::StarlightPulse => Some(([0x19, 0x41, 0xff], [0xff, 0x14, 0x5f])),
        EffectKind::BassTiles => Some(([0xff, 0x4d, 0x1f], [0x18, 0xc8, 0xff])),
        EffectKind::Spotlights => Some(([0x4f, 0x7d, 0xff], [0xff, 0xd1, 0x5c])),
        EffectKind::NeonMatrix => Some(([0x00, 0xe5, 0xb8], [0xff, 0x2b, 0xd6])),
        EffectKind::HeartPulse => Some(([0xff, 0x24, 0x59], [0xff, 0x9a, 0xd2])),
        EffectKind::ConcentricRipple => Some(([0x18, 0xd9, 0xff], [0x7c, 0x5c, 0xff])),
        EffectKind::SoundWings => Some(([0x00, 0xf5, 0xc8], [0xff, 0x4f, 0xd8])),
        EffectKind::LightningBolt => Some(([0xff, 0xf2, 0x4f], [0x7a, 0x5c, 0xff])),
        EffectKind::LaserBeams => Some(([0xff, 0x2d, 0x55], [0x2d, 0xe6, 0xff])),
        EffectKind::NeonCity => Some(([0x1e, 0x90, 0xff], [0xff, 0x3d, 0xbe])),
        EffectKind::RhythmRunway => Some(([0xff, 0xb0, 0x00], [0xff, 0x2b, 0xd6])),
        EffectKind::LiquidMetal => Some(([0x3b, 0x8c, 0xff], [0xb3, 0x66, 0xff])),
        _ => None,
    }
}

/// 第十一/十二轮（12-20 ~ 12-23）短暂用过的「极光锚色」：已撤掉。这里只用于识别当时存下的
/// 未改动默认色 / 旧场景，把它们自动换回上面的 Hive 原色，避免键盘继续停在偏蓝绿的配色上。
const RETIRED_AUDIO_COLORS: [(EffectKind, [u8; 3], [u8; 3]); 3] = [
    (EffectKind::RhythmSpectrum, [0x00, 0xe5, 0xff], [0xff, 0x2b, 0xd6]),
    (EffectKind::FireworkBurst, [0xff, 0x4d, 0x6d], [0xff, 0xd8, 0x4d]),
    (EffectKind::StarlightPulse, [0x3e, 0xe8, 0xff], [0xa8, 0x55, 0xf7]),
];

/// 已撤掉的极光 4 色调色板（仅用于把当时存的场景换回 Hive 调色板）。
const RETIRED_PALETTE: [[u8; 3]; 4] = [
    [0x00, 0xe5, 0xff],
    [0x7c, 0x5c, 0xff],
    [0xff, 0x4f, 0xa3],
    [0xff, 0xd8, 0x4d],
];

/// 默认渐变配色（`LightState::default` 的 from/to）。
const DEFAULT_GRADIENT_PAIR: ([u8; 3], [u8; 3]) = ([0x00, 0xd4, 0xff], [0xff, 0x2d, 0x95]);

fn is_audio_default_pair(from: [u8; 3], to: [u8; 3]) -> bool {
    EFFECTS
        .iter()
        .any(|m| is_audio(m.kind) && audio_default_colors(m.kind) == Some((from, to)))
        || RETIRED_AUDIO_COLORS.iter().any(|(_, f, t)| (*f, *t) == (from, to))
}

fn is_untouched_color_pair(from: [u8; 3], to: [u8; 3]) -> bool {
    (from, to) == DEFAULT_GRADIENT_PAIR || is_audio_default_pair(from, to)
}

/// 一级分区（参考 Hive 灯效页的分区：灯效 / 音乐律动 / 光影同步）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Effects,
    Music,
    Sync,
    Cloud,
    About,
    Create,
}

impl Page {
    const ALL: [Page; 6] = [Page::Effects, Page::Music, Page::Sync, Page::Cloud, Page::Create, Page::About];
    fn num(self) -> &'static str {
        match self {
            Page::Effects => "01",
            Page::Music => "02",
            Page::Sync => "03",
            Page::Cloud => "04",
            Page::Create => "05",
            Page::About => "06",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Page::Effects => "灯效",
            Page::Music => "音乐律动",
            Page::Sync => "光影同步",
            Page::Cloud => "云端社区",
            Page::About => "关于",
            Page::Create => "灵感工坊",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Page::Effects => "LIGHTING",
            Page::Music => "MUSIC",
            Page::Sync => "SYNC",
            Page::Cloud => "CLOUD",
            Page::About => "ABOUT",
            Page::Create => "CREATE",
        }
    }
}

/// 光影同步分区下的两个模式（Hive：电影模式 / 游戏模式）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SyncMode {
    Screen,
    Game,
}

/// 游戏模式里「选择游戏」的选项。
/// VALORANT（无畏契约）已屏蔽（2026-12-18 用户要求：不好用）：不再有该页签，也不自动开启对应视觉识别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GameTab {
    Cs2,
    Dota2,
    Osu,
    DeltaForce,
    Custom,
}

/// 游戏页签顺序（3 列换行：CS2 / Dota2 / osu! · 三角洲行动 / 通用）。
const GAME_TABS: [GameTab; 5] =
    [GameTab::Cs2, GameTab::Dota2, GameTab::Osu, GameTab::DeltaForce, GameTab::Custom];

impl GameTab {
    fn key(self) -> &'static str {
        match self {
            GameTab::Cs2 => "cs2",
            GameTab::Dota2 => "dota2",
            GameTab::Osu => "osu",
            GameTab::DeltaForce => "deltaforce",
            GameTab::Custom => "custom",
        }
    }
    fn title(self) -> &'static str {
        match self {
            GameTab::Cs2 => "CS2",
            GameTab::Dota2 => "Dota2",
            GameTab::Osu => "osu!",
            GameTab::DeltaForce => "三角洲行动",
            GameTab::Custom => "通用",
        }
    }
}

/// 页签 → 真正的数据来源（交给后台线程按它启用 / 停用 GSI、tosu、视觉识别）。
fn game_source_for(tab: GameTab) -> GameSource {
    match tab {
        GameTab::Cs2 => GameSource::Cs2,
        GameTab::Dota2 => GameSource::Dota2,
        GameTab::Osu => GameSource::Osu,
        GameTab::DeltaForce => GameSource::DeltaForce,
        GameTab::Custom => GameSource::Custom,
    }
}

fn game_tab_from_env() -> GameTab {
    match std::env::var("FIELD75_GAME_TAB").ok().as_deref() {
        Some("dota2") => GameTab::Dota2,
        Some("osu") => GameTab::Osu,
        Some("deltaforce") => GameTab::DeltaForce,
        Some("custom") => GameTab::Custom,
        // `valorant` 已屏蔽：不认识的取值一律回落到 CS2。
        _ => GameTab::Cs2,
    }
}

/// 滑块拖动时挂在指针上的空视图（照 gpui-base Slider 的写法，拖动期间不画预览）。
#[derive(Clone)]
struct SliderDrag {
    param: Param,
}

impl Render for SliderDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ColorChannel {
    H,
    S,
    V,
    R,
    G,
    B,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ColorModel {
    Hsv,
    Rgb,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ColorField {
    Hex,
    R,
    G,
    B,
}

/// 任意取色滑条拖动时的空预览（与 Param 的 SliderDrag 同一模式）。
#[derive(Clone)]
struct ColorSliderDrag {
    channel: ColorChannel,
}

impl Render for ColorSliderDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// 右侧面板的任意 HSV / HEX / RGB 取色器状态。
/// `hsv` 是拖动滑条时的连续主状态（灰色时仍保留色相）；`rgb` 是对外写入的 8-bit 色值。
struct ColorPickerUi {
    open: bool,
    model: ColorModel,
    hsv: [f32; 3],
    rgb: [u8; 3],
    error: Option<&'static str>,
    hex_input: Entity<InputState>,
    r_input: Entity<InputState>,
    g_input: Entity<InputState>,
    b_input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

struct CloudReply {
    seq: u64,
    append: bool,
    page: u32,
    result: Result<mhub::CloudFeed, String>,
}

struct CloudUi {
    model: usize,
    kind: mhub::CloudKind,
    cards: Vec<mhub::CloudCard>,
    total: u64,
    page: u32,
    loading: bool,
    loading_more: bool,
    attempted: bool,
    exhausted: bool,
    cancel: Option<Arc<AtomicBool>>,
    error: Option<String>,
    loaded_at: Option<Instant>,
    req: u64,
    rx: Option<Receiver<CloudReply>>,
    preview_id: Option<u64>,
    scroll: ScrollHandle,
    /// 已提交给云端接口的关键词（去首尾空白；空串 = 不过滤）。
    keyword: String,
    pending_keyword: Option<String>,
    search_deadline: Option<Instant>,
    favorites: Vec<mhub::CloudFavorite>,
    favorites_path: PathBuf,
    favorites_only: bool,
    /// GIF 缩略预览的时间基准；切换列表 / 刷新时归零，让新卡片从首帧开始。
    thumb_epoch: Instant,
    /// 缩略动效时钟已发出多少次有效刷新（仅诊断 / 回归用，不存盘）。
    thumb_ticks: u64,
}

impl CloudUi {
    fn new(scene_path: &Path) -> Self {
        let model = std::env::var("FIELD75_CLOUD_MODEL")
            .ok()
            .and_then(|v| {
                let v = v.trim();
                mhub::CLOUD_MODELS
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(v))
                    .or_else(|| v.parse::<usize>().ok().filter(|i| *i < mhub::CLOUD_MODELS.len()))
            })
            .unwrap_or(0);
        let kind = if std::env::var("FIELD75_CLOUD_KIND").ok().as_deref() == Some("gif") {
            mhub::CloudKind::Gif
        } else {
            mhub::CloudKind::Still
        };
        let favorites_path = scene_path.with_file_name("mhub-favorites.json");
        let favorites: Vec<mhub::CloudFavorite> = std::fs::read_to_string(&favorites_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            model,
            kind,
            cards: Vec::new(),
            total: 0,
            page: 0,
            loading: false,
            loading_more: false,
            attempted: false,
            exhausted: false,
            cancel: None,
            error: None,
            loaded_at: None,
            req: 0,
            rx: None,
            preview_id: None,
            scroll: ScrollHandle::new(),
            keyword: String::new(),
            pending_keyword: None,
            search_deadline: None,
            favorites,
            favorites_path,
            favorites_only: false,
            thumb_epoch: Instant::now(),
            thumb_ticks: 0,
        }
    }
}

enum AboutEvent {
    Checked {
        seq: u64,
        result: Result<updater::ReleaseCheck, String>,
    },
    Progress {
        seq: u64,
        got: u64,
        total: u64,
    },
    Downloaded {
        seq: u64,
        result: Result<(PathBuf, String, u64), String>,
    },
}

enum UpdateUiState {
    Idle,
    Checking,
    UpToDate {
        release: updater::ReleaseInfo,
    },
    Available {
        release: updater::ReleaseInfo,
    },
    Downloading {
        release: updater::ReleaseInfo,
        got: u64,
        total: u64,
    },
    Ready {
        release: updater::ReleaseInfo,
        staged: PathBuf,
        bytes: u64,
    },
    Installing {
        release: updater::ReleaseInfo,
    },
    Error {
        message: String,
    },
}

struct AboutUi {
    state: UpdateUiState,
    rx: Option<Receiver<AboutEvent>>,
    seq: u64,
    attempted: bool,
    /// 失败后保留最近一次可下载的 Release，允许直接重试下载。
    last_release: Option<updater::ReleaseInfo>,
}

impl AboutUi {
    fn new() -> Self {
        Self {
            state: UpdateUiState::Idle,
            rx: None,
            seq: 0,
            attempted: false,
            last_release: None,
        }
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateUiState::Checking | UpdateUiState::Downloading { .. }
        )
    }

    fn status_label(&self) -> &'static str {
        match self.state {
            UpdateUiState::Idle => "待检查",
            UpdateUiState::Checking => "检查中",
            UpdateUiState::UpToDate { .. } => "已是最新",
            UpdateUiState::Available { .. } => "有新版本",
            UpdateUiState::Downloading { .. } => "下载中",
            UpdateUiState::Ready { .. } => "等待重启",
            UpdateUiState::Installing { .. } => "正在切换",
            UpdateUiState::Error { .. } => "需要重试",
        }
    }
}

/// 灵感工坊：文字生成、云端种子变奏、按音乐质感选方案。慢操作在后台线程跑。
struct CreativeUi {
    mode: creative::CreativeMode,
    seed: u64,
    output: Option<creative::GeneratedPreset>,
    notice: Option<String>,
    rx: Option<Receiver<(u64, creative::GeneratedPreset, Option<String>)>>,
    seq: u64,
    /// 音乐推荐的 150 帧稳定滑窗；按约 30 Hz 采样，不随 60fps 重绘重复灌入。
    advisor: creative::AudioAdvisor,
    advisor_last_sample: Option<Instant>,
}
impl CreativeUi {
    fn new() -> Self {
        Self {
            mode: creative::CreativeMode::Static,
            seed: 0x51f7_0200,
            output: None,
            notice: None,
            rx: None,
            seq: 0,
            advisor: creative::AudioAdvisor::new(),
            advisor_last_sample: None,
        }
    }
    fn is_busy(&self) -> bool { self.rx.is_some() }
    fn observe_audio(&mut self, audio: &audio::AudioFrame) {
        if !audio.active || !audio.music_active {
            self.advisor.reset();
            self.advisor_last_sample = None;
            return;
        }
        let now = Instant::now();
        if self.advisor_last_sample.is_some_and(|last| now.duration_since(last) < Duration::from_millis(32)) {
            return;
        }
        self.advisor_last_sample = Some(now);
        self.advisor.observe(audio);
    }
}

/// 界面管理的 AI 服务配置：非秘密字段在 ai-settings.json，API Key 用当前 Windows 用户 DPAPI 加密。
struct AiUi {
    provider: String,
    protocol: creative::AiProtocol,
    base_url: String,
    model: String,
    models: Vec<String>,
    models_open: bool,
    /// 仅在进程内存 / DPAPI 密文中存在，不参与序列化。
    api_key: String,
    key_provider: String,
    saved: bool,
    using_env: bool,
    /// 当前真正生效的 AI 配置：仅来自已保存设置或环境变量，草稿输入不会进入这里。
    effective: Option<creative::AiConfig>,
    effective_provider: String,
    expanded: bool,
    notice: Option<String>,
    notice_error: bool,
    rx: Option<Receiver<(u64, Result<Vec<String>, String>)>>,
    seq: u64,
    settings_path: PathBuf,
    key_path: PathBuf,
}
impl AiUi {
    fn load(settings_path: PathBuf, key_path: PathBuf) -> Self {
        let mut ui = Self {
            provider: "deepseek".into(), protocol: creative::AiProtocol::OpenAi,
            base_url: "https://api.deepseek.com/v1".into(), model: "deepseek-chat".into(),
            models: Vec::new(), models_open: false, api_key: String::new(), key_provider: String::new(), saved: false, using_env: false,
            effective: None, effective_provider: String::new(), expanded: false,
            notice: None, notice_error: false, rx: None, seq: 0, settings_path, key_path,
        };
        if let Ok(raw) = std::fs::read_to_string(&ui.settings_path) {
            if let Ok(stored) = serde_json::from_str::<creative::AiStoredSettings>(&raw) {
                if let Some(preset) = creative::AI_PROVIDERS.iter().find(|p| p.id == stored.provider) {
                    ui.provider = stored.provider;
                    ui.protocol = stored.protocol;
                    ui.base_url = if stored.base_url.trim().is_empty() { preset.base_url.into() } else { stored.base_url };
                    ui.model = stored.model;
                    ui.models = stored.models;
                    ui.saved = true;
                }
            }
        }
        if ui.saved {
            if let Ok(cipher) = std::fs::read_to_string(&ui.key_path) {
                match creative::unprotect_secret(cipher.trim()) {
                    Ok(key) => { ui.api_key = key; ui.key_provider = ui.provider.clone(); }
                    Err(e) => { ui.notice = Some(format!("已保存的密钥无法解密（换机或用户变化）：{e}；请重新输入")); ui.notice_error = true; }
                }
            }
            let preset = creative::provider_preset(&ui.provider);
            if ui.api_key.is_empty() && !preset.key_optional {
                ui.saved = false;
                if creative::AiConfig::from_env().is_none() {
                    ui.notice = Some("已保存的 AI 配置缺少密钥（可能换机 / 换了 Windows 用户），请重新输入 API Key".into());
                    ui.notice_error = true;
                }
            } else {
                let cfg = creative::AiConfig {
                    api_key: ui.api_key.clone(),
                    base_url: ui.base_url.clone(),
                    model: ui.model.clone(),
                    protocol: ui.protocol,
                };
                match cfg.validate_base() {
                    Ok(()) => {
                        ui.effective_provider = ui.provider.clone();
                        ui.effective = Some(cfg);
                    }
                    Err(e) => {
                        ui.saved = false;
                        ui.notice = Some(format!("已保存的 AI 配置无效：{e}；请检查 Base URL 后重新保存"));
                        ui.notice_error = true;
                    }
                }
            }
        }
        // 没有界面保存配置时，兼容原环境变量方式。
        if !ui.saved {
            if let Ok(id) = std::env::var("FIELD75_AI_PROVIDER") {
                if let Some(p) = creative::AI_PROVIDERS.iter().find(|p| p.id == id.trim()) {
                    ui.provider = p.id.into();
                    ui.protocol = p.protocol;
                    ui.base_url = p.base_url.into();
                    ui.model = p.default_model.into();
                }
            }
            if let Some(env) = creative::AiConfig::from_env() {
                ui.provider = "custom".into();
                ui.protocol = env.protocol;
                ui.base_url = env.base_url.clone();
                ui.model = env.model.clone();
                ui.expanded = false;
                match env.validate_base() {
                    Ok(()) => {
                        ui.effective = Some(env);
                        ui.effective_provider = "custom".into();
                        ui.using_env = true;
                        ui.notice = None;
                        ui.notice_error = false;
                    }
                    Err(e) => {
                        ui.notice = Some(format!("环境变量 AI 配置无效：{e}"));
                        ui.notice_error = true;
                    }
                }
            }
        }
        ui
    }
    fn is_busy(&self) -> bool { self.rx.is_some() }
    fn effective(&self) -> Option<&creative::AiConfig> { self.effective.as_ref() }
}

/// 自动切场景前的现场快照；离开绑定应用且用户没有手动改灯时恢复。
struct AutoRestoreSnapshot {
    state: LightState,
    page: Page,
    sync_mode: SyncMode,
    media_path: Option<PathBuf>,
    last_media_error: Option<String>,
    desired_audio: Option<AudioMode>,
    last_custom: EffectKind,
    last_music: EffectKind,
    last_base: EffectKind,
    audio_was_active: bool,
}

struct AutoUi {
    enabled: bool,
    task: Option<Task<()>>,
    /// 最近一次已处理的稳定前台应用（来自 foreground 监视线程）。
    active_app: String,
    /// 当前由自动切换套用的场景名；用于状态显示。
    applied_name: Option<String>,
    /// 自动套用后灯效设置的指纹；若当前指纹变化，视为用户手动覆盖，离开时不恢复。
    applied_sig: u64,
    restore: Option<AutoRestoreSnapshot>,
    /// 用户在“最近前台应用”里选中的绑定目标；空 = 使用最近一个。
    bind_target: String,
}

impl AutoUi {
    fn new() -> Self {
        Self {
            enabled: false,
            task: None,
            active_app: String::new(),
            applied_name: None,
            applied_sig: 0,
            restore: None,
            bind_target: String::new(),
        }
    }
}

struct Field75App {
    hub: Arc<Hub>,
    model: Model,
    scenes: Vec<Scene>,
    scene_path: PathBuf,
    endpoint: Endpoint,
    /// 中心扩散 4 色板当前选中的槽位（0..3）。
    palette_slot: usize,
    /// 用户想要使用的音频来源：停止输出 / 离开音频效果只暂停采集，这个意图保留；
    /// 只有点「停」才清空。重新开始输出或切回音频效果时按它自动恢复。
    desired_audio: Option<AudioMode>,
    audio_input: Option<String>,
    audio_output: Option<String>,
    audio_inputs: Vec<AudioDevice>,
    audio_outputs: Vec<AudioDevice>,
    open_picker: Option<PickerKind>,
    /// 右侧颜色区的任意 HSV / HEX / RGB 编辑器。
    color: ColorPickerUi,
    #[allow(dead_code)]
    started: Instant,
    toast: Option<(String, Instant)>,
    inspector_scroll: ScrollHandle,
    game_inspector_scroll: ScrollHandle,
    /// 当前图片 / GIF 素材的本地路径（场景用它重新加载素材）。
    media_path: Option<PathBuf>,
    /// 最近一次素材载入失败的原因（显示在图片 / GIF 卡片里，直到下次成功）。
    last_media_error: Option<String>,
    /// 当前一级分区与二级模式。
    page: Page,
    /// 迈从公开云端社区浏览器（第四页）。
    cloud: CloudUi,
    /// 关于 / 应用更新（第六页，固定在左侧菜单最下方）。
    about: AboutUi,
    /// 灵感工坊（第五页）：文字配方、云端衍生、音乐质感推荐。
    creative: CreativeUi,
    creative_prompt: Entity<InputState>,
    _creative_prompt_sub: Subscription,
    ai: AiUi,
    ai_key_input: Entity<InputState>,
    ai_base_input: Entity<InputState>,
    ai_model_input: Entity<InputState>,
    _ai_model_sub: Subscription,
    /// gpui-base 单行输入框（社区搜索）。
    cloud_search: Entity<InputState>,
    _cloud_search_sub: Subscription,
    /// 最近前台应用监视线程（后台常驻，只读 exe 名）。
    foreground: Arc<Mutex<foreground::ForegroundState>>,
    auto: AutoUi,
    sync_mode: SyncMode,
    game_tab: GameTab,
    /// 各分区上次选中的效果，切分区时恢复。
    last_custom: EffectKind,
    last_music: EffectKind,
    /// 进入「游戏联动」前正在生效的非屏幕灯效（作为叠层的基础灯效）。
    last_base: EffectKind,
    #[allow(dead_code)]
    snapshot_done: bool,
    #[allow(dead_code)]
    snapshot_after: Duration,
    /// 上一次渲染时 LightState 的指纹：变化后短时间内保持逐帧重绘，等引擎线程把新帧画出来。
    ui_signature: u64,
    ui_grace_until: Instant,
    /// 云端 GIF 缩略动效的时钟：只负责到点叫醒 GPUI；没有可见动态卡片时降频空转。
    _cloud_thumb_task: Option<Task<()>>,
}

impl Field75App {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let demo = std::env::var("FIELD75_DEMO").ok().as_deref() == Some("1");
        let hub = Hub::new(demo);
        let game_tab = game_tab_from_env();
        hub.select_game_source(game_source_for(game_tab));
        let game_demo =
            std::env::var("FIELD75_GAME_DEMO").is_ok() || std::env::var("FIELD75_GAME_ENABLED").ok().as_deref() == Some("1");
        if game_demo {
            hub.set_game_enabled(true);
        }
        // `FIELD75_EFFECT=game` 直接打开「光影同步 → 游戏联动」页；`cloud` 直接打开云端社区页。
        let mut want_game_page = false;
        let mut want_cloud_page = std::env::var("FIELD75_CLOUD_PAGE").is_ok();
        let mut want_about_page = std::env::var("FIELD75_ABOUT_PAGE").is_ok();
        let mut want_create_page = std::env::var("FIELD75_CREATE_PAGE").is_ok();
        if let Ok(id) = std::env::var("FIELD75_EFFECT") {
            if id == "game" {
                want_game_page = true;
            } else if id == "cloud" {
                want_cloud_page = true;
            } else if id == "about" {
                want_about_page = true;
            } else if id == "create" {
                want_create_page = true;
            } else {
                let kind = match id.as_str() {
                    "solid" => EffectKind::Solid,
                    "paint" => EffectKind::Paint,
                    "wave" => EffectKind::Wave,
                    "breath" => EffectKind::Breath,
                    "rainbow" => EffectKind::Rainbow,
                    "ripple" => EffectKind::Ripple,
                    "sparkle" => EffectKind::Sparkle,
                    // 旧版三个音频效果名保留为别名，避免旧脚本失效
                    "bars" => EffectKind::RhythmSpectrum,
                    "spectrum" => EffectKind::RadialSpread,
                    "pulse" => EffectKind::StarlightPulse,
                    "rhythm_spectrum" => EffectKind::RhythmSpectrum,
                    "radial_spread" => EffectKind::RadialSpread,
                    "firework_burst" => EffectKind::FireworkBurst,
                    "starlight_pulse" => EffectKind::StarlightPulse,
                    "bass_tiles" => EffectKind::BassTiles,
                    "spotlights" => EffectKind::Spotlights,
                    "neon_matrix" => EffectKind::NeonMatrix,
                    "image" => EffectKind::Image,
                    "screen" => EffectKind::Screen,
                    _ => EffectKind::Gradient,
                };
                {
                    let mut st = hub.state.lock().unwrap();
                    st.effect = kind;
                    // 启动即选音频效果时同样套用 Hive 默认配色。
                    if let Some((from, to)) = audio_default_colors(kind) {
                        st.from = from;
                        st.to = to;
                    }
                }
            }
        }
        let model = Model::load();
        engine::spawn_engine(hub.clone(), model.clone());
        games::spawn(hub.clone());
        vision::spawn(hub.clone());
        if std::env::var("FIELD75_GAME_DEMO").is_ok() {
            // 调试：启动即放一个 6 秒的击杀叠层，方便截图 / 验证游戏灯效叠层。
            hub.push_game_event("headshot", "叠层测试 · 爆头击杀", games::color_for("headshot"), 6.0);
        }
        let mut init_media_path: Option<PathBuf> = None;
        if let Ok(raw) = std::env::var("FIELD75_MEDIA") {
            let path = std::path::PathBuf::from(raw.trim());
            match media::load_media(&path) {
                Ok(asset) => {
                    let name = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mut st = hub.state.lock().unwrap();
                    st.media = Some(Arc::new(asset));
                    st.media_name = name;
                    st.effect = EffectKind::Image;
                    drop(st);
                    init_media_path = Some(path);
                }
                Err(e) => eprintln!("[media] 载入 {} 失败：{e}", path.display()),
            }
        }
        if std::env::var("FIELD75_AUTOSTART").ok().as_deref() == Some("1") {
            hub.set_output_running(true);
        }
        // 调试：直接以展开状态启动设备下拉框，方便截图验证
        let open_picker = match std::env::var("FIELD75_OPEN_PICKER").ok().as_deref() {
            Some("input") => Some(PickerKind::Input),
            Some("output") => Some(PickerKind::Output),
            _ => None,
        };

        let scene_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("scenes.json")))
            .unwrap_or_else(|| PathBuf::from("scenes.json"));
        // 逐条反序列化：若旧文件里留有已移除的隐藏风格，只跳过那一条，不让整份场景库丢失。
        let scenes: Vec<Scene> = std::fs::read_to_string(&scene_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(&s).ok())
            .map(|items| {
                items
                    .into_iter()
                    .filter_map(|item| serde_json::from_value::<Scene>(item).ok())
                    .collect()
            })
            .unwrap_or_default();
        let init_effect = hub.state.lock().unwrap().effect;
        let (page, sync_mode) = if want_game_page {
            (Page::Sync, SyncMode::Game)
        } else if want_create_page {
            (Page::Create, SyncMode::Screen)
        } else if want_cloud_page {
            (Page::Cloud, SyncMode::Screen)
        } else if want_about_page {
            (Page::About, SyncMode::Screen)
        } else if init_effect == EffectKind::Screen {
            (Page::Sync, SyncMode::Screen)
        } else if is_audio(init_effect) {
            (Page::Music, SyncMode::Screen)
        } else {
            (Page::Effects, SyncMode::Screen)
        };
        let last_custom = if page == Page::Effects { init_effect } else { EffectKind::Gradient };
        let last_music = if page == Page::Music { init_effect } else { EffectKind::RhythmSpectrum };
        let last_base = if init_effect != EffectKind::Screen { init_effect } else { EffectKind::Gradient };

        let cloud = CloudUi::new(&scene_path);
        let cloud_search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索云端灯效标题…")
                .clean_on_escape()
        });
        let _cloud_search_sub = cx.subscribe(&cloud_search, |this, _, event: &TextInputEvent, cx| {
            match event {
                TextInputEvent::Change => {
                    let text = this.cloud_search.read(cx).value().to_string();
                    let composing = this.cloud_search.read(cx).is_composing();
                    this.cloud_on_search_change(text, composing);
                    cx.notify();
                }
                TextInputEvent::PressEnter { .. } => {
                    let text = this.cloud_search.read(cx).value().to_string();
                    this.cloud_apply_search(text);
                    cx.notify();
                }
                TextInputEvent::Blur => {
                    if this.cloud.pending_keyword.is_some() {
                        let text = this.cloud_search.read(cx).value().to_string();
                        this.cloud_apply_search(text);
                    }
                    cx.notify();
                }
                TextInputEvent::Focus => {}
            }
        });
        let creative_prompt = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如：深海荧光蓝到薄荷青，像极光流动，少量星点闪烁…")
                .clean_on_escape()
        });
        let _creative_prompt_sub = cx.subscribe(&creative_prompt, |this, _, event: &TextInputEvent, cx| {
            if matches!(event, TextInputEvent::PressEnter { .. }) {
                this.creative_generate(cx);
            }
            cx.notify();
        });
        let ai = AiUi::load(scene_path.with_file_name("ai-settings.json"), scene_path.with_file_name("ai-key.dpapi"));
        let ai_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("粘贴 API Key（保存后不回显）")
                .clean_on_escape()
        });
        let ai_base_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://api.example.com/v1").clean_on_escape()
        });
        ai_base_input.update(cx, |input, cx| input.set_value(ai.base_url.clone(), window, cx));
        let ai_model_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("模型名 / 输入关键词筛选")
        });
        ai_model_input.update(cx, |input, cx| input.set_value(ai.model.clone(), window, cx));
        let _ai_model_sub = cx.subscribe(&ai_model_input, |this, _, event: &TextInputEvent, cx| {
            match event {
                TextInputEvent::Change => {
                    this.ai.model = this.ai_model_input.read(cx).value().trim().to_string();
                    if !this.ai.models.is_empty() { this.ai.models_open = true; }
                    cx.notify();
                }
                TextInputEvent::Focus => {
                    if !this.ai.models.is_empty() { this.ai.models_open = true; cx.notify(); }
                }
                TextInputEvent::Blur => {
                    if this.ai.models_open { this.ai.models_open = false; cx.notify(); }
                }
                _ => {}
            }
        });
        let color_hex_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("#RRGGBB")
                .clean_on_escape()
        });
        let color_r_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0–255")
                .clean_on_escape()
        });
        let color_g_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0–255")
                .clean_on_escape()
        });
        let color_b_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0–255")
                .clean_on_escape()
        });
        let color_hex_sub = cx.subscribe_in(
            &color_hex_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Change => this.on_color_text_changed(ColorField::Hex, false, window, cx),
                TextInputEvent::PressEnter { .. } | TextInputEvent::Blur => {
                    this.on_color_text_changed(ColorField::Hex, true, window, cx)
                }
                _ => {}
            },
        );
        let color_r_sub = cx.subscribe_in(
            &color_r_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Change => this.on_color_text_changed(ColorField::R, false, window, cx),
                TextInputEvent::PressEnter { .. } | TextInputEvent::Blur => {
                    this.on_color_text_changed(ColorField::R, true, window, cx)
                }
                _ => {}
            },
        );
        let color_g_sub = cx.subscribe_in(
            &color_g_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Change => this.on_color_text_changed(ColorField::G, false, window, cx),
                TextInputEvent::PressEnter { .. } | TextInputEvent::Blur => {
                    this.on_color_text_changed(ColorField::G, true, window, cx)
                }
                _ => {}
            },
        );
        let color_b_sub = cx.subscribe_in(
            &color_b_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Change => this.on_color_text_changed(ColorField::B, false, window, cx),
                TextInputEvent::PressEnter { .. } | TextInputEvent::Blur => {
                    this.on_color_text_changed(ColorField::B, true, window, cx)
                }
                _ => {}
            },
        );
        let boot_color = {
            let st = hub.state();
            if st.effect == EffectKind::RadialSpread {
                st.palette[0]
            } else if uses_gradient(st.effect) {
                st.from
            } else {
                st.color
            }
        };
        let foreground = foreground::spawn();
        let mut app = Self {
            hub,
            model,
            scenes,
            scene_path,
            endpoint: Endpoint::From,
            palette_slot: 0,
            desired_audio: None,
            audio_input: None,
            audio_output: None,
            audio_inputs: audio::list_devices(true),
            audio_outputs: audio::list_devices(false),
            open_picker,
            color: ColorPickerUi {
                open: false,
                model: ColorModel::Hsv,
                hsv: rgb_to_hsv(boot_color),
                rgb: boot_color,
                error: None,
                hex_input: color_hex_input,
                r_input: color_r_input,
                g_input: color_g_input,
                b_input: color_b_input,
                _subs: vec![color_hex_sub, color_r_sub, color_g_sub, color_b_sub],
            },
            started: Instant::now(),
            toast: None,
            inspector_scroll: ScrollHandle::new(),
            game_inspector_scroll: ScrollHandle::new(),
            media_path: init_media_path,
            last_media_error: None,
            page,
            cloud,
            about: AboutUi::new(),
            creative: CreativeUi::new(),
            creative_prompt,
            _creative_prompt_sub,
            ai,
            ai_key_input,
            ai_base_input,
            ai_model_input,
            _ai_model_sub,
            cloud_search,
            _cloud_search_sub,
            foreground,
            auto: AutoUi::new(),
            sync_mode,
            game_tab,
            last_custom,
            last_music,
            last_base,
            snapshot_done: false,
            snapshot_after: Duration::from_millis(
                std::env::var("FIELD75_SNAPSHOT_AFTER_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1800),
            ),
            ui_signature: 0,
            ui_grace_until: Instant::now() + Duration::from_secs(2),
            _cloud_thumb_task: None,
        };
        // 诊断 / 截图：可预填描述，并可选择立即本地生成一次（不绕过正式按钮的本地生成路径）。
        if let Ok(prompt) = std::env::var("FIELD75_CREATE_PROMPT") {
            let mode = if std::env::var("FIELD75_CREATE_MODE").ok().as_deref() == Some("animation") {
                creative::CreativeMode::Animation
            } else {
                creative::CreativeMode::Static
            };
            app.creative.mode = mode;
            app.creative_prompt.update(cx, |input, cx| input.set_value(prompt.clone(), window, cx));
            if std::env::var("FIELD75_CREATE_GENERATE").ok().as_deref() == Some("1") {
                app.creative.seed = app.creative.seed.wrapping_add(1);
                app.creative.output = Some(creative::generate_local(&prompt, mode, app.creative.seed, &app.model));
                if std::env::var("FIELD75_CREATE_APPLY").ok().as_deref() == Some("1") {
                    app.creative_apply(cx);
                }
            }
        }
        if app.page == Page::Create && !app.cloud.attempted {
            app.cloud_request(true);
        }
        if std::env::var("FIELD75_AI_OPEN_SETTINGS").ok().as_deref() == Some("1") {
            app.ai.expanded = true;
            app.ai_fetch_models(cx);
        }
        // 仅用于云端 GIF 缩略轮播的轻量时钟：不像整页 60fps 重绘，约 8fps 更新小预览；
        // 不在云端页 / 非动态卡片时降为每 350ms 只检查一次，不触发重绘。
        app._cloud_thumb_task = Some(cx.spawn(async move |this, cx| loop {
            let active = this
                .update(cx, |this, _| this.cloud_thumbnails_active())
                .unwrap_or(false);
            cx.background_executor()
                .timer(Duration::from_millis(if active { 120 } else { 350 }))
                .await;
            if this
                .update(cx, |this, cx| {
                    if !this.cloud_thumbnails_active() {
                        return;
                    }
                    this.cloud.thumb_ticks = this.cloud.thumb_ticks.wrapping_add(1);
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        }));
        app.sync_color_picker_from_target(window, cx);
        if let Ok(value) = std::env::var("FIELD75_COLOR_PICKER") {
            app.color.open = true;
            if value.eq_ignore_ascii_case("rgb") {
                app.color.model = ColorModel::Rgb;
            }
            app.sync_color_picker_from_target(window, cx);
        }
        if page == Page::Cloud {
            app.cloud_request(true);
        }
        if page == Page::About {
            app.about_request_check(cx);
        }
        if std::env::var("FIELD75_AUTO_SWITCH").ok().as_deref() == Some("1") {
            app.auto_set_enabled(true, cx);
        }
        app
    }

    fn state(&self) -> LightState {
        self.hub.state()
    }

    /// 当前右侧正在编辑哪个色值：渐变取 From/To 端点，中心扩散取所选调色槽，
    /// 其余真正读取单色的效果（包括手绘画笔）取 `state.color`。
    fn picker_color_for_state(&self, state: &LightState) -> Option<[u8; 3]> {
        if state.effect == EffectKind::RadialSpread {
            Some(state.palette[self.palette_slot.min(3)])
        } else if uses_gradient(state.effect) {
            Some(match self.endpoint {
                Endpoint::From => state.from,
                Endpoint::To => state.to,
            })
        } else if uses_single_color(state.effect) {
            Some(state.color)
        } else {
            None
        }
    }

    /// 把取色器当前 RGB 写回上面确定的唯一目标；不改其它颜色槽或效果参数。
    fn write_picked_color_to_state(&self, rgb: [u8; 3]) {
        let mut st = self.hub.state.lock().unwrap();
        let slot = self.palette_slot.min(3);
        if st.effect == EffectKind::RadialSpread {
            st.palette[slot] = rgb;
        } else if uses_gradient(st.effect) {
            match self.endpoint {
                Endpoint::From => st.from = rgb,
                Endpoint::To => st.to = rgb,
            }
        } else if uses_single_color(st.effect) {
            st.color = rgb;
        }
    }

    fn write_color_fields(
        &mut self,
        rgb: [u8; 3],
        skip: Option<ColorField>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if skip != Some(ColorField::Hex) {
            let text = hex_code(rgb);
            self.color
                .hex_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if skip != Some(ColorField::R) {
            self.color
                .r_input
                .update(cx, |input, cx| input.set_value(rgb[0].to_string(), window, cx));
        }
        if skip != Some(ColorField::G) {
            self.color
                .g_input
                .update(cx, |input, cx| input.set_value(rgb[1].to_string(), window, cx));
        }
        if skip != Some(ColorField::B) {
            self.color
                .b_input
                .update(cx, |input, cx| input.set_value(rgb[2].to_string(), window, cx));
        }
    }

    /// 从当前目标色值反向初始化取色器（打开面板、点色板、切换端点/调色槽时）。
    fn sync_color_picker_from_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let color = {
            let st = self.hub.state.lock().unwrap();
            self.picker_color_for_state(&st)
        };
        if let Some(rgb) = color {
            self.color.rgb = rgb;
            self.color.hsv = rgb_to_hsv(rgb);
            self.color.error = None;
            self.write_color_fields(rgb, None, window, cx);
        }
    }

    /// 应用一次取色。`keep_hsv=true` 用于 HSV 滑条：灰色 / 黑色时保留用户拖出来的 H。
    fn apply_picked_color(
        &mut self,
        rgb: [u8; 3],
        keep_hsv: bool,
        skip: Option<ColorField>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !keep_hsv {
            self.color.hsv = rgb_to_hsv(rgb);
        }
        self.color.rgb = rgb;
        self.color.error = None;
        self.write_picked_color_to_state(rgb);
        self.write_color_fields(rgb, skip, window, cx);
        cx.notify();
    }

    /// 点击 / 拖动任意取色滑条（H 0–360°，其余百分比或十进制通道均映射到 0..1）。
    fn set_color_channel(
        &mut self,
        channel: ColorChannel,
        fraction: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let f = fraction.clamp(0.0, 1.0);
        match channel {
            ColorChannel::H | ColorChannel::S | ColorChannel::V => {
                match channel {
                    ColorChannel::H => self.color.hsv[0] = f * 360.0,
                    ColorChannel::S => self.color.hsv[1] = f,
                    ColorChannel::V => self.color.hsv[2] = f,
                    _ => {}
                }
                let rgb = hsv_to_rgb(self.color.hsv);
                self.apply_picked_color(rgb, true, None, window, cx);
            }
            ColorChannel::R | ColorChannel::G | ColorChannel::B => {
                let mut rgb = self.color.rgb;
                let idx = match channel {
                    ColorChannel::R => 0,
                    ColorChannel::G => 1,
                    _ => 2,
                };
                rgb[idx] = (f * 255.0).round() as u8;
                self.apply_picked_color(rgb, false, None, window, cx);
            }
        }
    }

    /// HEX 或十进制 RGB 输入变化。合法时即时生效；非法内容不写状态，提交时给提示。
    fn on_color_text_changed(
        &mut self,
        field: ColorField,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parsed = if field == ColorField::Hex {
            let value = self.color.hex_input.read(cx).value().to_string();
            parse_hex(&value)
        } else {
            let r_text = self.color.r_input.read(cx).value().to_string();
            let g_text = self.color.g_input.read(cx).value().to_string();
            let b_text = self.color.b_input.read(cx).value().to_string();
            match (
                parse_channel(&r_text),
                parse_channel(&g_text),
                parse_channel(&b_text),
            ) {
                (Some(r), Some(g), Some(b)) => Some([r, g, b]),
                _ => None,
            }
        };
        if let Some(rgb) = parsed {
            let skip = if commit { None } else { Some(field) };
            self.apply_picked_color(rgb, false, skip, window, cx);
        } else if commit {
            self.color.error = Some(if field == ColorField::Hex {
                "HEX 需 #RGB 或 #RRGGBB，例如 #3A7BD5"
            } else {
                "RGB 三个通道都需为 0–255 的十进制整数"
            });
            cx.notify();
        } else if self.color.error.take().is_some() {
            cx.notify();
        }
    }

    /// 按记住的采集源启动音频；已经用同一来源在采时不重复启动。
    fn start_desired_audio(&self) {
        let Some(mode) = self.desired_audio else { return };
        let audio = self.hub.audio.snapshot();
        let want = match mode {
            AudioMode::Mic => AudioSource::Mic,
            AudioMode::System => AudioSource::System,
        };
        if audio.active && audio.source == want {
            return;
        }
        let device = match mode {
            AudioMode::Mic => self.audio_input.clone(),
            AudioMode::System => self.audio_output.clone(),
        };
        self.hub.audio.start(mode, device);
    }

    /// 显式点「麦克风 / 系统声音」：记住来源并立即（重新）开始采集。
    fn select_audio_source(&mut self, mode: AudioMode) {
        self.desired_audio = Some(mode);
        self.open_picker = None;
        let device = match mode {
            AudioMode::Mic => self.audio_input.clone(),
            AudioMode::System => self.audio_output.clone(),
        };
        self.hub.audio.start(mode, device);
    }

    /// 显式点「停」：清掉来源记忆，之后切页 / 重新输出都不会偷偷再开麦。
    fn stop_audio_source(&mut self) {
        self.desired_audio = None;
        self.open_picker = None;
        self.hub.audio.stop();
    }

    /// 底栏「开始输出 / 交还键盘」与侧栏连接状态块共用：交还只暂停采集并记住来源，开始输出自动恢复。
    fn toggle_running(&mut self) {
        let want = !self.hub.is_output_running();
        let running = self.hub.set_output_running(want);
        if running {
            self.start_desired_audio();
        } else {
            self.hub.audio.stop();
        }
    }

    // ------------------------------------------------------------------
    // 前台应用自动切场景
    // ------------------------------------------------------------------

    fn auto_recent_snapshot(&self) -> foreground::ForegroundState {
        self.foreground
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    fn auto_set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.auto.enabled == enabled {
            return;
        }
        if !enabled {
            self.auto.enabled = false;
            self.auto.task = None;
            self.auto.active_app.clear();
            let restored = self.auto_leave(false);
            self.toast = Some((
                if restored {
                    "已关闭自动切换 · 已恢复原灯效".into()
                } else {
                    "已关闭自动切换".to_string()
                },
                Instant::now(),
            ));
            return;
        }
        self.auto.enabled = true;
        self.auto.active_app.clear();
        self.auto.applied_name = None;
        self.auto.applied_sig = 0;
        let current = self.auto_recent_snapshot().current;
        if !current.is_empty() {
            self.auto_commit_foreground(current);
        }
        if self.auto.applied_name.is_none() {
            self.toast = Some(("已开启自动切换 · 切到已绑定的应用即生效".into(), Instant::now()));
        }
        self.auto.task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let updated = this.update(cx, |this, cx| {
                    this.auto_tick();
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    fn auto_tick(&mut self) {
        if !self.auto.enabled {
            return;
        }
        let current = self.auto_recent_snapshot().current;
        if current != self.auto.active_app {
            self.auto_commit_foreground(current);
        }
    }

    fn auto_commit_foreground(&mut self, app: String) {
        if !self.auto.enabled {
            return;
        }
        self.auto.active_app = app.clone();
        let target = if app.is_empty() {
            None
        } else {
            self.scenes.iter().position(|s| {
                s.auto_apps
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&app))
            })
        };
        match target {
            Some(idx) => {
                let same_active = self.auto.restore.is_some()
                    && self.auto.applied_name.as_deref() == self.scenes.get(idx).map(|s| s.name.as_str())
                    && light_settings_signature(&self.state()) == self.auto.applied_sig;
                if !same_active {
                    self.auto_apply_scene(idx, &app);
                }
            }
            None => {
                self.auto_leave(true);
            }
        }
    }

    fn auto_apply_scene(&mut self, index: usize, app: &str) {
        let Some(scene) = self.scenes.get(index).cloned() else { return };
        if self.auto.restore.is_none() {
            let snap = AutoRestoreSnapshot {
                state: self.hub.state.lock().unwrap().clone(),
                page: self.page,
                sync_mode: self.sync_mode,
                media_path: self.media_path.clone(),
                last_media_error: self.last_media_error.clone(),
                desired_audio: self.desired_audio,
                last_custom: self.last_custom,
                last_music: self.last_music,
                last_base: self.last_base,
                audio_was_active: self.hub.audio.snapshot().active,
            };
            self.auto.restore = Some(snap);
        }
        self.apply_scene(index);
        self.auto.applied_name = Some(scene.name.clone());
        self.auto.applied_sig = light_settings_signature(&self.state());
        self.auto.active_app = app.to_string();
        self.toast = Some((
            format!(
                "前台 {} → 自动切换「{}」",
                truncate(app, 22),
                truncate(&scene.name, 14)
            ),
            Instant::now(),
        ));
    }

    /// 离开绑定应用时：只有当前灯效仍等于自动套用后的状态才恢复；手动改过就保留用户修改。
    /// 返回是否真的恢复了快照。
    fn auto_leave(&mut self, announce: bool) -> bool {
        let Some(snap) = self.auto.restore.take() else {
            self.auto.applied_name = None;
            self.auto.applied_sig = 0;
            return false;
        };
        let unchanged = light_settings_signature(&self.state()) == self.auto.applied_sig;
        self.auto.applied_name = None;
        self.auto.applied_sig = 0;
        if !unchanged {
            if announce {
                self.toast = Some(("前台已离开绑定应用 · 已保留手动修改".into(), Instant::now()));
            }
            return false;
        }
        let running = self.hub.state.lock().unwrap().running;
        let mut restored = snap.state.clone();
        restored.running = running;
        *self.hub.state.lock().unwrap() = restored;
        self.page = snap.page;
        self.sync_mode = snap.sync_mode;
        self.media_path = snap.media_path;
        self.last_media_error = snap.last_media_error;
        self.desired_audio = snap.desired_audio;
        self.last_custom = snap.last_custom;
        self.last_music = snap.last_music;
        self.last_base = snap.last_base;
        if is_audio(snap.state.effect) && snap.audio_was_active {
            self.start_desired_audio();
        } else {
            self.hub.audio.stop();
        }
        self.open_picker = None;
        if announce {
            self.toast = Some(("前台已离开绑定应用 · 已恢复自动切换前的灯效".into(), Instant::now()));
        }
        true
    }

    fn auto_reevaluate_current(&mut self) {
        if !self.auto.enabled {
            return;
        }
        let current = self.auto.active_app.clone();
        if !current.is_empty() {
            self.auto_commit_foreground(current);
        }
    }

    fn auto_binding_target(&self) -> String {
        let state = self.auto_recent_snapshot();
        if !self.auto.bind_target.is_empty()
            && state.recent.iter().any(|a| a == &self.auto.bind_target)
        {
            self.auto.bind_target.clone()
        } else {
            state.recent.first().cloned().unwrap_or_default()
        }
    }

    fn auto_bind_scene(&mut self, index: usize, app: &str) {
        let app = foreground::normalize_exe_name(app);
        if app.is_empty() {
            self.toast = Some(("还没有采集到外部前台应用：切到目标应用停留半秒再回来".into(), Instant::now()));
            return;
        }
        let mut candidate = self.scenes.clone();
        if candidate.get(index).is_some_and(|s| {
            s.auto_apps.iter().any(|a| a.eq_ignore_ascii_case(&app))
                && !candidate.iter().enumerate().any(|(i, s)| {
                    i != index && s.auto_apps.iter().any(|a| a.eq_ignore_ascii_case(&app))
                })
        }) {
            return;
        }
        for s in &mut candidate {
            s.auto_apps.retain(|a| !a.eq_ignore_ascii_case(&app));
        }
        let Some(scene) = candidate.get_mut(index) else { return };
        scene.auto_apps.push(app.clone());
        scene.auto_apps.sort();
        scene.auto_apps.dedup();
        let scene_name = scene.name.clone();
        if let Err(e) = self.write_scenes(&candidate) {
            self.toast = Some((format!("绑定失败：{e}"), Instant::now()));
            return;
        }
        self.scenes = candidate;
        self.toast = Some((
            format!("已绑定 {} →「{}」", truncate(&app, 22), truncate(&scene_name, 14)),
            Instant::now(),
        ));
        self.auto.bind_target = app;
        self.auto_reevaluate_current();
    }

    fn auto_unbind_scene(&mut self, index: usize, app: &str) {
        let mut candidate = self.scenes.clone();
        let Some(scene) = candidate.get_mut(index) else { return };
        let before = scene.auto_apps.len();
        scene.auto_apps.retain(|a| !a.eq_ignore_ascii_case(app));
        if scene.auto_apps.len() == before {
            return;
        }
        let scene_name = scene.name.clone();
        if let Err(e) = self.write_scenes(&candidate) {
            self.toast = Some((format!("解除绑定失败：{e}"), Instant::now()));
            return;
        }
        self.scenes = candidate;
        self.toast = Some((
            format!("已解除 {} 与「{}」的绑定", truncate(app, 20), truncate(&scene_name, 14)),
            Instant::now(),
        ));
        self.auto_reevaluate_current();
    }

    /// 所选设备失效时音频线程会回落到系统默认；发现实际设备与所选不一致就把选择清回「跟随系统默认」。
    fn reconcile_audio_selection(&mut self) {
        let frame = self.hub.audio.snapshot();
        if !frame.active {
            return;
        }
        let Some(actual) = self.hub.audio.active_device_id() else { return };
        match frame.source {
            AudioSource::Mic => {
                if self.audio_input.is_some() && self.audio_input.as_deref() != Some(actual.as_str()) {
                    self.audio_input = None;
                    self.refresh_devices(PickerKind::Input);
                }
            }
            AudioSource::System => {
                if self.audio_output.is_some() && self.audio_output.as_deref() != Some(actual.as_str()) {
                    self.audio_output = None;
                    self.refresh_devices(PickerKind::Output);
                }
            }
            _ => {}
        }
    }

    /// 切换灯效并同步当前分区（灯效 / 音乐律动 / 光影同步），同时记下各分区上次选中的效果。
    /// 离开音频类效果时把采集停掉，避免麦克风在后台继续工作。
    fn set_effect(&mut self, kind: EffectKind) {
        {
            let mut st = self.hub.state.lock().unwrap();
            st.effect = kind;
            // 进入音频效果时若颜色还是默认值（或上一个音频效果的 Hive 默认色），
            // 换成这个效果的 Hive 默认配色（律动频谱 红→蓝、烟花 橙→白、星芒 蓝→红）。
            if let Some((from, to)) = audio_default_colors(kind) {
                if is_untouched_color_pair(st.from, st.to) {
                    st.from = from;
                    st.to = to;
                }
            } else if kind == EffectKind::Gradient && is_audio_default_pair(st.from, st.to) {
                // 从音频效果切回「渐变」时，若颜色还是某个音频效果的 Hive 默认色，还原成默认青→粉。
                st.from = DEFAULT_GRADIENT_PAIR.0;
                st.to = DEFAULT_GRADIENT_PAIR.1;
            }
        }
        self.open_picker = None;
        self.color.open = false;
        if kind == EffectKind::Screen {
            self.page = Page::Sync;
            self.sync_mode = SyncMode::Screen;
        } else if is_audio(kind) {
            self.page = Page::Music;
            self.last_music = kind;
            self.last_base = kind;
        } else {
            self.page = Page::Effects;
            self.last_custom = kind;
            self.last_base = kind;
        }
        if is_audio(kind) {
            // 之前选过麦克风 / 系统声音就自动恢复采集；从没点过（或点过「停」）时保持待命并给出提示。
            self.start_desired_audio();
        } else {
            self.hub.audio.stop();
        }
    }

    /// 切换一级分区（Hive 式：灯效 / 音乐律动 / 光影同步）。
    fn switch_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        let cur = self.hub.state.lock().unwrap().effect;
        if cur != EffectKind::Screen {
            if is_audio(cur) {
                self.last_music = cur;
            } else {
                self.last_custom = cur;
            }
        }
        match page {
            Page::Effects => self.set_effect(self.last_custom),
            Page::Music => self.set_effect(self.last_music),
            Page::Sync => {
                if self.sync_mode == SyncMode::Screen {
                    self.set_effect(EffectKind::Screen);
                } else {
                    self.enter_game_page();
                }
            }
            Page::Cloud => {
                // 云端页只是浏览器：不改变正在预览 / 输出的灯效；第一次进入才自动拉取。
                self.page = Page::Cloud;
                self.open_picker = None;
                if !self.cloud.attempted && !self.cloud.loading {
                    self.cloud_request(true);
                }
            }
            Page::About => {
                // 关于 / 更新页同样不改变灯效；第一次进入时检查一次公开 Release。
                self.page = Page::About;
                self.open_picker = None;
                if !self.about.attempted {
                    self.about_request_check(cx);
                }
            }
            Page::Create => {
                // 灵感工坊只准备素材，不擅自改当前灯效；没有云端种子时按需加载第一页。
                self.page = Page::Create;
                self.open_picker = None;
                if !self.cloud.attempted && !self.cloud.loading {
                    self.cloud_request(true);
                }
            }
        }
    }

    /// 进入游戏联动页：以当前灯效为基础；屏幕同步 / 采集已停的音频效果不能当基础，退回上一个普通灯效。
    fn enter_game_page(&mut self) {
        let cur = self.hub.state.lock().unwrap().effect;
        let unusable_base =
            cur == EffectKind::Screen || (is_audio(cur) && !self.hub.audio.snapshot().active);
        if unusable_base {
            let base = self.base_for_game();
            self.set_effect(base);
        }
        self.page = Page::Sync;
        self.sync_mode = SyncMode::Game;
        self.open_picker = None;
    }

    /// 光影同步分区内切换：屏幕同步（电影模式）/ 游戏联动（游戏模式）。
    fn select_sync_mode(&mut self, mode: SyncMode) {
        match mode {
            SyncMode::Screen => {
                self.sync_mode = SyncMode::Screen;
                self.set_effect(EffectKind::Screen);
            }
            SyncMode::Game => {
                self.enter_game_page();
            }
        }
    }

    /// 游戏联动页的「基础灯效」：如果上次是音频效果但采集没在跑，就退回上一个普通灯效，
    /// 避免游戏页显示一个没有声音输入的音频效果（游戏页里没有音频开关可点）。
    fn base_for_game(&self) -> EffectKind {
        if is_audio(self.last_base) && !self.hub.audio.snapshot().active {
            self.last_custom
        } else {
            self.last_base
        }
    }

    fn refresh_devices(&mut self, kind: PickerKind) {
        match kind {
            PickerKind::Input => self.audio_inputs = audio::list_devices(true),
            PickerKind::Output => self.audio_outputs = audio::list_devices(false),
        }
    }

    /// 选择设备（`None` = 跟随系统默认）。如果这个来源正在采集，立刻用新设备重启。
    fn choose_audio_device(&mut self, kind: PickerKind, id: Option<String>) {
        let audio = self.hub.audio.snapshot();
        match kind {
            PickerKind::Input => {
                self.audio_input = id;
                if audio.active && audio.source == AudioSource::Mic {
                    self.hub.audio.start(AudioMode::Mic, self.audio_input.clone());
                }
            }
            PickerKind::Output => {
                self.audio_output = id;
                if audio.active && audio.source == AudioSource::System {
                    self.hub.audio.start(AudioMode::System, self.audio_output.clone());
                }
            }
        }
    }

    fn set_param(&mut self, param: Param, value: f32) {
        let mut st = self.hub.state.lock().unwrap();
        match param {
            Param::Brightness => st.brightness = value.round().clamp(0.0, 100.0) as u8,
            Param::Speed => st.speed = value,
            Param::Rate => st.rate = value.round().clamp(20.0, 60.0) as u32,
            Param::Angle => st.angle = value.round().clamp(0.0, 360.0),
            Param::Sensitivity => st.sensitivity = value.clamp(0.2, 3.0),
            Param::BeatSens => st.beat_sens = value.clamp(0.2, 3.0),
            Param::Direction => st.direction = value.round().clamp(0.0, 2.0) as u8,
            Param::ExpansionRange => st.expansion_range = value.clamp(0.2, 2.0),
            Param::ExpansionSpeed => st.expansion_speed = value.clamp(0.2, 3.0),
            Param::RadiusScale => st.radius_scale = value.clamp(0.3, 1.8),
            Param::PetalCount => st.petal_count = value.round().clamp(2.0, 16.0),
            Param::Scale => st.scale = value.clamp(0.5, 2.0),
            Param::Saturation => st.saturation = value.clamp(0.0, 1.8),
        }
    }

    fn save_scene(&mut self) {
        let st = self.state();
        // 超过 6 个会丢掉最旧的，用「已有最大编号 + 1」避免重名
        let next = self
            .scenes
            .iter()
            .filter_map(|s| s.name.strip_prefix("场景 ").and_then(|n| n.parse::<u32>().ok()))
            .max()
            .unwrap_or(0)
            + 1;
        let name = format!("场景 {next}");
        let scene = Scene {
            name,
            effect: st.effect,
            color: st.color,
            from: st.from,
            to: st.to,
            angle: st.angle,
            speed: st.speed,
            brightness: st.brightness,
            sensitivity: st.sensitivity,
            beat_sens: st.beat_sens,
            direction: st.direction,
            expansion_range: st.expansion_range,
            expansion_speed: st.expansion_speed,
            radius_scale: st.radius_scale,
            petal_count: st.petal_count,
            palette: st.palette,
            scale: st.scale,
            saturation: st.saturation,
            rate: st.rate.clamp(20, 60),
            custom: if st.effect == EffectKind::Paint { Some(st.custom.clone()) } else { None },
            media_path: if st.effect == EffectKind::Image {
                self.media_path.as_ref().map(|p| p.display().to_string())
            } else {
                None
            },
            audio_source: if is_audio(st.effect) { self.desired_audio } else { None },
            cloud_id: None,
            auto_apps: Vec::new(),
        };
        // 先写盘成功，再替换内存列表：写失败时不会留下一个其实没保存的“幽灵场景”。
        let mut candidate = self.scenes.clone();
        candidate.push(scene);
        if candidate.len() > 6 {
            candidate.remove(0);
        }
        match self.write_scenes(&candidate) {
            Ok(()) => {
                self.scenes = candidate;
                self.auto_reevaluate_current();
                self.toast = Some(("已保存当前场景".into(), Instant::now()));
            }
            Err(e) => self.toast = Some((format!("保存失败：{e}"), Instant::now())),
        }
    }

    fn write_scenes(&self, scenes: &[Scene]) -> Result<(), String> {
        let json = serde_json::to_string_pretty(scenes).map_err(|e| e.to_string())?;
        std::fs::write(&self.scene_path, json).map_err(|e| e.to_string())
    }

    /// 删除一个已保存场景并立即落盘；失败则保留原列表。
    fn delete_scene(&mut self, index: usize) {
        let Some(s) = self.scenes.get(index) else { return };
        let name = s.name.clone();
        let mut candidate = self.scenes.clone();
        candidate.remove(index);
        match self.write_scenes(&candidate) {
            Ok(()) => {
                self.scenes = candidate;
                self.auto_reevaluate_current();
                self.toast = Some((format!("已删除「{name}」"), Instant::now()));
            }
            Err(e) => self.toast = Some((format!("删除失败：{e}"), Instant::now())),
        }
    }

    /// 用当前状态覆盖已有场景（保留原名和位置）；写盘成功才替换内存列表。
    fn overwrite_scene(&mut self, index: usize) {
        let Some(old) = self.scenes.get(index).cloned() else { return };
        let st = self.state();
        let scene = Scene {
            name: old.name.clone(),
            effect: st.effect,
            color: st.color,
            from: st.from,
            to: st.to,
            angle: st.angle,
            speed: st.speed,
            brightness: st.brightness,
            sensitivity: st.sensitivity,
            beat_sens: st.beat_sens,
            direction: st.direction,
            expansion_range: st.expansion_range,
            expansion_speed: st.expansion_speed,
            radius_scale: st.radius_scale,
            petal_count: st.petal_count,
            palette: st.palette,
            scale: st.scale,
            saturation: st.saturation,
            rate: st.rate.clamp(20, 60),
            custom: if st.effect == EffectKind::Paint { Some(st.custom.clone()) } else { None },
            media_path: if st.effect == EffectKind::Image {
                self.media_path.as_ref().map(|p| p.display().to_string())
            } else {
                None
            },
            audio_source: if is_audio(st.effect) { self.desired_audio } else { None },
            // 手动覆盖云端场景后仍保留来源关系：再次从云端导入同一 ID 视为更新这一格。
            cloud_id: old.cloud_id,
            auto_apps: old.auto_apps.clone(),
        };
        let mut candidate = self.scenes.clone();
        candidate[index] = scene;
        match self.write_scenes(&candidate) {
            Ok(()) => {
                self.scenes = candidate;
                self.toast = Some((format!("已覆盖「{}」", old.name), Instant::now()));
            }
            Err(e) => self.toast = Some((format!("覆盖失败：{e}"), Instant::now())),
        }
    }

    fn apply_scene(&mut self, index: usize) {
        let Some(s) = self.scenes.get(index).cloned() else { return };
        let is_image = s.effect == EffectKind::Image;
        let is_paint = s.effect == EffectKind::Paint;
        let is_audio_scene = is_audio(s.effect);

        // 图片场景：先按保存的路径重新读取素材；失败也绝不沿用当前无关的图片。
        let mut media_asset: Option<Arc<media::MediaAsset>> = None;
        let mut media_name = String::new();
        let mut media_path: Option<PathBuf> = None;
        let mut note: Option<String> = None;
        if is_image {
            match s.media_path.as_deref().filter(|p| !p.trim().is_empty()) {
                Some(path) => {
                    let path_buf = PathBuf::from(path);
                    match media::load_media(&path_buf) {
                        Ok(asset) => {
                            media_name = path_buf
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            media_asset = Some(Arc::new(asset));
                            media_path = Some(path_buf);
                        }
                        Err(e) => note = Some(format!("素材不可用：{e}")),
                    }
                }
                None => note = Some("旧场景没有保存素材路径，请重新选择图片 / GIF".into()),
            }
        }

        // 音频场景：恢复当时的采集源并重新采集；旧场景没有来源信息时明确保持待命并提示。
        if is_audio_scene {
            self.desired_audio = s.audio_source;
            if self.desired_audio.is_none() {
                self.hub.audio.stop();
            }
        }
        // 先切效果（可能套用默认色 / 自动恢复音频 / 停止旧采集），再把场景里保存的字段盖回去。
        self.set_effect(s.effect);
        {
            let mut st = self.hub.state.lock().unwrap();
            st.color = s.color;
            st.from = s.from;
            st.to = s.to;
            st.angle = s.angle;
            st.speed = s.speed;
            st.brightness = s.brightness;
            st.sensitivity = s.sensitivity;
            st.beat_sens = s.beat_sens;
            st.direction = s.direction;
            st.expansion_range = s.expansion_range;
            st.expansion_speed = s.expansion_speed;
            st.radius_scale = s.radius_scale;
            st.petal_count = s.petal_count;
            st.palette = if s.palette == RETIRED_PALETTE { default_palette() } else { s.palette };
            st.scale = s.scale;
            st.saturation = s.saturation;
            st.rate = s.rate.clamp(20, 60);
            if is_paint {
                if let Some(custom) = &s.custom {
                    let mut colors = vec![[0u8, 0, 0]; 88];
                    for (dst, src) in colors.iter_mut().zip(custom.iter()) {
                        *dst = *src;
                    }
                    st.custom = colors;
                } else {
                    st.custom = vec![[0u8, 0, 0]; 88];
                    note = Some("旧场景没有保存手绘内容，画布已清空".into());
                }
            }
            if is_image {
                st.media = media_asset.clone();
                st.media_name = media_name.clone();
            }
        }
        if is_image {
            self.media_path = media_path;
            self.last_media_error = note.clone();
        }
        let msg = match note {
            Some(n) => format!("已载入「{}」（{n}）", s.name),
            None => format!("已载入「{}」", s.name),
        };
        self.toast = Some((msg, Instant::now()));
    }
}

fn c(v: u32) -> gpui::Rgba {
    rgb(v)
}

fn ca(v: u32) -> gpui::Rgba {
    gpui::rgba(v)
}

fn hex_rgb(v: [u8; 3]) -> gpui::Rgba {
    rgb(((v[0] as u32) << 16) | ((v[1] as u32) << 8) | v[2] as u32)
}

/// 只用系统 URL 协议处理器打开本项目的 GitHub 页面，不经过 cmd/shell 拼接。
fn open_project_url(url: &str) {
    if !url.starts_with(updater::REPOSITORY_URL) {
        return;
    }
    let _ = std::process::Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// 把 GitHub Release 的 Markdown 压成适合关于页的短行（只做展示清理，不执行任何内容）。
fn release_notes_lines(body: &str, max_lines: usize) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for raw in body.lines() {
        if out.len() >= max_lines {
            break;
        }
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("```")
            || line.starts_with("<!--")
            || line.starts_with("---")
            || line.starts_with("![")
        {
            continue;
        }
        let heading = line.starts_with('#');
        let mut text = line.trim_start_matches('#').trim().to_string();
        let bullet = text.starts_with("- ") || text.starts_with("* ");
        if bullet {
            text = format!("· {}", text[2..].trim());
        }
        text = text
            .replace("**", "")
            .replace("__", "")
            .replace('`', "")
            .replace("###", "");
        if !bullet && !heading {
            text = text.trim_start_matches("> ").to_string();
        }
        // [文字](链接) → 文字（只保留可读部分，不发外链）。
        while let Some(start) = text.find('[') {
            let Some(mid) = text[start..].find("](") else { break };
            let mid = start + mid;
            let Some(end) = text[mid + 2..].find(')') else { break };
            let end = mid + 2 + end;
            let label = text[start + 1..mid].to_string();
            text.replace_range(start..=end, &label);
        }
        let text = truncate(text.trim(), 96);
        if !text.is_empty() {
            out.push((text, heading));
        }
    }
    out
}

fn about_button(
    id: &'static str,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .debug_selector(move || id.to_string())
        .h(px(34.))
        .px(px(15.))
        .rounded(px(3.))
        .border_1()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into());
    if !enabled {
        button
            .bg(c(0xe8e5de))
            .border_color(c(LINE2))
            .text_color(c(FAINT))
    } else if primary {
        button
            .bg(c(INK))
            .border_color(c(INK))
            .text_color(c(0xffffff))
            .cursor_pointer()
            .hover(|s| s.bg(c(0x2f2d29)))
    } else {
        button
            .bg(c(0xffffff))
            .border_color(c(LINE))
            .text_color(c(INK_SOFT))
            .cursor_pointer()
            .hover(|s| s.bg(c(PANEL)))
    }
}

fn blend(base: [u8; 3], top: [u8; 3], t: f32) -> [u8; 3] {
    let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).clamp(0.0, 255.0) as u8;
    [f(base[0], top[0]), f(base[1], top[1]), f(base[2], top[2])]
}

/// 渐变角度（0°=从左到右递增；屏幕 y 向下，所以 90°=从上到下）对应的低→高方向文案。
fn gradient_direction_label(angle: f32) -> &'static str {
    let a = angle.rem_euclid(360.0);
    let idx = (((a + 22.5) / 45.0).floor() as usize) % 8;
    [
        "左 → 右",
        "左上 → 右下",
        "上 → 下",
        "右上 → 左下",
        "右 → 左",
        "右下 → 左上",
        "下 → 上",
        "左下 → 右上",
    ][idx]
}

/// 场景列表的缩略色块：按效果取真正的主色（渐变取起点 / 终点，中心扩散取前两个色板槽位），不再一律用无关的 `color`。
fn scene_swatch_colors(s: &Scene) -> ([u8; 3], [u8; 3]) {
    if uses_gradient(s.effect) {
        (s.from, s.to)
    } else if s.effect == EffectKind::RadialSpread {
        (s.palette[0], s.palette[1])
    } else {
        match s.effect {
            EffectKind::Rainbow => ([0xff, 0x2d, 0x95], [0x00, 0xc2, 0xff]),
            EffectKind::Sparkle => ([0xbf, 0x5a, 0xfa], [0xff, 0xd6, 0x0a]),
            EffectKind::Image => ([0x8e, 0x8e, 0x93], [0xc7, 0xc3, 0xb9]),
            EffectKind::Screen => ([0x00, 0xa9, 0x84], [0x00, 0xde, 0xb0]),
            _ => (s.color, s.color),
        }
    }
}

/// LightState 的轻量指纹：只用于决定静态画面在交互后还需要再重绘多久。
fn ui_signature(s: &LightState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.effect.hash(&mut h);
    s.running.hash(&mut h);
    s.color.hash(&mut h);
    s.from.hash(&mut h);
    s.to.hash(&mut h);
    s.angle.to_bits().hash(&mut h);
    s.speed.to_bits().hash(&mut h);
    s.brightness.hash(&mut h);
    s.rate.hash(&mut h);
    s.custom.hash(&mut h);
    s.sensitivity.to_bits().hash(&mut h);
    s.beat_sens.to_bits().hash(&mut h);
    s.direction.hash(&mut h);
    s.expansion_range.to_bits().hash(&mut h);
    s.expansion_speed.to_bits().hash(&mut h);
    s.radius_scale.to_bits().hash(&mut h);
    s.petal_count.to_bits().hash(&mut h);
    s.palette.hash(&mut h);
    s.scale.to_bits().hash(&mut h);
    s.saturation.to_bits().hash(&mut h);
    s.media_name.hash(&mut h);
    s.media.as_ref().map(|m| Arc::as_ptr(m) as usize).hash(&mut h);
    h.finish()
}

/// 自动切换用来判断“用户是否手动改过灯效”：只看灯效设置，不把开始/停止输出算成修改。
fn light_settings_signature(s: &LightState) -> u64 {
    let mut probe = s.clone();
    probe.running = false;
    ui_signature(&probe)
}

fn thousand(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn text_of(text: impl Into<SharedString>, size: f32, color: u32, weight: FontWeight) -> Div {
    // 说明文字
    div()
        .text_size(px(size))
        .text_color(c(color))
        .font_weight(weight)
        .child(text.into())
}

/// 检查器里的分区小标题：`标题 ───── TAG`。
fn section_title(title: &str, tag: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .mb(px(6.))
        .child(mono(title, 8.5, FAINT))
        .child(div().flex_1().h(px(1.)).bg(c(LINE2)))
        .child(mono(tag, 7.5, FAINT))
}

fn hint_line(text: &str) -> Div {
    div().text_size(px(10.5)).text_color(c(MUTED)).child(text.to_string())
}

/// 各游戏支持的事件名与叠层颜色（与 `games::color_for` 保持一致）。
fn game_events(tab: GameTab) -> &'static [(&'static str, u32)] {
    match tab {
        GameTab::Cs2 => &[
            ("击杀敌人", 0xff7828),
            ("爆头击杀", 0xffcd46),
            ("玩家死亡", 0x4678ff),
            ("炸弹安装", 0xff0000),
            ("回合胜利", 0x00dcaa),
            ("回合失败", 0x8c8c8c),
        ],
        GameTab::Dota2 => &[
            ("击杀英雄", 0xff7828),
            ("阵亡", 0x4678ff),
            ("游戏胜利", 0x00dcaa),
            ("游戏失败", 0x8c8c8c),
        ],
        GameTab::Osu => &[
            ("Combo ×100", 0x00c8ff),
            ("Full Combo", 0xffd23c),
            ("游戏结束", 0x8c8c8c),
        ],
        GameTab::DeltaForce => &[
            ("击杀", 0xff7828),
            ("爆头击杀", 0xffcd46),
            ("击倒", 0x6aa8ff),
            ("爆头击倒", 0xffc050),
            ("助攻", 0x7fd0a8),
            ("破解成功", 0x40dc80),
            ("撤离成功", 0x40dc80),
            ("稀有物资", 0xffd23c),
        ],
        GameTab::Custom => &[
            ("kill / 击杀", 0xff7828),
            ("headshot / 爆头", 0xffcd46),
            ("death / 死亡", 0x4678ff),
            ("bomb / 炸弹", 0xff0000),
            ("win / 胜利", 0x00dcaa),
            ("skill / 技能", 0xd04dff),
            ("combo / 连击", 0x00c8ff),
            ("fc / 全连", 0xffd23c),
        ],
    }
}

fn mono(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family("Cascadia Mono")
        .text_size(px(size))
        .text_color(c(color))
        .child(text.into())
}

fn swatch_color(kind: EffectKind) -> u32 {
    match kind {
        EffectKind::Gradient => 0x00c2ff,
        EffectKind::Solid => 0x00deb0,
        EffectKind::Paint => 0xff5a1f,
        EffectKind::Wave => 0x4a7fb5,
        EffectKind::Breath => 0x00a984,
        EffectKind::Rainbow => 0xff2d95,
        EffectKind::Ripple => 0x5b6cff,
        EffectKind::Sparkle => 0x1d1d1f,
        EffectKind::RhythmSpectrum => 0x00c2ff,
        EffectKind::RadialSpread => 0x5b6cff,
        EffectKind::FireworkBurst => 0xffb020,
        EffectKind::StarlightPulse => 0xbf5af2,
        EffectKind::BassTiles => 0xff7a45,
        EffectKind::Spotlights => 0xffb020,
        EffectKind::NeonMatrix => 0x00d4b8,
        EffectKind::HeartPulse => 0xff4d7a,
        EffectKind::ConcentricRipple => 0x35c8ff,
        EffectKind::SoundWings => 0x26d9cf,
        EffectKind::LightningBolt => 0xf5d94a,
        EffectKind::LaserBeams => 0xff4566,
        EffectKind::NeonCity => 0xff4dc4,
        EffectKind::RhythmRunway => 0xff8a2b,
        EffectKind::LiquidMetal => 0x8fc9ff,
        EffectKind::Image => 0x8e8e93,
        EffectKind::Screen => 0x00a984,
    }
}

impl Field75App {
    // ------------------------------------------------------------------
    // 迈从公开云端社区：抓取、导入、预览
    // ------------------------------------------------------------------

    /// 关于页「检查更新」：后台请求 GitHub 最新正式 Release；已有检查 / 下载进行中时忽略重复点击。
    fn about_request_check(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.about.state,
            UpdateUiState::Checking
                | UpdateUiState::Downloading { .. }
                | UpdateUiState::Ready { .. }
                | UpdateUiState::Installing { .. }
        ) {
            return;
        }
        self.about.seq = self.about.seq.wrapping_add(1);
        let seq = self.about.seq;
        self.about.attempted = true;
        self.about.last_release = None;
        self.about.state = UpdateUiState::Checking;
        self.about.rx = None;
        let (tx, rx) = mpsc::channel::<AboutEvent>();
        let current = updater::CURRENT_VERSION.to_string();
        match std::thread::Builder::new()
            .name("field75-update-check".into())
            .spawn(move || {
                let result = updater::fetch_latest(&current);
                let _ = tx.send(AboutEvent::Checked { seq, result });
            }) {
            Ok(_) => self.about.rx = Some(rx),
            Err(e) => {
                self.about.state = UpdateUiState::Error {
                    message: format!("无法启动更新检查线程：{e}"),
                };
            }
        }
        cx.notify();
    }

    /// 下载并校验安装包：只在当前可执行文件旁写 `.update` 暂存，校验通过后等用户确认重启。
    fn about_download(&mut self, release: updater::ReleaseInfo, cx: &mut Context<Self>) {
        if self.about.is_busy() {
            return;
        }
        let Some(asset) = release.install.clone() else {
            self.about.state = UpdateUiState::Error {
                message: "该 Release 没有提供带 SHA-256 摘要的 Field75HE.exe，请打开 Release 页面手动下载。".into(),
            };
            cx.notify();
            return;
        };
        let current = match std::env::current_exe() {
            Ok(path) => path,
            Err(e) => {
                self.about.state = UpdateUiState::Error {
                    message: format!("无法确定当前程序路径：{e}"),
                };
                cx.notify();
                return;
            }
        };
        let staged = match updater::update_staged_path(&current) {
            Ok(path) => path,
            Err(e) => {
                self.about.state = UpdateUiState::Error { message: e };
                cx.notify();
                return;
            }
        };
        self.about.seq = self.about.seq.wrapping_add(1);
        let seq = self.about.seq;
        self.about.last_release = Some(release.clone());
        let total = asset.size;
        self.about.state = UpdateUiState::Downloading {
            release,
            got: 0,
            total,
        };
        let (tx, rx) = mpsc::channel::<AboutEvent>();
        let progress_tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("field75-update-download".into())
            .spawn(move || {
                let result = updater::download_and_verify(&asset, &staged, |got, total| {
                    let _ = progress_tx.send(AboutEvent::Progress { seq, got, total });
                })
                .map(|(sha256, bytes)| (staged, sha256, bytes));
                let _ = tx.send(AboutEvent::Downloaded { seq, result });
            });
        match spawned {
            Ok(_) => self.about.rx = Some(rx),
            Err(e) => {
                self.about.state = UpdateUiState::Error {
                    message: format!("无法启动更新下载线程：{e}"),
                };
            }
        }
        cx.notify();
    }

    /// 轮询更新检查 / 下载线程的事件；后台线程不直接碰 UI 状态。
    fn about_poll(&mut self) {
        loop {
            let event = match self.about.rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(event)) => event,
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    self.about.rx = None;
                    if self.about.is_busy() {
                        self.about.state = UpdateUiState::Error {
                            message: "更新后台线程意外退出，请重试".into(),
                        };
                    }
                    break;
                }
                Some(Err(mpsc::TryRecvError::Empty)) | None => break,
            };
            match event {
                AboutEvent::Checked { seq, result } if seq == self.about.seq => {
                    self.about.rx = None;
                    match result {
                        Ok(check) => {
                            let available = check.is_available();
                            let release = check.release().clone();
                            self.about.last_release = Some(release.clone());
                            self.about.state = if available {
                                UpdateUiState::Available { release }
                            } else {
                                UpdateUiState::UpToDate { release }
                            };
                        }
                        Err(message) => self.about.state = UpdateUiState::Error { message },
                    }
                }
                AboutEvent::Progress { seq, got, total } if seq == self.about.seq => {
                    if let UpdateUiState::Downloading {
                        got: current_got,
                        total: current_total,
                        ..
                    } = &mut self.about.state
                    {
                        *current_got = got;
                        if total > 0 {
                            *current_total = total;
                        }
                    }
                }
                AboutEvent::Downloaded { seq, result } if seq == self.about.seq => {
                    self.about.rx = None;
                    let release = self.about.last_release.clone();
                    match (result, release) {
                        (Ok((staged, _verified_sha256, bytes)), Some(release)) => {
                            self.about.state = UpdateUiState::Ready {
                                release,
                                staged,
                                bytes,
                            };
                        }
                        (Err(message), _) => self.about.state = UpdateUiState::Error { message },
                        _ => {
                            self.about.state = UpdateUiState::Error {
                                message: "下载完成但丢失 Release 信息，请重新检查更新".into(),
                            };
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// 用户确认「立即重启并安装」：再次核对暂存哈希 → 启动独立安装助手 → 正常退出。
    /// 实时输出仍占用键盘时先要求交还，避免更新重启打断亮度恢复。
    fn about_apply_update(&mut self, cx: &mut Context<Self>) {
        let (release, staged) = match &self.about.state {
            UpdateUiState::Ready { release, staged, .. } => (release.clone(), staged.clone()),
            _ => return,
        };
        if self.hub.is_output_running() {
            self.toast = Some((
                "请先点右下角「交还键盘」停止实时输出并恢复亮度，再安装更新".into(),
                Instant::now(),
            ));
            cx.notify();
            return;
        }
        let Some(asset) = release.install.as_ref() else {
            self.about.state = UpdateUiState::Error {
                message: "Release 缺少可校验的安装包，请打开 Release 页面手动下载".into(),
            };
            cx.notify();
            return;
        };
        if let Err(message) = updater::verify_staged_file(&staged, &asset.sha256) {
            self.about.state = UpdateUiState::Error { message };
            cx.notify();
            return;
        }
        let current = match std::env::current_exe() {
            Ok(path) => path,
            Err(e) => {
                self.about.state = UpdateUiState::Error {
                    message: format!("无法确定当前程序路径：{e}"),
                };
                cx.notify();
                return;
            }
        };
        match updater::spawn_install_helper(&current, &staged) {
            Ok(log_path) => {
                self.about.state = UpdateUiState::Installing { release };
                self.toast = Some((
                    format!(
                        "正在退出并安装更新；若新版本未启动，查看 {}",
                        log_path.display()
                    ),
                    Instant::now(),
                ));
                cx.notify();
                cx.quit();
            }
            Err(message) => {
                self.about.state = UpdateUiState::Error { message };
                cx.notify();
            }
        }
    }

    /// 只有停在云端页且列表里有可解码、至少两帧的 GIF 时，缩略预览才需要自动刷新。
    fn cloud_thumbnails_active(&self) -> bool {
        self.page == Page::Cloud
            && self.cloud.kind == mhub::CloudKind::Gif
            && self.cloud.cards.iter().any(|card| {
                card.kind == mhub::CloudKind::Gif
                    && card.available
                    && card.draft.as_ref().is_some_and(|draft| draft.frames.len() > 1)
            })
    }

    /// 后台线程请求公开云端列表；`reset=true` 从第一页刷新，否则加载下一页。
    fn cloud_request(&mut self, reset: bool) {
        if self.cloud.favorites_only {
            return;
        }
        if self.cloud.loading && !reset {
            return;
        }
        if !reset
            && (self.cloud.exhausted
                || (self.cloud.total > 0 && self.cloud.cards.len() as u64 >= self.cloud.total))
        {
            return;
        }
        // 旧请求的接收端即将被替换；通知仍在解码旧页面的后台线程尽快停下。
        if let Some(old) = self.cloud.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cloud.cancel = Some(cancel.clone());
        let seq = self.cloud.req + 1;
        self.cloud.req = seq;
        let page = if reset { 1 } else { self.cloud.page.saturating_add(1) };
        let model_idx = self.cloud.model.min(mhub::CLOUD_MODELS.len() - 1);
        let model_name = mhub::CLOUD_MODELS[model_idx];
        let kind = self.cloud.kind;
        let keyword = self.cloud.keyword.clone();
        if reset {
            self.cloud.cards.clear();
            self.cloud.total = 0;
            self.cloud.page = 0;
            self.cloud.preview_id = None;
            self.cloud.loaded_at = None;
            self.cloud.exhausted = false;
            self.cloud.thumb_epoch = Instant::now();
        }
        self.cloud.attempted = true;
        self.cloud.loading = true;
        self.cloud.loading_more = !reset;
        self.cloud.error = None;
        let (tx, rx) = mpsc::channel::<CloudReply>();
        self.cloud.rx = Some(rx);
        let model = self.model.clone();
        let _ = std::thread::Builder::new()
            .name("mhub-cloud".into())
            .spawn(move || {
                let result = mhub::load_feed_query(
                    &model,
                    model_name,
                    kind,
                    page,
                    24,
                    &keyword,
                    Some(cancel.as_ref()),
                );
                let _ = tx.send(CloudReply { seq, append: !reset, page, result });
            });
    }

    /// 在 render 开头轮询后台抓取结果；加载期间请求动画帧，所以无需额外定时器。
    fn cloud_poll(&mut self) {
        let Some(rx) = self.cloud.rx.as_ref() else { return };
        match rx.try_recv() {
            Ok(reply) => {
                if reply.seq != self.cloud.req {
                    return;
                }
                self.cloud.rx = None;
                self.cloud.loading = false;
                self.cloud.loading_more = false;
                match reply.result {
                    Ok(feed) => {
                        if reply.append {
                            if feed.cards.is_empty() {
                                self.cloud.exhausted = true;
                            }
                            for card in feed.cards {
                                if !self.cloud.cards.iter().any(|c| c.item.id == card.item.id) {
                                    self.cloud.cards.push(card);
                                }
                            }
                        } else {
                            self.cloud.exhausted = false;
                            self.cloud.cards = feed.cards;
                            self.cloud.preview_id = None;
                            self.cloud.scroll.set_offset(point(px(0.), px(0.)));
                        }
                        self.cloud.total = feed.total;
                        self.cloud.page = reply.page;
                        self.cloud.loaded_at = Some(Instant::now());
                        self.cloud.error = None;
                        self.cloud.thumb_epoch = Instant::now();
                    }
                    Err(e) => {
                        self.cloud.error = Some(e);
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.cloud.rx = None;
                self.cloud.loading = false;
                self.cloud.loading_more = false;
                self.cloud.error = Some("云端请求线程意外退出".into());
            }
        }
    }

    fn cloud_select_model(&mut self, idx: usize) {
        if idx >= mhub::CLOUD_MODELS.len() || self.cloud.model == idx {
            return;
        }
        self.cloud.model = idx;
        self.cloud.favorites_only = false;
        self.cloud_request(true);
    }

    fn cloud_select_kind(&mut self, kind: mhub::CloudKind) {
        if self.cloud.kind == kind {
            return;
        }
        self.cloud.kind = kind;
        self.cloud.favorites_only = false;
        self.cloud_request(true);
    }

    fn cloud_on_search_change(&mut self, text: String, composing: bool) {
        if composing {
            // 输入法组字期间不查询中间拼音，等候选词上屏后的 Change 再触发。
            self.cloud.search_deadline = None;
            self.cloud.pending_keyword = None;
            return;
        }
        let keyword = text.trim().to_string();
        if keyword == self.cloud.keyword {
            self.cloud.search_deadline = None;
            self.cloud.pending_keyword = None;
            return;
        }
        self.cloud.pending_keyword = Some(keyword);
        self.cloud.search_deadline = Some(Instant::now() + Duration::from_millis(420));
    }

    fn cloud_poll_search(&mut self) {
        let Some(deadline) = self.cloud.search_deadline else { return };
        if Instant::now() < deadline {
            return;
        }
        self.cloud.search_deadline = None;
        let Some(keyword) = self.cloud.pending_keyword.take() else { return };
        self.cloud_apply_search(keyword);
    }

    fn cloud_apply_search(&mut self, text: String) {
        let keyword = text.trim().chars().take(80).collect::<String>();
        self.cloud.search_deadline = None;
        self.cloud.pending_keyword = None;
        if keyword == self.cloud.keyword {
            return;
        }
        self.cloud.keyword = keyword;
        if self.cloud.favorites_only {
            self.cloud_show_favorites();
        } else {
            self.cloud_request(true);
        }
    }

    fn cloud_refresh(&mut self) {
        if self.cloud.favorites_only {
            self.cloud_show_favorites();
        } else {
            self.cloud_request(true);
        }
    }

    /// 清空搜索词并退出收藏视图，重新载入当前型号 / 类目的完整公开列表。
    fn cloud_reload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cloud_search.update(cx, |state, cx| state.set_value("", window, cx));
        self.cloud.keyword.clear();
        self.cloud.pending_keyword = None;
        self.cloud.search_deadline = None;
        self.cloud.favorites_only = false;
        self.cloud_request(true);
        cx.notify();
    }

    fn cloud_favorite_matches(favorite: &mhub::CloudFavorite, keyword: &str) -> bool {
        let needle = keyword.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        let item = &favorite.item;
        item.id.to_string().contains(&needle)
            || item.title().to_lowercase().contains(&needle)
            || item.author().to_lowercase().contains(&needle)
            || item.device().to_lowercase().contains(&needle)
    }

    fn cloud_is_favorite(&self, id: u64, kind: mhub::CloudKind) -> bool {
        self.cloud
            .favorites
            .iter()
            .any(|f| f.item.id == id && f.kind == kind)
    }

    fn cloud_save_favorites(&self, favorites: &[mhub::CloudFavorite]) -> Result<(), String> {
        let json = serde_json::to_string_pretty(favorites).map_err(|e| e.to_string())?;
        std::fs::write(&self.cloud.favorites_path, json).map_err(|e| e.to_string())
    }

    fn cloud_toggle_favorite(&mut self, card: &mhub::CloudCard) {
        let mut candidate = self.cloud.favorites.clone();
        let existed = if let Some(pos) = candidate
            .iter()
            .position(|f| f.item.id == card.item.id && f.kind == card.kind)
        {
            candidate.remove(pos);
            true
        } else {
            if candidate.len() >= 200 {
                self.toast = Some(("本地收藏已达 200 条上限，请先移除一些".into(), Instant::now()));
                return;
            }
            candidate.insert(
                0,
                mhub::CloudFavorite { kind: card.kind, item: card.item.clone() },
            );
            false
        };
        if let Err(e) = self.cloud_save_favorites(&candidate) {
            self.toast = Some((format!("收藏保存失败：{e}"), Instant::now()));
            return;
        }
        self.cloud.favorites = candidate;
        if self.cloud.favorites_only && existed {
            // 收藏视图里取消收藏：直接移除卡片，不重新解码其余收藏。
            self.cloud.cards.retain(|c| !(c.item.id == card.item.id && c.kind == card.kind));
            self.cloud.total = self.cloud.cards.len() as u64;
            self.cloud.loaded_at = Some(Instant::now());
        }
        let title = truncate(&card.title, 14);
        self.toast = Some((
            if existed {
                format!("已取消收藏「{title}」")
            } else {
                format!("已收藏「{title}」· 仅保存在本机")
            },
            Instant::now(),
        ));
    }

    fn cloud_show_favorites(&mut self) {
        if !self.cloud.favorites_only {
            return;
        }
        if let Some(old) = self.cloud.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cloud.cancel = Some(cancel.clone());
        let seq = self.cloud.req + 1;
        self.cloud.req = seq;
        let keyword = self.cloud.keyword.clone();
        let candidates: Vec<mhub::CloudFavorite> = self
            .cloud
            .favorites
            .iter()
            .filter(|f| Self::cloud_favorite_matches(f, &keyword))
            .cloned()
            .collect();
        self.cloud.cards.clear();
        self.cloud.total = 0;
        self.cloud.page = 0;
        self.cloud.attempted = true;
        self.cloud.loading = true;
        self.cloud.loading_more = false;
        self.cloud.exhausted = false;
        self.cloud.error = None;
        self.cloud.loaded_at = None;
        self.cloud.thumb_epoch = Instant::now();
        let (tx, rx) = mpsc::channel::<CloudReply>();
        self.cloud.rx = Some(rx);
        let model = self.model.clone();
        let _ = std::thread::Builder::new()
            .name("mhub-favorites".into())
            .spawn(move || {
                let mut cards = Vec::with_capacity(candidates.len());
                for fav in &candidates {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    cards.push(mhub::build_card(&model, &fav.item, fav.kind));
                }
                let result = if cancel.load(Ordering::Relaxed) {
                    Err("云端请求已取消".into())
                } else {
                    Ok(mhub::CloudFeed { total: cards.len() as u64, cards })
                };
                let _ = tx.send(CloudReply { seq, append: false, page: 1, result });
            });
    }

    fn cloud_toggle_favorites_view(&mut self) {
        if self.cloud.favorites_only {
            self.cloud.favorites_only = false;
            self.cloud.search_deadline = None;
            self.cloud.pending_keyword = None;
            self.cloud_request(true);
        } else {
            self.cloud.favorites_only = true;
            self.cloud_show_favorites();
        }
    }

    fn cloud_gif_path(&self, id: u64, kind: mhub::CloudKind) -> PathBuf {
        let dir = self
            .scene_path
            .parent()
            .map(|p| p.join("mhub-cloud"))
            .unwrap_or_else(|| PathBuf::from("mhub-cloud"));
        dir.join(format!("mchose-{}-{id}.gif", kind.category2()))
    }

    fn cloud_scene_from_draft(&self, draft: &mhub::Draft, gif_path: Option<&Path>) -> Scene {
        let accent = draft
            .frames
            .first()
            .and_then(|f| f.iter().find(|c| **c != [0, 0, 0]).copied())
            .unwrap_or([0x00, 0xde, 0xb0]);
        Scene {
            name: draft.scene_name(),
            effect: match draft.kind {
                mhub::CloudKind::Still => EffectKind::Paint,
                mhub::CloudKind::Gif => EffectKind::Image,
            },
            color: accent,
            from: [0, 0, 0],
            to: [0x00, 0xde, 0xb0],
            angle: 0.0,
            speed: 1.0,
            brightness: 100,
            sensitivity: 1.0,
            beat_sens: 1.0,
            direction: 0,
            expansion_range: default_expansion_range(),
            expansion_speed: 1.0,
            radius_scale: 1.0,
            petal_count: default_petal_count(),
            palette: default_palette(),
            scale: 1.0,
            saturation: 1.0,
            rate: draft.scene_rate(),
            custom: match draft.kind {
                mhub::CloudKind::Still => draft.frames.first().cloned(),
                mhub::CloudKind::Gif => None,
            },
            media_path: gif_path.map(|p| p.display().to_string()),
            audio_source: None,
            cloud_id: Some(draft.id),
            auto_apps: Vec::new(),
        }
    }

    fn cloud_gif_matches_id(path: Option<&str>, kind: mhub::CloudKind, id: u64) -> bool {
        let Some(name) = path
            .and_then(|p| Path::new(p).file_name())
            .and_then(|n| n.to_str())
        else {
            return false;
        };
        // 新客户端素材名 mchose-<category2>-<id>.gif；旧 Python 批处理装的名字是 mchose-<id>.gif。
        let new_name = format!("mchose-{}-{id}.gif", kind.category2());
        let legacy_name = format!("mchose-{id}.gif");
        name.eq_ignore_ascii_case(&new_name) || name.eq_ignore_ascii_case(&legacy_name)
    }

    /// 没有 cloud_id 的旧版已安装场景：只在「同名且内容完全一致（静态）」或「素材文件名就是这条 GIF」
    /// 时视为同一条云端预设，避免把用户自己的同名手绘场景覆盖掉。
    fn cloud_legacy_matches(scene: &Scene, draft: &mhub::Draft, base: &str) -> bool {
        if scene.cloud_id.is_some() {
            return false;
        }
        match draft.kind {
            mhub::CloudKind::Still => {
                scene.effect == EffectKind::Paint
                    && scene.name == base
                    && draft
                        .frames
                        .first()
                        .is_some_and(|f| scene.custom.as_deref() == Some(f.as_slice()))
            }
            mhub::CloudKind::Gif => {
                scene.effect == EffectKind::Image
                    && Self::cloud_gif_matches_id(scene.media_path.as_deref(), draft.kind, draft.id)
            }
        }
    }

    fn cloud_target_index(scenes: &[Scene], draft: &mhub::Draft) -> Option<usize> {
        if let Some(i) = scenes.iter().position(|s| s.cloud_id == Some(draft.id)) {
            return Some(i);
        }
        let base = draft.scene_name();
        scenes
            .iter()
            .position(|s| Self::cloud_legacy_matches(s, draft, &base))
    }

    /// 云端标题可重复（例如很多作者都叫「爱心」「渐变」）。第一条占用基础名，后来者追加 `· #ID`。
    fn cloud_unique_scene_name(scenes: &[Scene], draft: &mhub::Draft) -> String {
        let base = draft.scene_name();
        if !scenes.iter().any(|s| s.name == base) {
            return base;
        }
        let with_id = format!("{base} · #{}", draft.id);
        if !scenes.iter().any(|s| s.name == with_id) {
            return with_id;
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{with_id}-{n}");
            if !scenes.iter().any(|s| s.name == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    fn cloud_card_imported(&self, card: &mhub::CloudCard) -> bool {
        if self.scenes.iter().any(|s| s.cloud_id == Some(card.item.id)) {
            return true;
        }
        if card.available
            && card.kind == mhub::CloudKind::Still
            && card.fingerprint.as_deref().is_some_and(|fp| {
                self.scenes.iter().any(|s| {
                    s.cloud_id.is_none()
                        && s.effect == EffectKind::Paint
                        && s.name == card.scene_name
                        && s.custom.as_deref() == Some(fp)
                })
            })
        {
            return true;
        }
        card.available
            && card.kind == mhub::CloudKind::Gif
            && self.scenes.iter().any(|s| {
                s.cloud_id.is_none()
                    && s.effect == EffectKind::Image
                    && Self::cloud_gif_matches_id(s.media_path.as_deref(), card.kind, card.item.id)
            })
    }

    /// 把 Draft 应用到当前灯效状态（预览 / 导入共用）：不写 HID 以外的东西，不改场景列表。
    /// `keep_brightness = true` 时保留用户当前全局亮度（灵感工坊应用结果使用）。
    fn cloud_apply_draft_state(&mut self, draft: &mhub::Draft, gif_path: Option<&Path>, keep_brightness: bool) -> Result<(), String> {
        match draft.kind {
            mhub::CloudKind::Still => {
                let colors = draft.frames.first().ok_or("预设没有帧")?.clone();
                {
                    let mut st = self.hub.state.lock().unwrap();
                    st.effect = EffectKind::Paint;
                    st.custom = colors;
                    if !keep_brightness { st.brightness = 100; }
                    st.rate = 40;
                    st.speed = 1.0;
                    st.media = None;
                    st.media_name.clear();
                }
                self.media_path = None;
                self.last_media_error = None;
                self.hub.audio.stop();
                self.last_custom = EffectKind::Paint;
                self.last_base = EffectKind::Paint;
            }
            mhub::CloudKind::Gif => {
                let path = gif_path.ok_or("GIF 素材路径缺失")?;
                let asset = media::load_media(path).map_err(|e| format!("载入云端 GIF 失败：{e}"))?;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                {
                    let mut st = self.hub.state.lock().unwrap();
                    st.effect = EffectKind::Image;
                    st.media = Some(Arc::new(asset));
                    st.media_name = name;
                    if !keep_brightness { st.brightness = 100; }
                    st.speed = 1.0;
                    st.rate = 60;
                    st.scale = 1.0;
                    st.saturation = 1.0;
                }
                self.media_path = Some(path.to_path_buf());
                self.last_media_error = None;
                self.hub.audio.stop();
                self.last_custom = EffectKind::Image;
                self.last_base = EffectKind::Image;
            }
        }
        self.cloud.preview_id = Some(draft.id);
        self.page = Page::Cloud;
        self.open_picker = None;
        Ok(())
    }

    fn cloud_preview(&mut self, card: &mhub::CloudCard) {
        if !card.available {
            let msg = card.decode_error.clone().unwrap_or_else(|| "该预设无法解码".into());
            self.toast = Some((format!("无法预览：{msg}"), Instant::now()));
            return;
        }
        let Some(draft) = card.draft.clone() else {
            self.toast = Some(("无法预览：卡片没有已解码的数据，请刷新列表".into(), Instant::now()));
            return;
        };
        let gif_path = if draft.kind == mhub::CloudKind::Gif {
            let path = self.cloud_gif_path(draft.id, draft.kind);
            if let Err(e) = mhub::write_gif(&draft, &self.model, &path) {
                self.toast = Some((format!("GIF 生成失败：{e}"), Instant::now()));
                return;
            }
            Some(path)
        } else {
            None
        };
        if let Err(e) = self.cloud_apply_draft_state(&draft, gif_path.as_deref(), false) {
            self.toast = Some((format!("无法预览：{e}"), Instant::now()));
            return;
        }
        // 「预览」跳到灯效页看真实键盘渲染；不写入我的场景，回到云端页仍可继续挑选。
        self.page = Page::Effects;
        self.toast = Some((
            format!("正在预览「{}」· 未写入我的场景 · 回云端社区可继续挑选", truncate(&draft.title, 16)),
            Instant::now(),
        ));
    }

    fn cloud_import(&mut self, card: &mhub::CloudCard) {
        if !card.available {
            let msg = card.decode_error.clone().unwrap_or_else(|| "该预设无法解码".into());
            self.toast = Some((format!("导入失败：{msg}"), Instant::now()));
            return;
        }
        let Some(draft) = card.draft.clone() else {
            self.toast = Some(("导入失败：卡片没有已解码的数据，请刷新列表".into(), Instant::now()));
            return;
        };
        let gif_path = if draft.kind == mhub::CloudKind::Gif {
            let path = self.cloud_gif_path(draft.id, draft.kind);
            if let Err(e) = mhub::write_gif(&draft, &self.model, &path) {
                self.toast = Some((format!("GIF 生成失败：{e}"), Instant::now()));
                return;
            }
            Some(path)
        } else {
            None
        };
        let mut candidate = self.scenes.clone();
        let target_idx = Self::cloud_target_index(&candidate, &draft);
        let existed = target_idx.is_some();
        let target_name = match target_idx {
            Some(idx) => candidate[idx].name.clone(),
            None => Self::cloud_unique_scene_name(&candidate, &draft),
        };
        let mut scene = self.cloud_scene_from_draft(&draft, gif_path.as_deref());
        scene.name = target_name;
        let mut dropped = None;
        if let Some(idx) = target_idx {
            // 更新同一云端预设时保留此前配置好的前台自动切换绑定。
            scene.auto_apps = candidate[idx].auto_apps.clone();
            candidate[idx] = scene;
        } else {
            candidate.push(scene);
            if candidate.len() > 6 {
                dropped = Some(candidate.remove(0).name);
            }
        }
        if let Err(e) = self.write_scenes(&candidate) {
            self.toast = Some((format!("导入失败：{e}"), Instant::now()));
            return;
        }
        self.scenes = candidate;
        let state_result = self.cloud_apply_draft_state(&draft, gif_path.as_deref(), false);
        let title = truncate(&draft.title, 16);
        let author = truncate(&draft.author, 12);
        let cloud_id = draft.id;
        self.toast = Some((
            match (state_result, existed, dropped) {
                (Err(e), _, _) => format!("已保存「{title}」#{cloud_id} @{author}，但预览失败：{e}"),
                (Ok(()), true, _) => format!("已更新场景「{title}」· 云端 #{cloud_id} @{author}"),
                (Ok(()), false, Some(old)) => format!(
                    "已导入「{title}」#{cloud_id} @{author}，自动替换最旧场景「{}」",
                    truncate(&old, 12)
                ),
                (Ok(()), false, None) => format!("已导入场景「{title}」· 云端 #{cloud_id} @{author}"),
            },
            Instant::now(),
        ));
    }

    fn pick_media(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("选择图片或 GIF")),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        this.load_media_path(&path);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn load_media_path(&mut self, path: &std::path::Path) {
        match media::load_media(path) {
            Ok(asset) => {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let frames = asset.frames.len();
                let animated = asset.animated;
                {
                    let mut st = self.hub.state.lock().unwrap();
                    st.media = Some(Arc::new(asset));
                    st.media_name = name.clone();
                    st.effect = EffectKind::Image;
                }
                self.media_path = Some(path.to_path_buf());
                self.last_media_error = None;
                self.page = Page::Effects;
                self.last_custom = EffectKind::Image;
                self.last_base = EffectKind::Image;
                self.open_picker = None;
                self.toast = Some((
                    format!(
                        "已载入 {name}（{frames} 帧{}）",
                        if animated { "" } else { " · 静态" }
                    ),
                    Instant::now(),
                ));
            }
            Err(e) => {
                self.last_media_error = Some(e.clone());
                self.toast = Some((format!("载入失败：{e}"), Instant::now()));
            }
        }
    }

    /// 自绘标题栏：左边是身份与状态，整条可拖动（Windows 自己处理拖动与双击最大化），
    /// 右边三个按钮是原生 caption 区域（最小化 / 最大化 / 关闭），所以贴边、悬停、
    /// 最大化后的贴靠布局都和系统窗口一致。
    fn title_bar(
        &self,
        connected: bool,
        state: &LightState,
        maximized: bool,
    ) -> impl IntoElement {
        let status = if connected {
            "已连接 · RAM ONLY"
        } else if state.running {
            "正在连接…"
        } else {
            "未接管 · 点右下角「开始输出」"
        };
        div()
            .id("app-titlebar")
            .h(px(TITLEBAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .bg(c(CHROME))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .id("titlebar-drag")
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .pl(px(18.))
                    .pr(px(14.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        // 内嵌进可执行文件：不再在运行时读取构建机的 CARGO_MANIFEST_DIR 源码路径。
                        img(Arc::new(Image::from_bytes(
                            ImageFormat::Png,
                            include_bytes!("../assets/nuphy-logo.png").to_vec(),
                        )))
                            .h(px(16.))
                            .w(px(57.)),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(c(LINE)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(mono("FIELD75 HE V2", 10.5, INK).font_weight(FontWeight::SEMIBOLD))
                            .child(mono("LIGHTING CONSOLE / LOCAL", 7.5, FAINT)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .w(px(6.))
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(c(if connected { MINT } else { 0xb7b3aa })),
                            )
                            .child(mono(status, 10., MUTED)),
                    )
                    .child(div().w(px(1.)).h(px(14.)).bg(c(LINE2)))
                    .child(mono("83 灯位 · 93 键帽", 9., FAINT)),
            )
            .child(self.caption_button(
                "caption-minimize",
                WindowControlArea::Min,
                div().w(px(10.)).h(px(1.)).bg(c(INK_SOFT)),
                false,
            ))
            .child(self.caption_button(
                "caption-maximize",
                WindowControlArea::Max,
                self.maximize_glyph(maximized),
                false,
            ))
            .child(self.caption_button(
                "caption-close",
                WindowControlArea::Close,
                div().text_size(px(11.)).child("✕"),
                true,
            ))
    }

    fn caption_button(
        &self,
        id: &'static str,
        area: WindowControlArea,
        glyph: impl IntoElement,
        danger: bool,
    ) -> Stateful<Div> {
        let button = div()
            .id(id)
            .w(px(CAPTION_BUTTON_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_color(c(INK_SOFT))
            .window_control_area(area)
            .child(glyph);
        if danger {
            button
                .hover(|s| s.bg(c(CORAL)).text_color(c(0xffffff)))
                .active(|s| s.bg(c(0xa32c14)).text_color(c(0xffffff)))
        } else {
            button
                .hover(|s| s.bg(c(0xd3cfc6)))
                .active(|s| s.bg(c(0xc7c3b9)))
        }
    }

    /// 最大化时显示「还原」的双层方框，否则是单层。
    fn maximize_glyph(&self, maximized: bool) -> Div {
        if maximized {
            div()
                .relative()
                .w(px(10.))
                .h(px(10.))
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .bottom(px(0.))
                        .w(px(7.))
                        .h(px(7.))
                        .border_1()
                        .border_color(c(INK_SOFT)),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(0.))
                        .top(px(0.))
                        .w(px(7.))
                        .h(px(7.))
                        .border_1()
                        .border_color(c(INK_SOFT))
                        .bg(c(CHROME)),
                )
        } else {
            div().w(px(9.)).h(px(9.)).border_1().border_color(c(INK_SOFT))
        }
    }

    fn sidebar(&self, state: &LightState, cx: &mut Context<Self>) -> Div {
        // 一级分区（参考 Hive 灯效页的分区：灯效 / 音乐律动 / 光影同步）
        let mut tabs = div().flex().flex_col().gap(px(1.));
        for page in Page::ALL {
            let active = self.page == page;
            let mut row = div()
                .id(format!("page-{}", page.num()))
                .debug_selector(move || format!("page-{}", page.num()))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(32.))
                .px(px(8.))
                .rounded(px(3.))
                .text_size(px(12.))
                .text_color(c(if active { 0xffffff } else { INK_SOFT }))
                .child(mono(page.num(), 8., if active { 0x9fe3d2 } else { FAINT }))
                .child(div().flex_1().child(page.title()))
                .child(mono(page.tag(), 7.5, if active { 0x9fe3d2 } else { FAINT }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.switch_page(page, cx);
                    cx.notify();
                }));
            if active {
                row = row.bg(c(INK)).hover(|s| s.bg(c(0x2a2a26)));
            } else {
                row = row.hover(|s| s.bg(ca(0x0000000a)));
            }
            tabs = tabs.child(row);
        }

        // 当前分区内的二级列表
        let (sub_title, sub_tag) = match self.page {
            Page::Effects => ("灯效", "EFFECTS"),
            Page::Music => ("选择灯效", "MUSIC"),
            Page::Sync => ("同步模式", "MODES"),
            Page::Cloud => ("数据源", "PUBLIC FEED"),
            Page::About => ("应用信息", "BUILD / UPDATES"),
            Page::Create => ("创作状态", "STUDIO"),
        };
        let mut list = div().flex().flex_col().gap(px(1.));
        match self.page {
            Page::Effects => {
                let mut last_group = "";
                for (nav_index, meta) in EFFECTS
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !is_audio(m.kind) && m.kind != EffectKind::Screen)
                {
                    if meta.group != last_group {
                        last_group = meta.group;
                        list = list.child(
                            div()
                                .mt(px(8.))
                                .mb(px(2.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(mono(meta.group, 8.5, FAINT))
                                .child(div().flex_1().h(px(1.)).bg(c(LINE2))),
                        );
                    }
                    let active = state.effect == meta.kind;
                    let kind = meta.kind;
                    let mut row = div()
                        .id(format!("nav-{nav_index}"))
                        .debug_selector(move || format!("nav-{nav_index}"))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(3.))
                        .text_size(px(11.5))
                        .text_color(c(if active { INK } else { INK_SOFT }))
                        .child(
                            div()
                                .w(px(10.))
                                .h(px(10.))
                                .rounded(px(2.))
                                .bg(c(swatch_color(kind))),
                        )
                        .child(meta.name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_effect(kind);
                            cx.notify();
                        }));
                    if active {
                        row = row
                            .bg(c(0xffffff))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().flex_1())
                            .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(c(MINT)));
                    } else {
                        row = row.hover(|s| s.bg(ca(0x0000000a)));
                    }
                    list = list.child(row);
                }
            }
            Page::Music => {
                for (nav_index, meta) in EFFECTS.iter().enumerate().filter(|(_, m)| is_audio(m.kind)) {
                    let active = state.effect == meta.kind;
                    let kind = meta.kind;
                    let mut row = div()
                        .id(format!("nav-{nav_index}"))
                        .debug_selector(move || format!("nav-{nav_index}"))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(3.))
                        .text_size(px(11.5))
                        .text_color(c(if active { INK } else { INK_SOFT }))
                        .child(
                            div()
                                .w(px(10.))
                                .h(px(10.))
                                .rounded(px(2.))
                                .bg(c(swatch_color(kind))),
                        )
                        .child(meta.name)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_effect(kind);
                            cx.notify();
                        }));
                    if active {
                        row = row
                            .bg(c(0xffffff))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().flex_1())
                            .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(c(MINT)));
                    } else {
                        row = row.hover(|s| s.bg(ca(0x0000000a)));
                    }
                    list = list.child(row);
                }
            }
            Page::Sync => {
                let modes = [
                    (SyncMode::Screen, "屏幕同步", "电影模式 · 主屏取色", 0x00a984u32),
                    (SyncMode::Game, "游戏联动", "游戏模式 · GSI / tosu", 0xff7828u32),
                ];
                for (idx, (mode, name, hint, swatch)) in modes.into_iter().enumerate() {
                    let active = self.sync_mode == mode;
                    let mut row = div()
                        .id(format!("sync-mode-{idx}"))
                        .debug_selector(move || format!("sync-mode-{idx}"))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(40.))
                        .px(px(8.))
                        .rounded(px(3.))
                        .text_color(c(if active { INK } else { INK_SOFT }))
                        .child(div().w(px(10.)).h(px(10.)).rounded(px(2.)).bg(c(swatch)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .flex_1()
                                .child(div().text_size(px(11.5)).child(name))
                                .child(div().text_size(px(8.5)).text_color(c(FAINT)).child(hint)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_sync_mode(mode);
                            cx.notify();
                        }));
                    if active {
                        row = row.bg(c(0xffffff)).font_weight(FontWeight::SEMIBOLD)
                            .child(div().w(px(5.)).h(px(5.)).rounded_full().bg(c(MINT)));
                    } else {
                        row = row.hover(|s| s.bg(ca(0x0000000a)));
                    }
                    list = list.child(row);
                }
            }
            Page::Cloud => {
                for (idx, name) in mhub::CLOUD_MODELS.iter().enumerate() {
                    let active = self.cloud.model == idx;
                    let mut row = div()
                        .id(format!("cloud-model-{idx}"))
                        .debug_selector(move || format!("cloud-model-{idx}"))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(29.))
                        .px(px(8.))
                        .rounded(px(3.))
                        .text_size(px(11.5))
                        .text_color(c(if active { INK } else { INK_SOFT }))
                        .child(
                            div()
                                .w(px(6.))
                                .h(px(6.))
                                .rounded_full()
                                .bg(c(if active { MINT } else { 0xd2cec5 })),
                        )
                        .child(div().flex_1().child(*name))
                        .child(mono(format!("{:02}", idx + 1), 7.5, FAINT))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cloud_select_model(idx);
                            cx.notify();
                        }));
                    if active {
                        row = row.bg(c(0xffffff)).font_weight(FontWeight::SEMIBOLD);
                    } else {
                        row = row.hover(|s| s.bg(ca(0x0000000a)));
                    }
                    list = list.child(row);
                }
                list = list.child(div().my(px(8.)).h(px(1.)).bg(c(LINE2)));
                for (kind, name, hint) in [
                    (mhub::CloudKind::Still, "静态灯光", "1002 · 逐键静态"),
                    (mhub::CloudKind::Gif, "GIF 灯效", "1003 · 逐帧动画"),
                ] {
                    let active = self.cloud.kind == kind;
                    let mut row = div()
                        .id(format!("cloud-kind-{}", kind.category2()))
                        .debug_selector(move || format!("cloud-kind-{}", kind.category2()))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(40.))
                        .px(px(8.))
                        .rounded(px(3.))
                        .text_color(c(if active { INK } else { INK_SOFT }))
                        .child(
                            div()
                                .w(px(10.))
                                .h(px(10.))
                                .rounded(px(2.))
                                .bg(c(match kind {
                                    mhub::CloudKind::Still => 0xff5a1f,
                                    mhub::CloudKind::Gif => 0x5b6cff,
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .flex_1()
                                .child(div().text_size(px(11.5)).child(name))
                                .child(div().text_size(px(8.5)).text_color(c(FAINT)).child(hint)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cloud_select_kind(kind);
                            cx.notify();
                        }));
                    if active {
                        row = row.bg(c(0xffffff)).font_weight(FontWeight::SEMIBOLD)
                            .child(if self.cloud.loading {
                                mono("…", 9., MINT)
                            } else {
                                mono("LIVE", 7.5, MINT)
                            });
                    } else {
                        row = row.hover(|s| s.bg(ca(0x0000000a)));
                    }
                    list = list.child(row);
                }
                list = list.child(
                    div()
                        .mt(px(10.))
                        .px(px(8.))
                        .text_size(px(8.5))
                        .text_color(c(FAINT))
                        .child("只读公开列表 · 匿名 · 不登录"),
                );
            }
            Page::About => {
                let status_color = match self.about.state {
                    UpdateUiState::UpToDate { .. } | UpdateUiState::Ready { .. } => MINT,
                    UpdateUiState::Available { .. } => 0xff5a1f,
                    UpdateUiState::Error { .. } => CORAL,
                    UpdateUiState::Checking | UpdateUiState::Downloading { .. } => 0x4f7dff,
                    _ => FAINT,
                };
                for (label, value, color) in [
                    ("当前版本", format!("v{}", updater::CURRENT_VERSION), INK),
                    (
                        "更新状态",
                        self.about.status_label().to_string(),
                        status_color,
                    ),
                    ("更新通道", "GitHub 正式版".to_string(), INK_SOFT),
                    ("程序架构", "Windows x64".to_string(), INK_SOFT),
                ] {
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(32.))
                            .px(px(8.))
                            .rounded(px(3.))
                            .bg(c(0xffffff))
                            .border_1()
                            .border_color(c(LINE2))
                            .mb(px(4.))
                            .child(mono(label, 9., MUTED))
                            .child(mono(value, 9., color).font_weight(FontWeight::SEMIBOLD)),
                    );
                }
                list = list.child(
                    div()
                        .mt(px(8.))
                        .px(px(8.))
                        .text_size(px(8.5))
                        .text_color(c(FAINT))
                        .child("只连接 GitHub 公开 Release · 不上传场景 / 键盘数据"),
                );
            }
            Page::Create => {
                let ai = self.ai.effective().is_some();
                let audio_on = self.hub.audio.snapshot().active;
                for (label, value, color) in [
                    ("生成脑", if ai { "AI 编导 · BYOK".to_string() } else { "本地灵感引擎".to_string() }, if ai { 0x4f7dff } else { MINT }),
                    ("目标", self.creative.mode.label().to_string(), INK_SOFT),
                    ("音乐画像", if audio_on { "正在分析" } else { "未采集" }.to_string(), if audio_on { MINT } else { FAINT }),
                    ("云端种子", format!("{} 条已载入", self.cloud.cards.len()), INK_SOFT),
                ] {
                    list = list.child(
                        div().flex().items_center().justify_between().h(px(32.)).px(px(8.)).rounded(px(3.))
                            .bg(c(0xffffff)).border_1().border_color(c(LINE2)).mb(px(4.))
                            .child(mono(label, 9., MUTED))
                            .child(mono(value, 8.5, color).font_weight(FontWeight::SEMIBOLD)),
                    );
                }
                list = list.child(
                    div().mt(px(8.)).px(px(8.)).text_size(px(8.5)).text_color(c(FAINT))
                        .child("在界面选常用 AI、填 Key、拉取可用模型并保存；密钥 DPAPI 加密。AI 只返回配方，不执行代码；未配置时用本地灵感引擎，结果确认后才应用。"),
                );
            }
        }

        div()
            .w(px(188.))
            .flex()
            .flex_col()
            .px(px(14.))
            .pt(px(18.))
            .pb(px(12.))
            .bg(c(PANEL))
            .border_r_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(10.))
                    .mb(px(2.))
                    .border_b_1()
                    .border_color(c(LINE))
                    .child(mono("功能分区", 10., INK_SOFT).font_weight(FontWeight::SEMIBOLD))
                    .child(mono("SECTIONS", 8., FAINT)),
            )
            .child(tabs)
            .child(div().my(px(10.)).h(px(1.)).bg(c(LINE2)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(2.))
                    .px(px(2.))
                    .child(mono(sub_title, 10., INK_SOFT).font_weight(FontWeight::SEMIBOLD))
                    .child(mono(sub_tag, 8., FAINT)),
            )
            .child(list)
            .child(div().flex_1())
            .child(
                div()
                    .id("sidebar-device")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mb(px(8.))
                    .px(px(6.))
                    .py(px(5.))
                    .mx(px(-6.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(0x0000000a)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_running();
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(c(if *self.hub.connected.lock().unwrap() { MINT } else { 0xb7b3aa })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(mono(
                                if *self.hub.connected.lock().unwrap() {
                                    "已连接"
                                } else if state.running {
                                    "正在连接…"
                                } else {
                                    "未接管"
                                },
                                10.,
                                MUTED,
                            ))
                            .child(mono(
                                if state.running {
                                    "点击交还键盘"
                                } else {
                                    "点击开始输出"
                                },
                                8.,
                                FAINT,
                            )),
                    ),
            )
            .child(
                div()
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(c(LINE2))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(mono("93 键帽 · 83 灯位（可点涂）", 8., FAINT))
                    .child(mono("G1–G8 / Vol- / ☀+ 无独立 RGB", 8., FAINT))
                    .child(mono("HID 0x19F5 / 0x6132", 8., FAINT)),
            )
    }

    fn readout(&self, value: impl Into<SharedString>, unit: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(28.))
                    .text_color(c(INK))
                    .child(value.into()),
            )
            .child(mono(unit, 7.5, FAINT))
    }

    fn keyboard(&self, state: &LightState, frame: &FrameSnapshot, cx: &mut Context<Self>) -> Div {
        let board_w = 820.0_f32;
        // 高度必须用模型真实的 bounds.height（7.56u，含 minY=-0.36 的偏移）；旧代码用 7.2u 会把底行顶出机壳。
        let bounds = &self.model.bounds;
        let board_h = board_w * bounds.height / bounds.width;
        let unit = board_w / bounds.width;
        let _ = state;

        let mut layer = div().relative().w(px(board_w)).h(px(board_h));
        for key in self.model.visible_keys() {
            let x = (key.x - self.model.bounds.min_x) * unit;
            let y = (key.y - self.model.bounds.min_y) * unit;
            let w = key.w * unit;
            let h = key.h * unit;
            let led = key.led.and_then(|i| frame.leds.get(i).copied());
            let base = if model::is_orange_key(&key.label) {
                [0xe8, 0x4a, 0x12]
            } else if model::is_white_key(&key.label) {
                [0xf1, 0xef, 0xe9]
            } else {
                [0x3a, 0x3c, 0x38]
            };
            let fill = match led {
                Some(color) => {
                    let t = if model::is_white_key(&key.label) { 0.09 } else { 0.34 };
                    blend(base, color, t)
                }
                None => base,
            };
            let label_color = if model::is_orange_key(&key.label) {
                0xfff4e8
            } else if model::is_white_key(&key.label) {
                0x56544e
            } else {
                0xd8d6cf
            };
            let mut el = div()
                .id(format!("key-{}", key.index))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px((w - 1.4).max(4.)))
                .h(px((h - 1.4).max(4.)))
                .rounded(px(4.))
                .bg(hex_rgb(fill))
                .border_1()
                .border_color(c(if key.led.is_none() { 0xb7b2a7 } else { 0x9a958a }))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px((unit * 0.17).clamp(5.0, 8.5)))
                .text_color(c(label_color))
                .child(key.label.clone());
            if key.led.is_none() {
                el = el
                    .opacity(0.42)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.toast = Some((
                                "该键没有独立 RGB，不能点涂（G1–G8 / Vol- / ☀+ 仅硬件功能键）".into(),
                                Instant::now(),
                            ));
                            cx.notify();
                        }),
                    );
            }
            if let Some(color) = led {
                el = el.child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .right(px(3.))
                        .bottom(px(2.))
                        .h(px(2.5))
                        .rounded(px(2.))
                        .bg(hex_rgb(color)),
                );
            }
            if let (Some(index), Some(led_index)) = (Some(key.index), key.led) {
                el = el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        // 先把锁放掉再调用 set_effect（它会再取一次 state），避免同一线程重入
                        let is_paint = {
                            let st = this.hub.state.lock().unwrap();
                            st.effect == EffectKind::Paint
                        };
                        if !is_paint {
                            this.set_effect(EffectKind::Paint);
                            this.toast = Some((
                                "已切到「手绘」：左键涂色，右键擦除".into(),
                                Instant::now(),
                            ));
                        }
                        let mut st = this.hub.state.lock().unwrap();
                        let color = st.color;
                        if let Some(slot) = st.custom.get_mut(led_index) {
                            *slot = color;
                        }
                        let _ = index;
                        cx.notify();
                    }),
                );
                // 右键擦除：涂回黑色（与网页版一致）
                el = el.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        let is_paint = {
                            let st = this.hub.state.lock().unwrap();
                            st.effect == EffectKind::Paint
                        };
                        if !is_paint {
                            this.set_effect(EffectKind::Paint);
                            this.toast = Some((
                                "已切到「手绘」并擦除该键（右键）".into(),
                                Instant::now(),
                            ));
                        }
                        let mut st = this.hub.state.lock().unwrap();
                        if let Some(slot) = st.custom.get_mut(led_index) {
                            *slot = [0, 0, 0];
                        }
                        cx.notify();
                    }),
                );
                el = el.cursor_pointer();
            }
            layer = layer.child(el);
        }

        div()
            .rounded(px(18.))
            .p(px(14.))
            .bg(c(0xdad6cd))
            .border_1()
            .border_color(c(0xb7b2a7))
            .child(layer)
    }

    fn gradient_bar(&self, state: &LightState) -> Div {
        let mut bar = div().relative().h(px(24.)).w_full().flex().rounded(px(2.)).overflow_hidden();
        for i in 0..40 {
            let t = i as f32 / 39.0;
            bar = bar.child(
                div()
                    .flex_1()
                    .h_full()
                    .bg(hex_rgb(blend(state.from, state.to, t))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            // 这条是「起点色 → 终点色」的色阶图例，不是方向图；实际角度方向由下方动态文案说明。
            // （旧版把 angle/360 当成指针位置画在色阶上、并写死“方向 左 → 右”，与输出不对应。）
            .child(bar)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(mono(format!("ANGLE {}°", state.angle as i32), 8.5, MUTED))
                    .child(mono(
                        format!("方向 {}", gradient_direction_label(state.angle)),
                        8.5,
                        MUTED,
                    )),
            )
    }

    fn tick_slider(&self, label: &str, value: f32, min: f32, max: f32, param: Param, cx: &mut Context<Self>) -> Div {
        let ticks = if matches!(param, Param::Direction) { 3 } else { 24 };
        let active = (((value - min) / (max - min)) * (ticks - 1) as f32).round() as usize;
        // 轨道每帧 prepaint 时记下自己的位置，供点击与拖动把鼠标 x 换算成数值。
        let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
        let bounds_canvas = bounds.clone();
        let bounds_down = bounds.clone();
        let bounds_drag = bounds.clone();
        let mut track = div()
            .id(format!("ticktrack-{param:?}"))
            // 测试用选择器（`cargo test --features snapshot` 里用 debug_bounds 定位滑块）。
            .debug_selector(move || format!("ticktrack-{param:?}"))
            .relative()
            .flex()
            .items_end()
            .gap(px(2.))
            // 轨道条本身 18px 高；整块 22px 都可以按下 / 拖动，手感比只点刻度条好。
            .h(px(22.))
            .flex_1()
            .child(
                canvas(
                    move |b, _window, _cx| bounds_canvas.set(b),
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .right(px(0.))
                .bottom(px(0.)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let b = bounds_down.get();
                    if b.size.width > px(0.) {
                        let frac = ((event.position.x - b.left()) / b.size.width).clamp(0.0, 1.0);
                        this.set_param(param, min + (max - min) * frac);
                        cx.notify();
                    }
                }),
            )
            // 拖出轨道范围也继续跟随指针：GPUI 的 on_drag + on_drag_move（与 gpui-base 的 Slider 同一做法）。
            .on_drag(SliderDrag { param }, |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<SliderDrag>, _window, cx| {
                    let Some(drag) = event.dragged_item().downcast_ref::<SliderDrag>() else {
                        return;
                    };
                    if drag.param != param {
                        return;
                    }
                    let b = bounds_drag.get();
                    if b.size.width > px(0.) {
                        let frac = ((event.event.position.x - b.left()) / b.size.width)
                            .clamp(0.0, 1.0);
                        this.set_param(param, min + (max - min) * frac);
                        cx.notify();
                    }
                }),
            );
        for i in 0..ticks {
            let on = i <= active;
            track = track.child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_end()
                    .justify_center()
                    .child(
                        div()
                            .w(px(5.))
                            .h(px(if on { 15. } else { 9. }))
                            .bg(c(if on { INK } else { LINE }))
                            .rounded(px(1.)),
                    ),
            );
        }
        let value_text = match param {
            Param::Speed => format!("{value:.1}"),
            Param::Brightness => format!("{}", value.round() as i32),
            Param::Rate => format!("{}", value.round() as i32),
            Param::Angle => format!("{}°", value.round() as i32),
            Param::Sensitivity
            | Param::BeatSens
            | Param::Scale
            | Param::Saturation
            | Param::ExpansionRange
            | Param::ExpansionSpeed
            | Param::RadiusScale => format!("{value:.2}"),
            Param::PetalCount => format!("{}", value.round() as i32),
            Param::Direction => ["上", "下", "双向"]
                [(value.round() as i32).clamp(0, 2) as usize]
                .to_string(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(9.))
            .mb(px(8.))
            .child(
                div()
                    .w(px(48.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(px(11.5))
                    .text_color(c(MUTED))
                    .child(label.to_string()),
            )
            .child(track)
            .child(div().w(px(36.)).flex_shrink_0().flex().justify_end().child(mono(value_text, 10., INK)))
    }

    fn color_swatches(&self, _state: &LightState, cx: &mut Context<Self>) -> Div {
        let endpoint = self.endpoint;
        let palette_slot = self.palette_slot.min(3);
        let mut grid = div().flex().flex_wrap().gap(px(6.)).mb(px(2.));
        for (i, color) in SWATCHES.iter().enumerate() {
            let idx = i;
            grid = grid.child(
                div()
                    .id(format!("swatch-{i}"))
                    .debug_selector(move || format!("swatch-{idx}"))
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(2.))
                    .bg(hex_rgb(*color))
                    .border_1()
                    .border_color(ca(0x00000018))
                    .hover(|s| s.border_color(c(INK)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut st = this.hub.state.lock().unwrap();
                        if uses_gradient(st.effect) {
                            if endpoint == Endpoint::From {
                                st.from = SWATCHES[idx];
                            } else {
                                st.to = SWATCHES[idx];
                            }
                        } else if st.effect == EffectKind::RadialSpread {
                            st.palette[palette_slot] = SWATCHES[idx];
                        } else if uses_single_color(st.effect) {
                            st.color = SWATCHES[idx];
                        }
                        drop(st);
                        if this.color.open {
                            this.sync_color_picker_from_target(window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        grid
    }

    fn color_input_box(
        &self,
        entity: &Entity<InputState>,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let focused = entity.read(cx).focus_handle(cx).is_focused(window);
        div()
            .debug_selector(move || format!("color-input-{name}"))
            .flex()
            .items_center()
            .h(px(28.))
            .px(px(8.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(if focused { MINT } else { LINE }))
            .bg(c(0xffffff))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .text_size(px(10.5))
                    .text_color(c(INK))
                    .child(Input::new(entity)),
            )
    }

    /// 任意取色滑条：25 个渐变色格 + 高亮标记；点击或拖出轨道都按指针位置连续取值。
    fn color_slider_row(&self, channel: ColorChannel, cx: &mut Context<Self>) -> Div {
        const CELLS: usize = 25;
        let hsv = self.color.hsv;
        let rgb = self.color.rgb;
        let mut colors = Vec::with_capacity(CELLS);
        for i in 0..CELLS {
            let t = i as f32 / (CELLS - 1) as f32;
            colors.push(match channel {
                ColorChannel::H => hsv_to_rgb([t * 360.0, 1.0, 1.0]),
                ColorChannel::S => hsv_to_rgb([hsv[0], t, 1.0]),
                ColorChannel::V => hsv_to_rgb([hsv[0], hsv[1], t]),
                ColorChannel::R => [((t * 255.0).round() as u8), rgb[1], rgb[2]],
                ColorChannel::G => [rgb[0], (t * 255.0).round() as u8, rgb[2]],
                ColorChannel::B => [rgb[0], rgb[1], (t * 255.0).round() as u8],
            });
        }
        let (label, value_text, fraction) = match channel {
            ColorChannel::H => ("色相 H", format!("{}°", hsv[0].round() as i32), hsv[0] / 360.0),
            ColorChannel::S => ("饱和 S", format!("{}%", (hsv[1] * 100.0).round() as i32), hsv[1]),
            ColorChannel::V => ("明度 V", format!("{}%", (hsv[2] * 100.0).round() as i32), hsv[2]),
            ColorChannel::R => ("红 R", rgb[0].to_string(), rgb[0] as f32 / 255.0),
            ColorChannel::G => ("绿 G", rgb[1].to_string(), rgb[1] as f32 / 255.0),
            ColorChannel::B => ("蓝 B", rgb[2].to_string(), rgb[2] as f32 / 255.0),
        };
        let frac = fraction.clamp(0.0, 1.0);
        let active = (frac * (CELLS - 1) as f32).round() as usize;
        let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
        let bounds_canvas = bounds.clone();
        let bounds_down = bounds.clone();
        let bounds_drag = bounds.clone();
        let mut track = div()
            .id(format!("color-track-{channel:?}"))
            .debug_selector(move || format!("color-track-{channel:?}"))
            .relative()
            .flex()
            .h(px(22.))
            .flex_1()
            .rounded(px(2.))
            .overflow_hidden()
            .border_1()
            .border_color(c(LINE))
            .child(
                canvas(
                    move |b, _window, _cx| bounds_canvas.set(b),
                    |_, _, _, _| {},
                )
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .right(px(0.))
                .bottom(px(0.)),
            );
        for (i, col) in colors.iter().enumerate() {
            let mut cell = div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hex_rgb(*col));
            if i == active {
                let luma = (col[0] as u32 * 299 + col[1] as u32 * 587 + col[2] as u32 * 114) / 1000;
                let mark = if luma > 135 { INK } else { 0xffffff };
                let rim = if mark == INK { 0xffffff } else { INK };
                cell = cell.child(
                    div()
                        .w(px(6.))
                        .h(px(18.))
                        .rounded(px(2.))
                        .bg(c(mark))
                        .border_1()
                        .border_color(c(rim)),
                );
            }
            track = track.child(cell);
        }
        track = track
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let b = bounds_down.get();
                    if b.size.width > px(0.) {
                        let frac = ((event.position.x - b.left()) / b.size.width).clamp(0.0, 1.0);
                        this.set_color_channel(channel, frac, window, cx);
                    }
                }),
            )
            .on_drag(ColorSliderDrag { channel }, |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ColorSliderDrag>, window, cx| {
                    let Some(drag) = event.dragged_item().downcast_ref::<ColorSliderDrag>() else {
                        return;
                    };
                    if drag.channel != channel {
                        return;
                    }
                    let b = bounds_drag.get();
                    if b.size.width > px(0.) {
                        let frac = ((event.event.position.x - b.left()) / b.size.width).clamp(0.0, 1.0);
                        this.set_color_channel(channel, frac, window, cx);
                    }
                }),
            );
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mb(px(6.))
            .child(
                div()
                    .w(px(47.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(px(10.))
                    .text_color(c(MUTED))
                    .child(label),
            )
            .child(track)
            .child(
                div()
                    .w(px(38.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(mono(value_text, 9.5, INK)),
            )
    }

    /// 颜色区下方的任意取色入口 + 展开面板。十六进制和 RGB 文本框随时可用；
    /// 滑条可在 HSV（色相 / 饱和 / 明度）与 RGB 三通道之间切换。
    fn color_picker_controls(
        &self,
        state: &LightState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.color.open;
        let active = self.picker_color_for_state(state).unwrap_or(self.color.rgb);
        let target_hint = if state.effect == EffectKind::RadialSpread {
            format!("调色槽 {}", self.palette_slot.min(3) + 1)
        } else if uses_gradient(state.effect) {
            match self.endpoint {
                Endpoint::From => "渐变起点".to_string(),
                Endpoint::To => "渐变终点".to_string(),
            }
        } else if state.effect == EffectKind::Paint {
            "手绘画笔".to_string()
        } else {
            "当前颜色".to_string()
        };
        let mut wrap = div().flex().flex_col().mt(px(8.));
        wrap = wrap.child(
            div()
                .id("color-picker-toggle")
                .debug_selector(|| "color-picker-toggle".to_string())
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(34.))
                .px(px(8.))
                .rounded(px(3.))
                .border_1()
                .border_color(c(if open { MINT } else { LINE }))
                .bg(c(if open { 0xffffff } else { PANEL }))
                .cursor_pointer()
                .hover(|s| s.bg(c(0xffffff)))
                .child(div().w(px(20.)).h(px(20.)).rounded(px(2.)).bg(hex_rgb(active)).border_1().border_color(ca(0x00000022)))
                .child(text_of("任意取色", 10.5, INK, FontWeight::MEDIUM))
                .child(mono("HSV · HEX · RGB", 8., FAINT))
                .child(div().flex_1())
                .child(mono(if open { "收起" } else { "展开" }, 8.5, MUTED))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.color.open = !this.color.open;
                    if this.color.open {
                        this.sync_color_picker_from_target(window, cx);
                    }
                    cx.notify();
                })),
        );
        if !open {
            return wrap;
        }

        let rgb = self.color.rgb;
        let mut panel = div()
            .id("color-picker-panel")
            .debug_selector(|| "color-picker-panel".to_string())
            .flex()
            .flex_col()
            .gap(px(8.))
            .mt(px(6.))
            .p(px(10.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(LINE2))
            .bg(c(0xf1efe9));

        // 当前预览 + HEX 文本输入
        let hex_box = self.color_input_box(&self.color.hex_input, "hex", window, cx);
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .child(div().w(px(42.)).h(px(34.)).flex_shrink_0().rounded(px(3.)).bg(hex_rgb(rgb)).border_1().border_color(ca(0x00000022)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(mono(format!("{target_hint} · HEX"), 8., FAINT))
                        .child(hex_box),
                ),
        );

        // RGB 三个十进制输入框常驻，任何滑条模式下都能直接输入精确 RGB888。
        let r_box = self.color_input_box(&self.color.r_input, "r", window, cx);
        let g_box = self.color_input_box(&self.color.g_input, "g", window, cx);
        let b_box = self.color_input_box(&self.color.b_input, "b", window, cx);
        panel = panel.child(
            div()
                .flex()
                .gap(px(6.))
                .child(div().flex_1().flex().flex_col().gap(px(3.)).child(mono("R", 8., FAINT)).child(r_box))
                .child(div().flex_1().flex().flex_col().gap(px(3.)).child(mono("G", 8., FAINT)).child(g_box))
                .child(div().flex_1().flex().flex_col().gap(px(3.)).child(mono("B", 8., FAINT)).child(b_box)),
        );

        // HSV / RGB 滑条模型切换
        let mut tabs = div().flex().gap(px(5.)).items_center();
        for (model, label, tip) in [
            (ColorModel::Hsv, "HSV", "色相 · 饱和度 · 明度"),
            (ColorModel::Rgb, "RGB", "红 · 绿 · 蓝通道"),
        ] {
            let active_model = self.color.model == model;
            tabs = tabs.child(
                div()
                    .id(format!("color-tab-{label}"))
                    .debug_selector(move || format!("color-tab-{label}"))
                    .h(px(25.))
                    .px(px(12.))
                    .rounded(px(2.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .bg(c(if active_model { INK } else { 0xffffff }))
                    .border_1()
                    .border_color(c(if active_model { INK } else { LINE }))
                    .child(mono(label, 9., if active_model { 0xffffff } else { MUTED }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color.model = model;
                        cx.notify();
                    })),
            );
            tabs = tabs.child(mono(tip, 8., FAINT));
            if model == ColorModel::Hsv {
                tabs = tabs.child(div().flex_1());
            }
        }
        panel = panel.child(tabs);
        match self.color.model {
            ColorModel::Hsv => {
                panel = panel
                    .child(self.color_slider_row(ColorChannel::H, cx))
                    .child(self.color_slider_row(ColorChannel::S, cx))
                    .child(self.color_slider_row(ColorChannel::V, cx));
            }
            ColorModel::Rgb => {
                panel = panel
                    .child(self.color_slider_row(ColorChannel::R, cx))
                    .child(self.color_slider_row(ColorChannel::G, cx))
                    .child(self.color_slider_row(ColorChannel::B, cx));
            }
        }
        if let Some(err) = self.color.error {
            panel = panel.child(mono(err, 8.5, CORAL));
        } else {
            panel = panel.child(mono("HEX / RGB 输入合法即生效；Enter 或失焦会规范化。", 8., FAINT));
        }
        wrap.child(panel)
    }

    /// 输入 / 输出设备选择器：点击展开下拉列表，列表用 deferred 画在后续内容之上。
    fn device_row(&self, kind: PickerKind, cx: &mut Context<Self>) -> Div {
        let (label, selected, devices) = match kind {
            PickerKind::Input => ("输入设备", self.audio_input.clone(), self.audio_inputs.clone()),
            PickerKind::Output => ("输出设备", self.audio_output.clone(), self.audio_outputs.clone()),
        };
        let current = selected
            .as_ref()
            .and_then(|id| devices.iter().find(|d| &d.id == id))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "跟随系统默认".to_string());
        let open = self.open_picker == Some(kind);
        let id_str = match kind {
            PickerKind::Input => "pick-input",
            PickerKind::Output => "pick-output",
        };
        let mut row = div().relative().flex().items_center().gap(px(8.)).mb(px(4.));
        row = row
            .child(div().w(px(42.)).text_size(px(10.)).text_color(c(MUTED)).child(label.to_string()))
            .child(
                div()
                    .id(id_str)
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(if open { INK } else { LINE }))
                    .bg(c(CARD))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .px(px(8.))
                    .child(mono(truncate(&current, 18), 9.5, INK_SOFT))
                    .child(mono(if open { "▴" } else { "▾" }, 8., FAINT))
                    .hover(|s| s.bg(c(0xf2efe9)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.open_picker == Some(kind) {
                            this.open_picker = None;
                        } else {
                            this.refresh_devices(kind);
                            this.open_picker = Some(kind);
                        }
                        cx.notify();
                    })),
            );
        if open {
            let mut list = div()
                .id(format!("{id_str}-list"))
                .absolute()
                .top(px(30.))
                .left(px(0.))
                .right(px(0.))
                .max_h(px(182.))
                .bg(c(CARD))
                .border_1()
                .border_color(c(LINE))
                .rounded(px(3.))
                .flex()
                .flex_col()
                .py(px(2.))
                .overflow_y_scroll();
            list = list.child(
                div()
                    .id(format!("{id_str}-follow"))
                    .h(px(26.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.))
                    .text_color(c(if selected.is_none() { INK } else { INK_SOFT }))
                    .hover(|s| s.bg(ca(0x0000000a)))
                    .child("跟随系统默认")
                    .child(mono(if selected.is_none() { "✓" } else { "" }, 9., MINT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_audio_device(kind, None);
                        this.open_picker = None;
                        cx.notify();
                    })),
            );
            if devices.is_empty() {
                list = list.child(
                    div()
                        .h(px(26.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_size(px(10.))
                        .text_color(c(FAINT))
                        .child("没有检测到设备"),
                );
            }
            for (i, dev) in devices.iter().enumerate() {
                let dev_id = dev.id.clone();
                let name = truncate(&dev.name, 22);
                let is_sel = selected.as_deref() == Some(dev.id.as_str());
                let tag = match (dev.is_default, is_sel) {
                    (true, true) => "默认 ✓",
                    (true, false) => "默认",
                    (false, true) => "✓",
                    (false, false) => "",
                };
                list = list.child(
                    div()
                        .id(format!("{id_str}-{i}"))
                        .h(px(26.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .text_size(px(10.))
                        .text_color(c(if is_sel { INK } else { INK_SOFT }))
                        .hover(|s| s.bg(ca(0x0000000a)))
                        .child(name)
                        .child(mono(tag, 8.5, MINT))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_audio_device(kind, Some(dev_id.clone()));
                            this.open_picker = None;
                            cx.notify();
                        })),
                );
            }
            row = row.child(deferred(list));
        }
        row
    }

    fn inspector(
        &self,
        state: &LightState,
        frame: &FrameSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // 「光影同步 → 游戏联动」是独立页面：只有这一页显示游戏联动控制，别的效果页不再重复出现。
        if self.page == Page::Sync && self.sync_mode == SyncMode::Game {
            return self.game_inspector(cx);
        }
        let audio_mode = is_audio(state.effect);
        let is_image = state.effect == EffectKind::Image;
        let is_screen = state.effect == EffectKind::Screen;
        // 中心扩散用 4 色调色板（Hive centerColor0..3），其余用起点/终点双色。
        let palette_mode = audio_mode && state.effect == EffectKind::RadialSpread;
        // 只给真正读取颜色的效果显示颜色区：彩虹 / 星光的颜色由算法生成，不在这里显示死色板。
        // 渐变 / 律动频谱 / 烟花 / 星芒用 from→to；中心扩散用可编辑 4 色板；单色拾取见 uses_single_color。
        let show_color = uses_gradient(state.effect) || palette_mode || uses_single_color(state.effect);
        let mut body = div().flex().flex_col();

        // 颜色
        if show_color {
            let mut color_section = div().flex().flex_col().flex_none().pb(px(12.)).mb(px(12.)).border_b_1().border_color(c(LINE2));
            color_section = color_section.child(
                div()
                    .flex()
                    .justify_between()
                    .mb(px(10.))
                    .child(text_of("颜色", 12., INK, FontWeight::SEMIBOLD))
                    .child(mono("COLOR", 9., FAINT)),
            );
            if palette_mode {
                // 中心扩散的 4 色调色板（Hive 原色：红 / 紫 / 黄 / 绿）：点色块选槽位，再点下方色板替换。
                let selected_slot = self.palette_slot.min(3);
                let mut row = div().flex().gap(px(6.)).mb(px(6.));
                for (i, col) in state.palette.iter().enumerate() {
                    let is_sel = i == selected_slot;
                    row = row.child(
                        div()
                            .id(format!("palette-slot-{i}"))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(3.))
                            .p(px(3.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(if is_sel { c(MINT) } else { ca(0x00000000) })
                            .cursor_pointer()
                            .child(div().w(px(30.)).h(px(24.)).rounded(px(3.)).bg(hex_rgb(*col)))
                            .child(mono(format!("{}", i + 1), 7.5, if is_sel { MINT } else { FAINT }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.palette_slot = i;
                                if this.color.open {
                                    this.sync_color_picker_from_target(window, cx);
                                }
                                cx.notify();
                            })),
                    );
                }
                color_section = color_section
                    .child(row)
                    .child(
                        div()
                            .mb(px(8.))
                            .child(mono("4 色调色板：先点上方槽位，再用色板或下方任意取色器替换", 8., FAINT)),
                    )
                    .child(self.color_swatches(state, cx));
            } else if uses_gradient(state.effect) {
                color_section = color_section
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .mb(px(10.))
                            .child(
                                div()
                                    .id("chip-from")
                                    .debug_selector(|| "chip-from".to_string())
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .flex_1()
                                    .p(px(4.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(if self.endpoint == Endpoint::From { c(MINT) } else { ca(0x00000000) })
                                    .child(div().w(px(30.)).h(px(26.)).rounded(px(3.)).bg(hex_rgb(state.from)))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(mono("起点", 8.5, FAINT))
                                            .child(mono(engine::hex(state.from), 9., MUTED)),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.endpoint = Endpoint::From;
                                        if this.color.open {
                                            this.sync_color_picker_from_target(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("chip-to")
                                    .debug_selector(|| "chip-to".to_string())
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .flex_1()
                                    .p(px(4.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(if self.endpoint == Endpoint::To { c(MINT) } else { ca(0x00000000) })
                                    .child(div().w(px(30.)).h(px(26.)).rounded(px(3.)).bg(hex_rgb(state.to)))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child(mono("终点", 8.5, FAINT))
                                            .child(mono(engine::hex(state.to), 9., MUTED)),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.endpoint = Endpoint::To;
                                        if this.color.open {
                                            this.sync_color_picker_from_target(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
                if state.effect == EffectKind::Gradient {
                    color_section = color_section
                        .child(self.gradient_bar(state))
                        .child(self.tick_slider("角度", state.angle, 0.0, 360.0, Param::Angle, cx));
                }
                color_section = color_section.child(self.color_swatches(state, cx));
            } else {
                color_section = color_section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .mb(px(10.))
                        .child(div().w(px(34.)).h(px(30.)).rounded(px(3.)).bg(hex_rgb(state.color)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(mono("当前颜色", 8.5, FAINT))
                                .child(mono(engine::hex(state.color), 9.5, MUTED)),
                        ),
                );
                color_section = color_section.child(self.color_swatches(state, cx));
            }
            color_section = color_section.child(self.color_picker_controls(state, window, cx));
            body = body.child(color_section);
        }

        // 参数
        let mut params = div().flex().flex_col().flex_none().pb(px(12.)).mb(px(12.)).border_b_1().border_color(c(LINE2));
        params = params.child(
            div()
                .flex()
                .justify_between()
                .mb(px(9.))
                .child(text_of("参数", 12., INK, FontWeight::SEMIBOLD))
                .child(mono("PARAMETER", 9., FAINT)),
        );
        params = params.child(self.tick_slider("亮度", state.brightness as f32, 0.0, 100.0, Param::Brightness, cx));
        if is_image {
            // 没有素材时缩放 / 饱和 / 速度都没有作用对象；静态图也没有时间轴，速度只在多帧 GIF 显示。
            if let Some(asset) = &state.media {
                params = params.child(self.tick_slider("缩放", state.scale, 0.5, 2.0, Param::Scale, cx));
                params = params.child(self.tick_slider("饱和", state.saturation, 0.0, 1.8, Param::Saturation, cx));
                if asset.animated {
                    params = params.child(self.tick_slider("速度", state.speed, 0.2, 4.0, Param::Speed, cx));
                }
            }
        } else if is_screen {
            params = params.child(self.tick_slider("饱和", state.saturation, 0.0, 1.8, Param::Saturation, cx));
        } else if audio_mode {
            // 每套音频效果只显示自己的 Hive 参数（sensitivity / expansionRange / expansionSpeed /
            // radiusScale / petalCount / direction / speed）。
            match state.effect {
                EffectKind::RhythmSpectrum => {
                    params = params.child(self.tick_slider("灵敏度", state.sensitivity, 0.2, 3.0, Param::Sensitivity, cx));
                    params = params.child(self.tick_slider("节拍", state.beat_sens, 0.2, 3.0, Param::BeatSens, cx));
                    params = params.child(self.tick_slider("方向", state.direction as f32, 0.0, 2.0, Param::Direction, cx));
                }
                EffectKind::RadialSpread => {
                    params = params.child(self.tick_slider("灵敏度", state.sensitivity, 0.2, 3.0, Param::Sensitivity, cx));
                    params = params.child(self.tick_slider("范围", state.expansion_range, 0.2, 2.0, Param::ExpansionRange, cx));
                    params = params.child(self.tick_slider("扩散速度", state.expansion_speed, 0.2, 3.0, Param::ExpansionSpeed, cx));
                }
                EffectKind::FireworkBurst => {
                    params = params.child(self.tick_slider("节拍", state.beat_sens, 0.2, 3.0, Param::BeatSens, cx));
                    params = params.child(self.tick_slider("灵敏度", state.sensitivity, 0.2, 3.0, Param::Sensitivity, cx));
                    params = params.child(self.tick_slider("半径", state.radius_scale, 0.3, 1.8, Param::RadiusScale, cx));
                    params = params.child(self.tick_slider("扩散速度", state.expansion_speed, 0.2, 3.0, Param::ExpansionSpeed, cx));
                }
                EffectKind::StarlightPulse => {
                    params = params.child(self.tick_slider("灵敏度", state.sensitivity, 0.2, 3.0, Param::Sensitivity, cx));
                    params = params.child(self.tick_slider("节拍", state.beat_sens, 0.2, 3.0, Param::BeatSens, cx));
                    params = params.child(self.tick_slider("花瓣", state.petal_count, 2.0, 16.0, Param::PetalCount, cx));
                    params = params.child(self.tick_slider("速度", state.speed, 0.2, 4.0, Param::Speed, cx));
                }
                EffectKind::BassTiles
                | EffectKind::Spotlights
                | EffectKind::NeonMatrix
                | EffectKind::HeartPulse
                | EffectKind::ConcentricRipple
                | EffectKind::SoundWings
                | EffectKind::LightningBolt
                | EffectKind::LaserBeams
                | EffectKind::NeonCity
                | EffectKind::RhythmRunway
                | EffectKind::LiquidMetal => {
                    params = params.child(self.tick_slider("灵敏度", state.sensitivity, 0.2, 3.0, Param::Sensitivity, cx));
                    params = params.child(self.tick_slider("节拍", state.beat_sens, 0.2, 3.0, Param::BeatSens, cx));
                    params = params.child(self.tick_slider("速度", state.speed, 0.2, 4.0, Param::Speed, cx));
                }
                _ => {}
            }
        } else if uses_speed(state.effect) {
            params = params.child(self.tick_slider("速度", state.speed, 0.2, 4.0, Param::Speed, cx));
        }
        params = params.child(self.tick_slider("帧率", state.rate as f32, 20.0, 60.0, Param::Rate, cx));
        body = body.child(params);

        // 图片 / GIF
        if is_image {
            let mut media_box = div()
                .flex()
                .flex_col()
                .flex_none()
                .pb(px(12.))
                .mb(px(12.))
                .border_b_1()
                .border_color(c(LINE2));
            media_box = media_box.child(
                div()
                    .flex()
                    .justify_between()
                    .mb(px(9.))
                    .child(text_of("图片 / GIF", 12., INK, FontWeight::SEMIBOLD))
                    .child(mono("MEDIA", 9., FAINT)),
            );
            let name = if state.media_name.is_empty() {
                "未选择文件".to_string()
            } else {
                truncate(&state.media_name, 28)
            };
            media_box = media_box.child(div().text_size(px(11.)).text_color(c(INK_SOFT)).child(name));
            if let Some(err) = &self.last_media_error {
                media_box = media_box.child(
                    div().mt(px(5.)).text_size(px(10.)).text_color(c(CORAL)).child(err.clone()),
                );
            }
            if let Some(asset) = &state.media {
                media_box = media_box.child(
                    div().mt(px(4.)).child(mono(
                        format!(
                            "{} 帧 · {}×{} · {} ms{}",
                            asset.frames.len(),
                            asset.frames[0].w,
                            asset.frames[0].h,
                            asset.total_ms,
                            if asset.animated { "" } else { " · 静态" }
                        ),
                        8.5,
                        FAINT,
                    )),
                );
            }
            media_box = media_box.child(
                div()
                    .id("media-choose")
                    .h(px(30.))
                    .mt(px(9.))
                    .rounded(px(3.))
                    .bg(c(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .text_color(c(0xffffff))
                    .child("选择图片 / GIF…")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_media(cx))),
            );
            media_box = media_box.child(
                div()
                    .mt(px(6.))
                    .child(mono("PNG / JPG / BMP / GIF · 按 83 个键灯采样", 8., FAINT))
                    .child(mono("未选素材不显示缩放 / 饱和 / 速度；静态图不显示速度", 8., FAINT)),
            );
            body = body.child(media_box);
        }

        // 屏幕同步
        if is_screen {
            let mut screen_box = div()
                .flex()
                .flex_col()
                .flex_none()
                .pb(px(12.))
                .mb(px(12.))
                .border_b_1()
                .border_color(c(LINE2));
            screen_box = screen_box.child(
                div()
                    .flex()
                    .justify_between()
                    .mb(px(8.))
                    .child(text_of("屏幕同步", 12., INK, FontWeight::SEMIBOLD))
                    .child(mono("AMBIENT", 9., FAINT)),
            );
            screen_box = screen_box.child(div().text_size(px(10.5)).text_color(c(MUTED)).child(
                "实时采集主屏幕（160×90 缩略图）映射到各灯位；只读桌面，不接触游戏进程。",
            ));
            if let Some(e) = self.hub.screen_error.lock().unwrap().clone() {
                screen_box = screen_box.child(div().mt(px(6.)).child(mono(e, 9., CORAL)));
            }
            body = body.child(screen_box);
        }

        // 音频
        if audio_mode {
            let mut audio_box = div()
                .flex()
                .flex_col()
                .flex_none()
                .p(px(8.))
                .mb(px(10.))
                .bg(c(CARD))
                .border_1()
                .border_color(c(LINE2))
                .rounded(px(3.));
            audio_box = audio_box.child(
                div()
                    .flex()
                    .justify_between()
                    .mb(px(4.))
                    .child(text_of("音频监视", 10.5, MUTED, FontWeight::NORMAL))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .w(px(5.))
                                    .h(px(5.))
                                    .rounded_full()
                                    .bg(c(if frame.audio.active { MINT_BRIGHT } else { 0xb7b3aa })),
                            )
                            .child(mono(frame.audio.source.label(), 8.5, MINT)),
                    ),
            );
            audio_box = audio_box.child(self.audio_visual(state, frame));
            audio_box = audio_box.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .mt(px(4.))
                    .child(mono(format!("LEVEL {:02}", (frame.audio.level * 100.0) as i32), 8.5, MUTED))
                    .child(mono(format!("BASS {:02}", (frame.audio.bass * 100.0) as i32), 8.5, MUTED))
                    .child(mono(format!("RESP {:02}", (frame.audio.expansion_level * 100.0) as i32), 8.5, MUTED))
                    .child(
                        div()
                            .ml(px(2.))
                            .px(px(5.))
                            .rounded(px(2.))
                            .bg(if frame.audio.beat_strength > 0.35 { c(MINT) } else { ca(0x00000000) })
                            .border_1()
                            .border_color(c(LINE2))
                            .child(mono(
                                format!("BEAT {:02}", (frame.audio.beat_strength * 100.0) as i32),
                                8.,
                                if frame.audio.beat_strength > 0.35 { 0xffffff } else { FAINT },
                            )),
                    ),
            );
            audio_box = audio_box.child(
                div()
                    .flex()
                    .flex_col()
                    .mt(px(8.))
                    .child(self.device_row(PickerKind::Input, cx))
                    .child(self.device_row(PickerKind::Output, cx)),
            );

            let active_input = frame.audio.active && frame.audio.source == AudioSource::Mic;
            let active_output = frame.audio.active && frame.audio.source == AudioSource::System;
            let mut buttons = div().flex().gap(px(6.)).mt(px(8.)).child(
                div()
                    .id("audio-mic")
                    .flex_1()
                    .h(px(28.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(if active_input { MINT } else { LINE }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(c(if active_input { MINT } else { INK_SOFT }))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(0x0000000a)))
                    .child("麦克风")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_audio_source(AudioMode::Mic);
                        cx.notify();
                    })),
            );
            buttons = buttons.child(
                div()
                    .id("audio-sys")
                    .flex_1()
                    .h(px(28.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(if active_output { MINT } else { LINE }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(c(if active_output { MINT } else { INK_SOFT }))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(0x0000000a)))
                    .child("系统声音")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.select_audio_source(AudioMode::System);
                        cx.notify();
                    })),
            );
            buttons = buttons.child(
                div()
                    .id("audio-stop")
                    .w(px(40.))
                    .h(px(28.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(LINE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(c(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.bg(ca(0x0000000a)))
                    .child("停")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_audio_source();
                        cx.notify();
                    })),
            );
            audio_box = audio_box.child(buttons);
            let audio_error = self.hub.audio.last_error();
            if let Some(err) = audio_error {
                audio_box = audio_box.child(
                    div()
                        .mt(px(6.))
                        .text_size(px(9.))
                        .text_color(c(CORAL))
                        .child(format!("音频采集不可用：{err}")),
                );
            } else if !frame.audio.active {
                let hint = if self.desired_audio.is_none() {
                    "尚未选择音频源：点上方「麦克风」或「系统声音」开始采集"
                } else if !state.running {
                    "已记住音频源；点右下角「开始输出」会自动恢复采集（也可直接点上方来源预览）"
                } else {
                    "正在打开音频源… 若一直待命，请检查设备或重新点「麦克风 / 系统声音」"
                };
                audio_box = audio_box.child(
                    div().mt(px(6.)).text_size(px(9.)).text_color(c(MUTED)).child(hint),
                );
            }
            audio_box = audio_box.child(
                div()
                    .mt(px(6.))
                    .child(mono("设备默认跟随系统；点设备名可换输入 / 输出源", 8., FAINT)),
            );
            body = body.child(audio_box);
        }

        // 场景
        let mut scenes = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(10.))
            .mb(px(8.))
            .border_b_1()
            .border_color(c(LINE2));
        scenes = scenes.child(
            div()
                .flex()
                .justify_between()
                .mb(px(8.))
                .child(text_of("我的场景", 12., INK, FontWeight::SEMIBOLD))
                .child(mono("SCENES", 9., FAINT)),
        );
        let auto_enabled = self.auto.enabled;
        let recent_state = self.auto_recent_snapshot();
        let bind_target = self.auto_binding_target();
        let auto_status = if !auto_enabled {
            "开启后：切到绑定应用自动换场景；离开恢复（手动改过则保留）".to_string()
        } else if self.auto.active_app.is_empty() {
            "等待外部前台应用…（切到目标应用停留约 0.7 秒）".to_string()
        } else if let Some(name) = &self.auto.applied_name {
            let manual =
                light_settings_signature(&self.state()) != self.auto.applied_sig;
            format!(
                "前台 {} →「{}」{}",
                truncate(&self.auto.active_app, 20),
                truncate(name, 15),
                if manual { " · 手动修改已保留" } else { "" }
            )
        } else {
            format!("前台 {} · 未匹配绑定", truncate(&self.auto.active_app, 22))
        };
        let toggle_style_bg = if auto_enabled { 0xe3f3ed } else { PANEL };
        let toggle_style_fg = if auto_enabled { 0x006f58 } else { INK_SOFT };
        let mut auto_panel = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .mb(px(8.))
            .p(px(8.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(if auto_enabled { 0xbfe3d7 } else { LINE2 }))
            .bg(c(CARD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("auto-switch-toggle")
                            .debug_selector(|| "auto-switch-toggle".to_string())
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(2.))
                            .border_1()
                            .border_color(c(if auto_enabled { MINT } else { LINE }))
                            .bg(c(toggle_style_bg))
                            .flex()
                            .items_center()
                            .text_size(px(9.5))
                            .text_color(c(toggle_style_fg))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(if auto_enabled { 0xeef8f4 } else { 0xffffff })))
                            .child(if auto_enabled { "自动切换 · 开" } else { "自动切换 · 关" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.auto_set_enabled(!this.auto.enabled, cx);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(mono(
                        if auto_enabled {
                            format!("AUTO · {}", self.auto.active_app)
                        } else {
                            "AUTO".to_string()
                        },
                        7.5,
                        FAINT,
                    )),
            )
            .child(div().text_size(px(8.5)).text_color(c(MUTED)).child(auto_status));
        let mut recent_row = div().flex().items_center().flex_wrap().gap(px(4.));
        recent_row = recent_row.child(mono("最近前台", 7.5, FAINT));
        if recent_state.recent.is_empty() {
            recent_row = recent_row.child(mono("切到别的应用停留半秒再回来", 7.5, FAINT));
        }
        for (ai, app) in recent_state.recent.iter().enumerate() {
            let selected = *app == bind_target;
            let app_click = app.clone();
            recent_row = recent_row.child(
                div()
                    .id(format!("auto-recent-{ai}"))
                    .debug_selector(move || format!("auto-recent-{ai}"))
                    .h(px(20.))
                    .px(px(6.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(c(if selected { MINT } else { LINE2 }))
                    .bg(c(if selected { 0xe3f3ed } else { 0xffffff }))
                    .flex()
                    .items_center()
                    .text_size(px(8.))
                    .text_color(c(if selected { 0x006f58 } else { INK_SOFT }))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(0xf2f7f5)))
                    .child(truncate(app, 16))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.auto.bind_target = app_click.clone();
                        cx.notify();
                    })),
            );
        }
        auto_panel = auto_panel.child(recent_row);
        scenes = scenes.child(auto_panel);
        scenes = scenes.child(
            div()
                .flex()
                .gap(px(6.))
                .mb(px(6.))
                .child(
                    div()
                        .id("scene-save-box")
                        .flex_1()
                        .h(px(28.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(c(LINE2))
                        .bg(c(CARD))
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .child(mono("保存当前场景", 10., FAINT))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_scene();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("scene-save")
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(c(LINE))
                        .flex()
                        .items_center()
                        .text_size(px(11.))
                        .text_color(c(INK_SOFT))
                        .child("保存")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_scene();
                            cx.notify();
                        })),
                ),
        );
        if self.scenes.is_empty() {
            scenes = scenes.child(mono("还没有保存的场景", 10., FAINT));
        } else {
            for (i, s) in self.scenes.iter().enumerate() {
                let idx = i;
                let (sw_a, sw_b) = scene_swatch_colors(s);
                // 第一行：载入 / 覆盖 / 删除（保持旧布局与 debug id）
                let main_row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(28.))
                    .child(
                        div()
                            .id(format!("scene-load-{i}"))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(ca(0x0000000a)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.apply_scene(idx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(20.))
                                    .h(px(13.))
                                    .rounded(px(2.))
                                    .overflow_hidden()
                                    .flex()
                                    .child(div().flex_1().h_full().bg(hex_rgb(sw_a)))
                                    .child(div().flex_1().h_full().bg(hex_rgb(sw_b))),
                            )
                            .child(div().flex_1().text_size(px(11.)).text_color(c(INK_SOFT)).child(s.name.clone()))
                            .child(mono(effect_meta(s.effect).name, 8.5, FAINT)),
                    )
                    .child(
                        div()
                            .id(format!("scene-overwrite-{i}"))
                            .debug_selector(move || format!("scene-overwrite-{idx}"))
                            .h(px(22.))
                            .px(px(4.))
                            .rounded(px(2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(ca(0x0000000a)))
                            .child(mono("覆盖", 8., FAINT))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overwrite_scene(idx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(format!("scene-del-{i}"))
                            .debug_selector(move || format!("scene-del-{idx}"))
                            .w(px(20.))
                            .h(px(22.))
                            .rounded(px(2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(ca(0x0000000a)))
                            .child(mono("×", 11., FAINT))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_scene(idx);
                                cx.notify();
                            })),
                    );
                // 第二行：前台应用绑定（只在本机 scenes.json 保存 exe 名）
                let mut binding_row = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(24.))
                    .pl(px(28.));
                binding_row = binding_row.child(mono(
                    "自动",
                    7.5,
                    if s.auto_apps.is_empty() { FAINT } else { MINT },
                ));
                if s.auto_apps.is_empty() {
                    binding_row = binding_row.child(mono("未绑定", 8., FAINT));
                }
                for (ai, app) in s.auto_apps.iter().enumerate() {
                    let app_unbind = app.clone();
                    binding_row = binding_row.child(
                        div()
                            .id(format!("scene-app-{i}-{ai}"))
                            .h(px(20.))
                            .px(px(5.))
                            .rounded(px(2.))
                            .border_1()
                            .border_color(c(0xbfe3d7))
                            .bg(c(0xeaf5f1))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .text_size(px(8.))
                            .text_color(c(0x006f58))
                            .child(truncate(app, 15))
                            .child(
                                div()
                                    .id(format!("scene-app-unbind-{i}-{ai}"))
                                    .debug_selector(move || format!("scene-app-unbind-{idx}-{ai}"))
                                    .w(px(13.))
                                    .h(px(16.))
                                    .rounded(px(2.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.))
                                    .text_color(c(0x008f72))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(0xffffff)).text_color(c(CORAL)))
                                    .child("×")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.auto_unbind_scene(idx, &app_unbind);
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                binding_row = binding_row.child(div().flex_1());
                if !bind_target.is_empty() {
                    let target_app = bind_target.clone();
                    binding_row = binding_row.child(
                        div()
                            .id(format!("scene-bind-{i}"))
                            .debug_selector(move || format!("scene-bind-{idx}"))
                            .h(px(20.))
                            .px(px(6.))
                            .rounded(px(2.))
                            .border_1()
                            .border_color(c(LINE))
                            .bg(c(0xffffff))
                            .flex()
                            .items_center()
                            .text_size(px(8.))
                            .text_color(c(INK_SOFT))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(0xf0ede6)))
                            .child(format!("绑定 {}", truncate(&target_app, 12)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let app = target_app.clone();
                                this.auto_bind_scene(idx, &app);
                                cx.notify();
                            })),
                    );
                } else {
                    binding_row = binding_row.child(mono("待采集前台", 7.5, FAINT));
                }
                scenes = scenes.child(
                    div()
                        .id(format!("scene-{i}"))
                        .flex()
                        .flex_col()
                        .pb(px(3.))
                        .border_b_1()
                        .border_color(c(LINE2))
                        .child(main_row)
                        .child(binding_row),
                );
            }
        }
        body = body.child(scenes);

        let own = self.hub.ownership();
        body = body.child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(mono("设备", 8.5, FAINT))
                        .child(mono("Field75 HE V2", 8.5, MUTED)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(mono("接口", 8.5, FAINT))
                        .child(mono("帧 0xDD/RAM · 亮度 SetFunc", 8.5, MUTED)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(mono("所有权", 8.5, FAINT))
                        .child(mono(
                            format!("{} · {} · g{}", own.phase.label(), own.owner, own.generation),
                            8.5,
                            MUTED,
                        )),
                ),
        );

        div()
            .w(px(338.))
            .h_full()
            .flex_shrink_0()
            .bg(c(PANEL))
            .border_l_1()
            .border_color(c(LINE))
            .child(
                div()
                    .id("inspector-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.inspector_scroll)
                    .px(px(20.))
                    .py(px(16.))
                    .child(body),
            )
    }

    /// 游戏模式页的操作按钮：写入 GSI 配置（CS2 / Dota2）+ 测试事件。
    fn game_buttons(
        &self,
        show_install: bool,
        test_kind: &'static str,
        test_label: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let enabled = self.hub.is_game_enabled();
        let mut row = div().flex().gap(px(6.)).mt(px(8.));
        if show_install {
            row = row.child(
                div()
                    .id("game-install")
                    .flex_1()
                    .h(px(28.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(LINE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.5))
                    .text_color(c(INK_SOFT))
                    .child("写入 GSI 配置")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let game = game_source_for(this.game_tab);
                        match games::install_gsi_config_for(game) {
                            Ok(paths) => {
                                for p in &paths {
                                    eprintln!("[game] GSI config -> {p}");
                                }
                                this.toast = Some((
                                    format!("已写入 {} 的 GSI 配置（{} 个文件）", this.game_tab.title(), paths.len()),
                                    Instant::now(),
                                ));
                            }
                            Err(e) => this.toast = Some((e, Instant::now())),
                        }
                        cx.notify();
                    })),
            );
        }
        let test = div()
            .id("game-test")
            .h(px(28.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(LINE))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.5))
            .text_color(c(if enabled { INK_SOFT } else { FAINT }))
            .child("预览叠层")
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.hub.is_game_enabled() {
                    this.toast = Some(("请先开启「游戏联动」总开关，再预览叠层".into(), Instant::now()));
                    cx.notify();
                    return;
                }
                let color = games::color_for(test_kind);
                this.hub.push_game_event(test_kind, test_label, color, 0.9);
                cx.notify();
            }));
        let test = if show_install { test.w(px(84.)) } else { test.flex_1() };
        row.child(test)
    }

    /// 「光影同步 → 游戏联动」独立页面（Hive 游戏模式：选择游戏 / 游戏事件 / 细节参数）。
    fn game_inspector(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.hub.is_game_enabled();
        let gs = self.hub.game_status.lock().unwrap().clone();
        let base = self.hub.state.lock().unwrap().effect;
        let tab = self.game_tab;
        let mut body = div().flex().flex_col();

        body = body.child(
            div()
                .flex()
                .justify_between()
                .mb(px(4.))
                .child(text_of("游戏联动", 12., INK, FontWeight::SEMIBOLD))
                .child(mono("GAME SYNC", 9., FAINT)),
        );
        body = body.child(
            div()
                .text_size(px(10.5))
                .text_color(c(MUTED))
                .child("游戏事件触发灯环叠层；叠在当前基础灯效上。"),
        );

        // 总开关
        body = body.child(
            div()
                .id("game-toggle")
                .debug_selector(|| "game-toggle".to_string())
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(30.))
                .mt(px(10.))
                .px(px(8.))
                .rounded(px(3.))
                .border_1()
                .border_color(c(if enabled { MINT } else { LINE }))
                .bg(c(CARD))
                .child(
                    div()
                        .w(px(6.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(c(if enabled { MINT } else { 0xb7b3aa })),
                )
                .child(mono(
                    if enabled { "已开启" } else { "已关闭" },
                    10.,
                    if enabled { MINT } else { MUTED },
                ))
                .child(div().flex_1())
                .child(mono("点击切换", 8., FAINT))
                .cursor_pointer()
                .hover(|s| s.bg(c(0xf2efe9)))
                .on_click(cx.listener(|this, _, _, cx| {
                    let enabled = this.hub.set_game_enabled(!this.hub.is_game_enabled());
                    // 开启时按当前页签启动且只启动对应的那一个来源；关闭时后台线程会停掉全部来源。
                    this.hub.select_game_source(game_source_for(this.game_tab));
                    if enabled {
                        this.hub.game_status.lock().unwrap().last = None;
                    }
                    cx.notify();
                })),
        );

        // 基础灯效（叠层之下的灯效）
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mt(px(8.))
                .mb(px(12.))
                .child(mono("基础灯效", 9., MUTED))
                .child(mono(
                    format!("{} · 去「灯效 / 音乐律动」切换", effect_meta(base).name),
                    9.,
                    INK_SOFT,
                )),
        );

        // 选择游戏（3 列换行：CS2 / Dota2 / osu! · 三角洲行动 / 通用；VALORANT 已屏蔽）
        body = body.child(section_title("选择游戏", "GAME"));
        let mut chips = div().flex().flex_wrap().gap(px(6.)).mb(px(12.));
        for t in GAME_TABS {
            let active = tab == t;
            let mut chip = div()
                .id(format!("game-tab-{}", t.key()))
                .w(px(95.))
                .h(px(28.))
                .rounded(px(3.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.5))
                .text_color(c(if active { 0xffffff } else { INK_SOFT }))
                .border_1()
                .border_color(c(if active { INK } else { LINE }))
                .child(t.title())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.game_tab = t;
                    // 页签是真正的来源开关：立刻切换后台线程的启用来源并清掉上一游戏的事件残留。
                    this.hub.select_game_source(game_source_for(t));
                    this.hub.game_status.lock().unwrap().last = None;
                    cx.notify();
                }));
            if active {
                chip = chip.bg(c(INK));
            } else {
                chip = chip.bg(c(CARD)).hover(|s| s.bg(ca(0x0000000a)));
            }
            chips = chips.child(chip);
        }
        body = body.child(chips);

        // 游戏事件
        body = body.child(section_title("游戏事件", "EVENTS"));
        let mut evs = div().flex().flex_wrap().gap(px(4.)).mb(px(12.));
        for (label, color) in game_events(tab) {
            evs = evs.child(
                div()
                    .w(px(140.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(c(*color)))
                    .child(mono(*label, 9., INK_SOFT)),
            );
        }
        body = body.child(evs);

        // 细节参数 / 接入状态（GSI / tosu 或 屏幕视觉状态）
        body = body.child(section_title("接入状态", "DETAIL"));
        let mut status = div().flex().flex_col().gap(px(4.)).mb(px(10.));
        if !enabled {
            status = status.child(mono(
                format!("游戏联动已关闭 · 开启后只启用「{}」对应的接入", tab.title()),
                9.,
                MUTED,
            ));
        } else {
            match tab {
                GameTab::Cs2 | GameTab::Dota2 => {
                    status = status.child(mono(
                        format!(
                            "GSI 127.0.0.1:{} {}",
                            gs.gsi_port,
                            if gs.gsi_ok { "✓ 监听中" } else { "✗ 端口未监听" }
                        ),
                        9.,
                        if gs.gsi_ok { INK_SOFT } else { CORAL },
                    ));
                }
                GameTab::Osu => {
                    status = status.child(mono(
                        format!(
                            "tosu 127.0.0.1:24050 {}",
                            if gs.tosu_ok { "✓ 已连接" } else { "· 未检测到" }
                        ),
                        9.,
                        if gs.tosu_ok { INK_SOFT } else { MUTED },
                    ));
                }
                GameTab::Custom => {
                    status = status.child(mono(
                        format!(
                            "事件入口 http://127.0.0.1:{}/event {}",
                            gs.gsi_port,
                            if gs.gsi_ok { "✓ 监听中" } else { "✗ 未监听" }
                        ),
                        9.,
                        if gs.gsi_ok { INK_SOFT } else { CORAL },
                    ));
                }
                GameTab::DeltaForce => {
                    let vs = self.hub.vision.lock().unwrap().clone();
                    let (line, color) = if vs.running && vs.game == "deltaforce" {
                        (format!("视觉识别 · 运行中 · {:.1} fps · {:.0} 帧", vs.fps, vs.frames), INK_SOFT)
                    } else {
                        (format!("视觉识别 · {}", vs.detail), MUTED)
                    };
                    status = status.child(mono(line, 9., color));
                    if vs.running {
                        status = status.child(mono(vs.detail.clone(), 8.5, FAINT));
                    }
                }
            }
        }
        if enabled {
            if let Some((label, at)) = &gs.last {
                if at.elapsed() < Duration::from_secs(10) {
                    status = status.child(mono(format!("最近事件：{label}"), 9., MINT));
                }
            }
        }
        body = body.child(status);

        // 按所选游戏给出说明与操作
        match tab {
            GameTab::Cs2 => {
                body = body.child(hint_line(
                    "开启总开关后只监听 CS2 的 GSI 推送：先点「写入 GSI 配置」，再重启 CS2。",
                ));
                body = body.child(self.game_buttons(true, "headshot", "测试 · 爆头击杀", cx));
            }
            GameTab::Dota2 => {
                body = body.child(hint_line(
                    "开启总开关后只监听 Dota2：写入 GSI 配置并重启游戏；比赛结束按 win_team 判胜负。",
                ));
                body = body.child(self.game_buttons(true, "kill", "测试 · 击杀英雄", cx));
            }
            GameTab::Osu => {
                body = body.child(hint_line(
                    "开启总开关后只轮询 tosu（默认 127.0.0.1:24050/json）；GSI 与视觉识别不会启动。",
                ));
                body = body.child(self.game_buttons(false, "combo", "测试 · Combo ×100", cx));
            }
            GameTab::DeltaForce => {
                body = body.child(hint_line(
                    "开启总开关后，仅当检测到「三角洲行动」进程时识别主屏上的击杀 / 击倒反馈、破解成功、撤离成功与稀有物资声音；其他页签不抓屏、不采集游戏音频。",
                ));
                body = body.child(self.game_buttons(false, "deltaforce_kill", "测试 · 击杀", cx));
            }
            GameTab::Custom => {
                body = body.child(hint_line(
                    "开启总开关后只接受外部脚本 POST 事件到本机 /event；GSI、tosu 与视觉识别不会启动：",
                ));
                body = body.child(
                    div()
                        .mt(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(mono("POST http://127.0.0.1:39200/event", 8., INK_SOFT))
                        .child(mono("{ \"game\": \"custom\", \"event\": \"skill\",", 8., INK_SOFT))
                        .child(mono("  \"label\": \"技能\", \"duration\": 0.8 }", 8., INK_SOFT)),
                );
                body = body.child(self.game_buttons(false, "skill", "测试 · 外部事件", cx));
                body = body.child(
                    div().mt(px(8.)).child(mono(
                        "脚本、AHK 或其他识别程序都可以把结果转成事件喂进来。",
                        8.,
                        FAINT,
                    )),
                );
            }
        }

        body = body.child(
            div()
                .mt(px(8.))
                .child(mono(
                    "「预览叠层」只播放一次灯效示例，不检测游戏、也不验证接入是否成功；各页签的接入相互独立，切换后上一个来源立即停用。",
                    8.,
                    FAINT,
                )),
        );

        div()
            .w(px(338.))
            .h_full()
            .flex_shrink_0()
            .bg(c(PANEL))
            .border_l_1()
            .border_color(c(LINE))
            .child(
                div()
                    .id("game-inspector-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.game_inspector_scroll)
                    .px(px(20.))
                    .py(px(16.))
                    .child(body),
            )
    }

    fn audio_visual(&self, state: &LightState, frame: &FrameSnapshot) -> Div {
        match state.effect {
            EffectKind::RhythmSpectrum => {
                let mut bars = div().flex().items_end().justify_between().h(px(112.)).px(px(2.));
                for i in 0..audio::BAND_COUNT {
                    let e = (frame.audio.bands[i] * 1.4).min(1.0);
                    let h = (e.powf(1.7) * 100.0).max(2.0);
                    bars = bars.child(
                        div()
                            .w(px(4.))
                            .h(px(h))
                            .rounded(px(1.))
                            .bg(hex_rgb(engine::hsl_u8(185.0 + i as f32 * 9.0, 1.0, 0.5))),
                    );
                }
                div().flex().flex_col().gap(px(3.)).child(bars).child(
                    div()
                        .flex()
                        .justify_between()
                        .child(mono("40", 7., FAINT))
                        .child(mono("160", 7., FAINT))
                        .child(mono("1k", 7., FAINT))
                        .child(mono("5k", 7., FAINT))
                        .child(mono("16k", 7., FAINT)),
                )
            }
            EffectKind::RadialSpread => {
                let mut dots = div().relative().w(px(150.)).h(px(140.)).mx_auto();
                for i in 0..16 {
                    let e = (frame.audio.bands[(i * 2).min(audio::BAND_COUNT - 1)] * 1.4).min(1.0);
                    let angle = std::f32::consts::TAU * i as f32 / 16.0 - std::f32::consts::FRAC_PI_2;
                    let radius = 52.0 + e * 18.0;
                    let x = 75.0 + angle.cos() * radius;
                    let y = 64.0 + angle.sin() * radius;
                    dots = dots.child(
                        div()
                            .absolute()
                            .left(px(x - 4.))
                            .top(px(y - 4.))
                            .w(px(8.))
                            .h(px(8.))
                            .rounded(px(2.))
                            .bg(hex_rgb(engine::hsl_u8(200.0 + e * 160.0, 0.8, 0.52))),
                    );
                }
                dots.child(
                    div()
                        .absolute()
                        .left(px(45.))
                        .top(px(46.))
                        .w(px(60.))
                        .h(px(36.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(22.))
                                .text_color(c(INK))
                                .child(format!("{:02}", (frame.audio.level * 100.0) as i32)),
                        )
                        .child(mono("LEVEL", 7., FAINT)),
                )
            }
            _ => {
                let level = frame.audio.level.clamp(0.0, 1.0);
                let beat = frame.audio.beat;
                div()
                    .relative()
                    .w(px(150.))
                    .h(px(140.))
                    .mx_auto()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .absolute()
                            .w(px(104. + level * 30. + beat * 8.))
                            .h(px(104. + level * 30. + beat * 8.))
                            .rounded_full()
                            .border_2()
                            .border_color(ca(0x00a9843a)),
                    )
                    .child(
                        div()
                            .absolute()
                            .w(px(76. + level * 24.))
                            .h(px(76. + level * 24.))
                            .rounded_full()
                            .border_2()
                            .border_color(ca(0x00a98455)),
                    )
                    .child(
                        div()
                            .w(px(30. + level * 46. + beat * 14.))
                            .h(px(30. + level * 46. + beat * 14.))
                            .rounded_full()
                            .bg(c(0x17b98d)),
                    )
                    .child(
                        div()
                            .absolute()
                            .w(px(6. + beat * 6.))
                            .h(px(6. + beat * 6.))
                            .rounded_full()
                            .bg(c(0xfffdf7)),
                    )
            }
        }
    }

    // ------------------------------------------------------------------
    // 第四页：迈从公开云端社区
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // 05 灵感工坊：生成 / 变奏 / 音乐质感推荐
    // ------------------------------------------------------------------

    /// 表单里的草稿配置：用于「获取可用模型」与保存，不代表已经生效。
    fn ai_draft_config(&self, cx: &Context<Self>, require_model: bool) -> Option<creative::AiConfig> {
        let typed_key = self.ai_key_input.read(cx).value().trim().to_string();
        let base_url = self.ai_base_input.read(cx).value().trim().trim_end_matches('/').to_string();
        let model = self.ai_model_input.read(cx).value().trim().to_string();
        let key = if !typed_key.is_empty() {
            typed_key
        } else if self.ai.key_provider == self.ai.provider {
            self.ai.api_key.clone()
        } else if self.ai.using_env {
            creative::AiConfig::from_env().map(|c| c.api_key).unwrap_or_default()
        } else {
            String::new()
        };
        let preset = creative::provider_preset(&self.ai.provider);
        if key.is_empty() && !preset.key_optional { return None; }
        if base_url.is_empty() || (require_model && model.is_empty()) { return None; }
        Some(creative::AiConfig { api_key: key, base_url, model, protocol: self.ai.protocol })
    }

    fn ai_poll(&mut self) {
        let Some(rx) = self.ai.rx.as_ref() else { return };
        match rx.try_recv() {
            Ok((seq, result)) => {
                if seq != self.ai.seq { return; }
                self.ai.rx = None;
                match result {
                    Ok(models) => {
                        let n = models.len();
                        self.ai.models = models;
                        self.ai.models_open = true;
                        self.ai.notice = Some(format!("已获取 {n} 个可用模型；点选模型后再保存配置"));
                        self.ai.notice_error = false;
                    }
                    Err(e) => {
                        self.ai.notice = Some(format!("获取模型失败：{e}"));
                        self.ai.notice_error = true;
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ai.rx = None;
                self.ai.notice = Some("获取模型线程意外退出，请重试".into());
                self.ai.notice_error = true;
            }
        }
    }

    fn ai_select_provider(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let preset = creative::provider_preset(id);
        self.ai.seq = self.ai.seq.wrapping_add(1);
        self.ai.rx = None;
        self.ai.provider = preset.id.into();
        self.ai.protocol = preset.protocol;
        self.ai.base_url = preset.base_url.into();
        self.ai.model = preset.default_model.into();
        self.ai.models.clear();
        self.ai.models_open = false;
        self.ai.using_env = false;
        self.ai.saved = false;
        self.ai.expanded = true;
        self.ai.notice = Some(if self.ai.effective.is_some() {
            format!("已选 {} · {}；当前生效配置保持不变，保存后才会替换", preset.name, preset.hint)
        } else {
            format!("已选 {} · {}；填 Key 后点「获取模型」，保存后生效", preset.name, preset.hint)
        });
        self.ai.notice_error = false;
        self.ai_base_input.update(cx, |input, cx| input.set_value(preset.base_url, window, cx));
        self.ai_model_input.update(cx, |input, cx| input.set_value(preset.default_model, window, cx));
        self.ai_key_input.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn ai_fetch_models(&mut self, cx: &mut Context<Self>) {
        if self.ai.is_busy() { return; }
        let Some(cfg) = self.ai_draft_config(cx, false) else {
            self.ai.notice = Some("请先填写 API Key 与 Base URL；本机 Ollama / 自定义服务可免 Key，模型名可稍后再选".into());
            self.ai.notice_error = true;
            cx.notify();
            return;
        };
        if let Err(e) = cfg.validate_base() {
            self.ai.notice = Some(e); self.ai.notice_error = true; cx.notify(); return;
        }
        self.ai.expanded = true;
        self.ai.models_open = false;
        self.ai.seq = self.ai.seq.wrapping_add(1);
        let seq = self.ai.seq;
        let (tx, rx) = mpsc::channel();
        self.ai.rx = Some(rx);
        self.ai.notice = Some(format!("正在向 {} 请求 /models …", creative::provider_preset(&self.ai.provider).name));
        self.ai.notice_error = false;
        let spawned = std::thread::Builder::new().name("ai-models".into()).spawn(move || {
            let result = creative::fetch_models(&cfg);
            let _ = tx.send((seq, result));
        });
        if let Err(e) = spawned {
            self.ai.rx = None;
            self.ai.notice = Some(format!("无法启动模型查询线程：{e}"));
            self.ai.notice_error = true;
        }
        cx.notify();
    }

    fn ai_save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed_key = self.ai_key_input.read(cx).value().trim().to_string();
        let base_url = self.ai_base_input.read(cx).value().trim().trim_end_matches('/').to_string();
        let model = self.ai_model_input.read(cx).value().trim().to_string();
        let preset = creative::provider_preset(&self.ai.provider);
        let key = if !typed_key.is_empty() {
            typed_key
        } else if self.ai.key_provider == self.ai.provider {
            self.ai.api_key.clone()
        } else if self.ai.using_env {
            creative::AiConfig::from_env().map(|c| c.api_key).unwrap_or_default()
        } else {
            String::new()
        };
        if base_url.is_empty() || model.is_empty() {
            self.ai.notice = Some("Base URL 与模型名不能为空".into()); self.ai.notice_error = true; cx.notify(); return;
        }
        if key.is_empty() && !preset.key_optional {
            self.ai.notice = Some(format!("{} 需要 API Key；请粘贴后再保存", preset.name)); self.ai.notice_error = true; cx.notify(); return;
        }
        let cfg = creative::AiConfig { api_key: key.clone(), base_url: base_url.clone(), model: model.clone(), protocol: self.ai.protocol };
        if let Err(e) = cfg.validate_base() {
            self.ai.notice = Some(e); self.ai.notice_error = true; cx.notify(); return;
        }
        if !key.is_empty() && (self.ai.key_provider != self.ai.provider || self.ai.api_key != key || !self.ai.key_path.exists()) {
            let cipher = match creative::protect_secret(&key) {
                Ok(c) => c,
                Err(e) => { self.ai.notice = Some(format!("API Key 加密保存失败：{e}")); self.ai.notice_error = true; cx.notify(); return; }
            };
            if let Err(e) = std::fs::write(&self.ai.key_path, cipher.as_bytes()) {
                self.ai.notice = Some(format!("写入密钥文件失败：{e}")); self.ai.notice_error = true; cx.notify(); return;
            }
            self.ai.api_key = key;
            self.ai.key_provider = self.ai.provider.clone();
        } else if key.is_empty() {
            let _ = std::fs::remove_file(&self.ai.key_path);
            self.ai.api_key.clear();
            self.ai.key_provider.clear();
        }
        let stored = creative::AiStoredSettings {
            provider: self.ai.provider.clone(), protocol: self.ai.protocol,
            base_url: base_url.clone(), model: model.clone(), models: self.ai.models.clone(),
        };
        match serde_json::to_string_pretty(&stored).map_err(|e| e.to_string()).and_then(|json| std::fs::write(&self.ai.settings_path, json).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.ai.base_url = base_url; self.ai.model = model;
                self.ai.saved = true;
                self.ai.using_env = false;
                self.ai.effective_provider = self.ai.provider.clone();
                self.ai.effective = Some(cfg);
                self.ai.models_open = false;
                self.ai_key_input.update(cx, |input, cx| input.set_value("", window, cx));
                self.ai.notice = Some(format!("已保存 {} 配置 · API Key {} · 现在可用「AI 生成 / AI 变奏」", preset.name, if self.ai.api_key.is_empty() { "无需密钥" } else { "由 Windows DPAPI 当前用户加密保存，不明文落盘" }));
                self.ai.notice_error = false;
                self.ai.expanded = false;
            }
            Err(e) => { self.ai.notice = Some(format!("写入 AI 配置失败：{e}")); self.ai.notice_error = true; }
        }
        cx.notify();
    }

    fn ai_clear_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = std::fs::remove_file(&self.ai.key_path);
        let _ = std::fs::remove_file(&self.ai.settings_path);
        self.ai.api_key.clear();
        self.ai.key_provider.clear();
        self.ai.saved = false;
        self.ai.using_env = false;
        self.ai.effective = None;
        self.ai.effective_provider.clear();
        let default = creative::provider_preset("deepseek");
        self.ai.provider = default.id.into();
        self.ai.protocol = default.protocol;
        self.ai.base_url = default.base_url.into();
        self.ai.model = default.default_model.into();
        self.ai.models.clear();
        self.ai.models_open = false;
        self.ai_base_input.update(cx, |input, cx| input.set_value(default.base_url, window, cx));
        self.ai_model_input.update(cx, |input, cx| input.set_value(default.default_model, window, cx));
        self.ai.seq = self.ai.seq.wrapping_add(1);
        self.ai.rx = None;
        self.ai_key_input.update(cx, |input, cx| input.set_value("", window, cx));
        self.ai.expanded = true;
        self.ai.notice = Some("已清除界面保存的配置与加密密钥；本地灵感引擎仍可使用".into());
        self.ai.notice_error = false;
        cx.notify();
    }

    fn ai_pick_model(&mut self, model: String, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.model = model.clone();
        self.ai_model_input.update(cx, |input, cx| input.set_value(model, window, cx));
        self.ai.models_open = false;
        self.ai.notice = Some("已选择模型；点「保存配置」后生效".into());
        self.ai.notice_error = false;
        cx.notify();
    }

    fn creative_poll(&mut self) {
        let Some(rx) = self.creative.rx.as_ref() else { return };
        match rx.try_recv() {
            Ok((seq, preset, notice)) => {
                if seq != self.creative.seq { return; }
                self.creative.rx = None;
                self.creative.notice = notice;
                self.creative.output = Some(preset);
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.creative.rx = None;
                self.creative.notice = Some("生成线程意外退出，可重新生成；当前预览未改动".into());
            }
        }
    }

    fn creative_spawn<F>(&mut self, job: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> (creative::GeneratedPreset, Option<String>) + Send + 'static,
    {
        self.creative.seq = self.creative.seq.wrapping_add(1);
        let seq = self.creative.seq;
        let (tx, rx) = mpsc::channel();
        self.creative.rx = Some(rx);
        self.creative.notice = Some("正在构思色板与画面…".into());
        let spawned = std::thread::Builder::new().name("creative-ai".into()).spawn(move || {
            let (preset, notice) = job();
            let _ = tx.send((seq, preset, notice));
        });
        if let Err(e) = spawned {
            self.creative.rx = None;
            self.creative.notice = Some(format!("无法启动生成线程：{e}"));
        }
        cx.notify();
    }

    fn creative_generate(&mut self, cx: &mut Context<Self>) {
        if self.creative.is_busy() { return; }
        let prompt = self.creative_prompt.read(cx).value().trim().to_string();
        if prompt.is_empty() {
            self.creative.notice = Some("先写一句画面描述；也可以点上面的示例填入。".into());
            cx.notify();
            return;
        }
        let prompt = prompt.chars().take(360).collect::<String>();
        self.creative.seed = self.creative.seed.wrapping_add(1);
        let seed = self.creative.seed;
        let mode = self.creative.mode;
        let Some(cfg) = self.ai.effective.clone() else {
            self.creative.output = Some(creative::generate_local(&prompt, mode, seed, &self.model));
            self.creative.notice = None;
            cx.notify();
            return;
        };
        let model = self.model.clone();
        self.creative_spawn(move || creative::generate_smart(&prompt, mode, seed, &model, Some(cfg)), cx);
    }

    fn creative_vary(&mut self, draft: mhub::Draft, cx: &mut Context<Self>) {
        if self.creative.is_busy() { return; }
        let prompt = self.creative_prompt.read(cx).value().trim().chars().take(300).collect::<String>();
        self.creative.seed = self.creative.seed.wrapping_add(1);
        let seed = self.creative.seed;
        let Some(cfg) = self.ai.effective.clone() else {
            self.creative.output = Some(creative::vary_local(&draft, &prompt, seed));
            self.creative.notice = Some(format!("基于 #{}「{}」做本地色相 / 亮度 / 流速变奏；原预设未改动。", draft.id, truncate(&draft.title, 12)));
            cx.notify();
            return;
        };
        self.creative_spawn(move || creative::vary_smart(&draft, &prompt, seed, Some(cfg)), cx);
    }

    fn creative_stage_gif(&self, preset: &creative::GeneratedPreset) -> Result<PathBuf, String> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        preset.title.hash(&mut h);
        preset.seed.hash(&mut h);
        preset.frames.len().hash(&mut h);
        preset.frames.first().map(|f| f.first()).hash(&mut h);
        let id = (h.finish() & 0x0fff_ffff_ffff_ffff).max(1);
        let dir = self.scene_path.parent().unwrap_or_else(|| Path::new(".")).join("generated");
        std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建生成素材目录：{e}"))?;
        let path = dir.join(format!("ai-{id:016x}.gif"));
        let draft = preset.to_draft(id);
        mhub::write_gif(&draft, &self.model, &path).map_err(|e| format!("生成动画 GIF 失败：{e}"))?;
        Ok(path)
    }

    fn creative_apply(&mut self, cx: &mut Context<Self>) {
        let Some(preset) = self.creative.output.clone() else { return };
        let staged = match preset.mode {
            creative::CreativeMode::Static => None,
            creative::CreativeMode::Animation => match self.creative_stage_gif(&preset) {
                Ok(p) => Some(p),
                Err(e) => { self.creative.notice = Some(e); cx.notify(); return; }
            },
        };
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        preset.title.hash(&mut h); preset.seed.hash(&mut h);
        let draft = preset.to_draft(h.finish());
        match self.cloud_apply_draft_state(&draft, staged.as_deref(), true) {
            Ok(()) => {
                self.page = Page::Effects;
                self.sync_mode = SyncMode::Screen;
                self.open_picker = None;
                self.toast = Some((format!("已载入「{}」· {} 帧，保存前不会写入场景库", truncate(&preset.title, 16), preset.frame_count()), Instant::now()));
            }
            Err(e) => self.creative.notice = Some(format!("应用失败：{e}")),
        }
        cx.notify();
    }

    fn creative_save_scene(&mut self, cx: &mut Context<Self>) {
        let Some(preset) = self.creative.output.clone() else { return };
        let media_path = if preset.mode == creative::CreativeMode::Animation {
            match self.creative_stage_gif(&preset) {
                Ok(p) => Some(p.display().to_string()),
                Err(e) => { self.creative.notice = Some(e); cx.notify(); return; }
            }
        } else { None };
        let mut name = preset.title.chars().take(24).collect::<String>();
        if self.scenes.iter().any(|s| s.name == name) {
            name = format!("{} · {:04X}", preset.title.chars().take(16).collect::<String>(), preset.seed as u16);
        }
        let animated = preset.mode == creative::CreativeMode::Animation;
        let scene_rate = if animated { preset.to_draft(1).scene_rate() } else { 40 };
        let current_brightness = self.hub.state().brightness;
        let accent = preset.poster_frame().iter().find(|c| **c != [0, 0, 0]).copied().unwrap_or([0x00, 0xde, 0xb0]);
        let scene = Scene {
            name: name.clone(), effect: if animated { EffectKind::Image } else { EffectKind::Paint },
            color: accent, from: [0, 0, 0], to: [0x00, 0xde, 0xb0], angle: 0.0, speed: 1.0, brightness: current_brightness,
            sensitivity: 1.0, beat_sens: 1.0, direction: 0, expansion_range: default_expansion_range(),
            expansion_speed: 1.0, radius_scale: 1.0, petal_count: default_petal_count(),
            palette: default_palette(), scale: 1.0, saturation: 1.0, rate: scene_rate,
            custom: if animated { None } else { preset.frames.first().cloned() },
            media_path, audio_source: None, cloud_id: None, auto_apps: Vec::new(),
        };
        let mut candidate = self.scenes.clone();
        candidate.push(scene);
        if candidate.len() > 6 { candidate.remove(0); }
        match self.write_scenes(&candidate) {
            Ok(()) => {
                self.scenes = candidate;
                self.toast = Some((format!("已保存「{}」到场景库", truncate(&name, 18)), Instant::now()));
                self.auto_reevaluate_current();
            }
            Err(e) => self.creative.notice = Some(format!("保存场景失败：{e}")),
        }
        cx.notify();
    }

    /// 应用界面上当前显示的方案本体，而不是按排序索引重新计算；保留用户当前全局亮度。
    fn creative_apply_audio(&mut self, r: creative::AudioRecommendation, cx: &mut Context<Self>) {
        if self.desired_audio.is_none() { self.desired_audio = Some(AudioMode::System); }
        self.set_effect(r.effect);
        {
            let mut st = self.hub.state.lock().unwrap();
            st.from = r.from;
            st.to = r.to;
            st.color = r.accent;
            st.palette = [r.from, r.to, r.accent, r.from];
            st.speed = r.speed;
            st.sensitivity = r.sensitivity;
        }
        self.toast = Some((format!("已应用音色推荐：{}", r.title), Instant::now()));
        cx.notify();
    }

    fn creative_start_audio(&mut self, cx: &mut Context<Self>) {
        if self.hub.audio.snapshot().active {
            self.desired_audio = None;
            self.hub.audio.stop();
            self.toast = Some(("已停止音乐质感分析".into(), Instant::now()));
        } else {
            self.desired_audio = Some(AudioMode::System);
            self.hub.audio.start(AudioMode::System, self.audio_output.clone());
            self.toast = Some(("开始采集系统声音做质感分析（不写键盘）".into(), Instant::now()));
        }
        cx.notify();
    }

    fn cloud_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let kind = self.cloud.kind;
        let model_name = mhub::CLOUD_MODELS[self.cloud.model.min(mhub::CLOUD_MODELS.len() - 1)];
        let favorites_only = self.cloud.favorites_only;
        let search_suffix = if self.cloud.keyword.is_empty() {
            String::new()
        } else {
            format!(" · 搜索「{}」", truncate(&self.cloud.keyword, 14))
        };
        let loaded = self.cloud.cards.len();
        let total = self.cloud.total;
        let mut main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .px(px(28.))
            .pt(px(14.))
            .pb(px(14.));

        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(12.))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(mono("MCHOSE CLOUD / PUBLIC COMMUNITY", 8.5, FAINT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(text_of("云端灯效", 28., INK, FontWeight::SEMIBOLD))
                            .child(mono(
                                if favorites_only {
                                    format!("本地收藏{search_suffix}")
                                } else {
                                    format!("{model_name} · {}{search_suffix}", kind.title())
                                },
                                9.,
                                MUTED,
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(c(MUTED))
                            .child("动态读取迈从公开云端社区 · 仅导入静态逐键 / GIF 帧灯效 · 公开只读接口，不需要登录"),
                    ),
            );
        let mut readout = div().flex().items_end().gap(px(18.));
        readout = readout.child(self.readout(
            if total > 0 { total.to_string() } else { "—".to_string() },
            if favorites_only { "收藏命中" } else { "云端总数" },
        ));
        readout = readout.child(self.readout(
            loaded.to_string(),
            if favorites_only { "当前显示" } else { "本次已载入" },
        ));
        header = header.child(readout);
        main = main.child(header);

        // 工具栏：型号 / 类目 / 刷新
        let mut bar = div().flex().items_center().gap(px(7.)).pt(px(12.)).pb(px(9.));
        bar = bar.child(mono("来源型号", 8.5, FAINT));
        for (idx, name) in mhub::CLOUD_MODELS.iter().enumerate() {
            let active = self.cloud.model == idx;
            let mut pill = div()
                .id(format!("cloud-model-pill-{idx}"))
                .debug_selector(move || format!("cloud-model-pill-{idx}"))
                .h(px(28.))
                .px(px(11.))
                .rounded(px(3.))
                .border_1()
                .border_color(c(if active { INK } else { LINE }))
                .bg(c(if active { INK } else { PANEL }))
                .flex()
                .items_center()
                .text_size(px(10.5))
                .text_color(c(if active { 0xffffff } else { INK_SOFT }))
                .cursor_pointer()
                .child(*name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cloud_select_model(idx);
                    cx.notify();
                }));
            pill = if active {
                pill.hover(|s| s.bg(c(0x2a2a26)))
            } else {
                pill.hover(|s| s.bg(c(0xffffff)))
            };
            bar = bar.child(pill);
        }
        // 搜索框：gpui-base InputState 支持中文输入法、粘贴、选区与退格；输入后 420ms 防抖。
        let input_text = self.cloud_search.read(cx).value();
        let input_focused = self.cloud_search.read(cx).focus_handle(cx).is_focused(window);
        let mut search_box = div()
            .id("cloud-search")
            .debug_selector(|| "cloud-search".to_string())
            .flex()
            .items_center()
            .gap(px(5.))
            .w(px(204.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(if input_focused { MINT } else { LINE }))
            .bg(c(0xffffff))
            .child(mono("搜", 8.5, FAINT))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .text_size(px(10.5))
                    .text_color(c(INK))
                    .child(Input::new(&self.cloud_search)),
            );
        if !input_text.is_empty() {
            search_box = search_box.child(
                div()
                    .id("cloud-search-clear")
                    .debug_selector(|| "cloud-search-clear".to_string())
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(c(FAINT))
                    .hover(|s| s.bg(c(0xf0ede6)))
                    .child("×")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.cloud_search.update(cx, |state, cx| {
                            state.set_value("", window, cx);
                        });
                        this.cloud.pending_keyword = None;
                        this.cloud.search_deadline = None;
                        this.cloud_apply_search(String::new());
                        cx.notify();
                    })),
            );
        }
        bar = bar.child(search_box);
        bar = bar.child(div().flex_1());
        for (k, label) in [
            (mhub::CloudKind::Still, "静态灯光 1002"),
            (mhub::CloudKind::Gif, "GIF 灯效 1003"),
        ] {
            let active = kind == k;
            let mut seg = div()
                .id(format!("cloud-kind-pill-{}", k.category2()))
                .debug_selector(move || format!("cloud-kind-pill-{}", k.category2()))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(3.))
                .border_1()
                .border_color(c(if active { 0x00a984 } else { LINE }))
                .bg(c(if active { 0xe3f3ed } else { PANEL }))
                .flex()
                .items_center()
                .text_size(px(10.5))
                .text_color(c(if active { 0x006f58 } else { INK_SOFT }))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.cloud_select_kind(k);
                    cx.notify();
                }));
            seg = if active {
                seg.hover(|s| s.bg(c(0xeef8f4)))
            } else {
                seg.hover(|s| s.bg(c(0xffffff)))
            };
            bar = bar.child(seg);
        }
        let fav_active = self.cloud.favorites_only;
        let fav_btn = div()
            .id("cloud-favorites-toggle")
            .debug_selector(|| "cloud-favorites-toggle".to_string())
            .h(px(28.))
            .px(px(10.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(if fav_active { MINT } else { LINE }))
            .bg(c(if fav_active { 0xe3f3ed } else { PANEL }))
            .flex()
            .items_center()
            .text_size(px(10.5))
            .text_color(c(if fav_active { 0x006f58 } else { INK_SOFT }))
            .cursor_pointer()
            .hover(|s| s.bg(c(if fav_active { 0xeef8f4 } else { 0xffffff })))
            .child(format!(
                "{} 收藏 {}",
                if fav_active { "♥" } else { "♡" },
                self.cloud.favorites.len()
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.cloud_toggle_favorites_view();
                cx.notify();
            }));
        bar = bar.child(fav_btn);
        let refresh_label = if self.cloud.loading && !self.cloud.loading_more { "刷新中…" } else { "刷新" };
        let refresh = div()
            .id("cloud-refresh")
            .debug_selector(|| "cloud-refresh".to_string())
            .h(px(28.))
            .px(px(13.))
            .rounded(px(3.))
            .bg(c(INK))
            .flex()
            .items_center()
            .text_size(px(10.5))
            .text_color(c(0xffffff))
            .cursor_pointer()
            .hover(|s| s.bg(c(0x2a2a26)))
            .child(refresh_label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.cloud_refresh();
                cx.notify();
            }));
        bar = bar.child(refresh);
        main = main.child(bar);

        // 状态行
        let (dot, status_text, status_color) = if self.cloud.loading {
            (
                0xffb020u32,
                if favorites_only {
                    format!("正在读取本地收藏{search_suffix}…")
                } else {
                    format!(
                        "正在连接迈从公开云端 · {model_name} · {}{} · 第 {} 页…",
                        kind.title(),
                        search_suffix,
                        if self.cloud.loading_more { self.cloud.page + 1 } else { 1 }
                    )
                },
                MUTED,
            )
        } else if let Some(err) = &self.cloud.error {
            (CORAL, format!("请求失败：{err}"), CORAL)
        } else if self.cloud.loaded_at.is_some() {
            (
                MINT,
                if favorites_only {
                    format!(
                        "本地收藏 · 命中 {} 条{search_suffix} · 仅保存在本机，不上传",
                        thousand(total)
                    )
                } else {
                    format!(
                        "已连接公开云端 · {model_name} · {}{search_suffix} · 第 {} 页 · 共 {} 条",
                        kind.title(),
                        self.cloud.page,
                        thousand(total)
                    )
                },
                MUTED,
            )
        } else {
            (0xb7b3aa, "尚未请求；点刷新开始读取".to_string(), FAINT)
        };
        let mut status = div().flex().items_center().gap(px(8.)).pb(px(9.));
        status = status.child(div().w(px(6.)).h(px(6.)).rounded_full().bg(c(dot)));
        status = status.child(div().text_size(px(9.5)).text_color(c(status_color)).child(status_text));
        main = main.child(status);
        if let Some(err) = &self.cloud.error {
            if !self.cloud.cards.is_empty() {
                main = main.child(
                    div()
                        .mb(px(8.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(2.))
                        .border_1()
                        .border_color(c(0xe5c8bd))
                        .bg(c(0xf6ebe6))
                        .text_size(px(9.5))
                        .text_color(c(CORAL))
                        .child(format!("本次请求失败：{err}（已保留上次结果，可点右上角刷新重试）")),
                );
            }
        }

        // 列表
        let mut scroll = div()
            .id("cloud-scroll")
            .debug_selector(|| "cloud-scroll".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .track_scroll(&self.cloud.scroll)
            .pr(px(4.));
        if self.cloud.cards.is_empty() {
            let empty = if self.cloud.loading {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .py(px(100.))
                    .child(mono("· · ·", 24., MINT))
                    .child(text_of(
                        if favorites_only { "正在读取本地收藏…" } else { "正在连接迈从云端社区…" },
                        14.,
                        INK_SOFT,
                        FontWeight::MEDIUM,
                    ))
                    .child(mono(
                        if favorites_only {
                            format!("mhub-favorites.json · {} 条候选 · 后台解码", self.cloud.favorites.len())
                        } else {
                            format!("POST /mchose/cloud/community · {model_name} · {} · size 24", kind.category2())
                        },
                        8.5,
                        FAINT,
                    ))
            } else if let Some(err) = &self.cloud.error {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .py(px(96.))
                    .child(text_of("没有取到云端列表", 16., INK, FontWeight::SEMIBOLD))
                    .child(div().max_w(px(520.)).text_size(px(10.5)).text_color(c(CORAL)).child(err.clone()))
                    .child(mono("检查网络后点右上角「刷新」重试；也可在侧栏切换型号 / 类目", 8.5, FAINT))
            } else {
                if self.cloud.loaded_at.is_some() {
                    if favorites_only {
                        if self.cloud.favorites.is_empty() {
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.))
                                .py(px(100.))
                                .child(text_of("还没有本地收藏", 16., INK_SOFT, FontWeight::SEMIBOLD))
                                .child(mono("在云端卡片点「♡ 收藏」保存到这里；仅存本机，可离线查看", 9., FAINT))
                        } else {
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.))
                                .py(px(100.))
                                .child(text_of("收藏里没有匹配的预设", 16., INK_SOFT, FontWeight::SEMIBOLD))
                                .child(mono(
                                    format!(
                                        "关键词「{}」没有命中已收藏条目的标题 / 作者 / 型号 / ID",
                                        truncate(&self.cloud.keyword, 18)
                                    ),
                                    9.,
                                    FAINT,
                                ))
                        }
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .py(px(100.))
                            .child(text_of(
                                if self.cloud.keyword.is_empty() {
                                    "这个筛选下暂无公开预设"
                                } else {
                                    "没有找到匹配的公开预设"
                                },
                                16.,
                                INK_SOFT,
                                FontWeight::SEMIBOLD,
                            ))
                            .child(mono(
                                if self.cloud.keyword.is_empty() {
                                    "可换一个型号或灯效类目，或点右上角刷新重试".to_string()
                                } else {
                                    format!(
                                        "关键词「{}」无结果；可试更短的词、清空搜索或切换型号 / 类目",
                                        truncate(&self.cloud.keyword, 18)
                                    )
                                },
                                9.,
                                FAINT,
                            ))
                    }
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .py(px(100.))
                        .child(text_of("公开云端社区", 16., INK_SOFT, FontWeight::SEMIBOLD))
                        .child(mono("在侧栏选择来源型号与灯效类目，列表会自动读取", 9., FAINT))
                }
            };
            scroll = scroll.child(empty);
        } else {
            let cards = &self.cloud.cards;
            let mut rows = div().flex().flex_col().gap(px(10.)).pb(px(10.));
            let mut i = 0usize;
            while i < cards.len() {
                let mut row = div().flex().gap(px(10.));
                row = row.child(self.cloud_card(&cards[i], cx));
                if i + 1 < cards.len() {
                    row = row.child(self.cloud_card(&cards[i + 1], cx));
                } else {
                    row = row.child(div().flex_1());
                }
                rows = rows.child(row);
                i += 2;
            }
            scroll = scroll.child(rows);
        }
        main = main.child(scroll);

        // 底部状态 / 加载更多
        let mut footer = div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(8.))
            .border_t_1()
            .border_color(c(LINE2));
        let foot_left = if favorites_only {
            format!(
                "本地收藏命中 {} 条 · 仅保存在本机 mhub-favorites.json · 离线可看",
                thousand(total)
            )
        } else if total > 0 {
            format!("已显示 {loaded} / {} 条 · 公开只读接口 · 导入时在提示中保留原作者与云端 ID", thousand(total))
        } else {
            "公开只读接口 · 仅灯光类目 1002 静态 / 1003 GIF · 不登录、不上传".to_string()
        };
        footer = footer.child(mono(foot_left, 8.2, FAINT));
        if favorites_only {
            footer = footer.child(mono(
                if self.cloud.loading { "正在解码收藏…" } else if loaded > 0 { "本地收藏" } else { "" },
                9.,
                MUTED,
            ));
        } else if !self.cloud.cards.is_empty() {
            if self.cloud.loading {
                footer = footer.child(mono(
                    if self.cloud.loading_more { "正在加载下一页…" } else { "正在刷新列表…" },
                    9.,
                    MUTED,
                ));
            } else if !self.cloud.exhausted && (loaded as u64) < total {
                footer = footer.child(
                    div()
                        .id("cloud-load-more")
                        .debug_selector(|| "cloud-load-more".to_string())
                        .h(px(28.))
                        .px(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(c(LINE))
                        .flex()
                        .items_center()
                        .text_size(px(10.5))
                        .text_color(c(INK))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(0xffffff)))
                        .child("加载更多")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cloud_request(false);
                            cx.notify();
                        })),
                );
            } else {
                footer = footer.child(mono("已到末尾", 9., FAINT));
            }
        }
        main = main.child(footer);
        main
    }

    /// 「关于」页：版本、GitHub Releases 检查、下载校验与重启安装，以及本机适配声明。
    /// 灵感工坊顶部的 AI 服务配置：常用厂商预设、加密 Key、动态拉取可用模型。
    fn ai_settings_panel(&self, _window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let preset = creative::provider_preset(&self.ai.provider);
        let active = self.ai.effective();
        let active_name = creative::provider_preset(&self.ai.effective_provider).name;
        let typed_key = !self.ai_key_input.read(cx).value().trim().is_empty();
        let key_status = if typed_key { "已输入新密钥（待保存）" }
            else if self.ai.using_env { "环境变量密钥生效" }
            else if self.ai.key_provider == self.ai.provider && !self.ai.api_key.is_empty() { "已保存 · DPAPI 加密" }
            else if preset.key_optional { "本机服务可免密钥" } else { "未配置密钥" };
        let key_ready = typed_key
            || self.ai.using_env
            || (self.ai.key_provider == self.ai.provider && (!self.ai.api_key.is_empty() || preset.key_optional));
        let status_text = match &active {
            Some(cfg) => format!("当前生效 · {} · {}", active_name, cfg.sanitized_model()),
            None => "本地灵感引擎（未配置 AI）".into(),
        };
        let mut card = div().id("ai-config-panel").debug_selector(|| "ai-config-panel".to_owned())
            .flex().flex_col().gap(px(8.)).px(px(16.)).py(px(11.)).mb(px(12.)).rounded(px(4.))
            .bg(c(0xffffff)).border_1().border_color(c(if active.is_some() { 0xb9d8ff } else { LINE }))
            .child(div().flex().items_center().gap(px(9.))
                .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(c(if active.is_some() { 0x4f68ff } else { 0xc0bbad })))
                .child(mono("AI SERVICE / CONFIG", 8., FAINT))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("AI 服务配置"))
                .child(div().px(px(7.)).py(px(2.)).rounded_full().bg(c(if active.is_some() { 0xeaf1ff } else { PANEL }))
                    .text_size(px(8.5)).text_color(c(if active.is_some() { 0x315bc7 } else { MUTED })).child(status_text))
                .child(div().flex_1())
                .child(mono(key_status, 8.5, if key_ready { 0x0a8b72 } else { MUTED }))
                .child(about_button("ai-config-toggle", if self.ai.expanded { "收起配置" } else { "展开配置" }, false, true)
                    .h(px(27.)).px(px(11.)).text_size(px(9.5))
                    .on_click(cx.listener(|this, _, _, cx| { this.ai.expanded = !this.ai.expanded; cx.notify(); }))));
        if self.ai.expanded {
            let mut providers = div().flex().flex_wrap().items_center().gap(px(3.));
            for p in creative::AI_PROVIDERS {
                let selected = self.ai.provider == p.id;
                let id = p.id;
                let mut chip = div().id(format!("ai-provider-{}", p.id)).debug_selector(move || format!("ai-provider-{id}"))
                    .h(px(25.)).px(px(6.)).rounded(px(3.)).flex().items_center().gap(px(3.))
                    .text_size(px(9.5)).font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }).cursor_pointer()
                    .child(if selected { "● " } else { "" }).child(p.name)
                    .on_click(cx.listener(move |this, _, window, cx| this.ai_select_provider(id, window, cx)));
                chip = if selected { chip.bg(c(0x20325f)).text_color(c(0xffffff)) }
                    else { chip.bg(c(PANEL)).border_1().border_color(c(LINE2)).text_color(c(INK_SOFT)).hover(|s| s.bg(c(0xeeebe3))) };
                providers = providers.child(chip);
            }
            let field = |label: &'static str, hint: &'static str, input: Entity<InputState>| {
                div().flex().flex_col().gap(px(4.)).flex_1().min_w(px(0.))
                    .child(div().flex().items_center().gap(px(6.)).child(mono(label, 9., INK_SOFT)).child(mono(hint, 8.5, FAINT)))
                    .child(div().flex().items_center().h(px(34.)).rounded(px(3.)).border_1().border_color(c(0xc9c3b6)).bg(c(0xfdfcf9))
                        .px(px(10.))
                        .child(div().flex_1().min_w(px(0.)).h(px(28.))
                            .text_size(px(11.5)).text_color(c(INK)).child(Input::new(&input))))
            };
            let key_field = field("API KEY", if self.ai.using_env { "环境变量接管中；输入新 Key 可改为界面保存" } else { "仅 DPAPI 加密落盘，遮罩输入" }, self.ai_key_input.clone());
            let base_field = field("BASE URL", "https:// 或本机 loopback", self.ai_base_input.clone());
            let models_open = self.ai.models_open && !self.ai.models.is_empty();
            let raw_model = self.ai_model_input.read(cx).value().trim().to_ascii_lowercase();
            // 已选中的完整模型名打开时显示全部；开始键入片段 / 别的名字后才作为筛选词。
            let filter = if self.ai.models.iter().any(|m| m.to_ascii_lowercase() == raw_model) { String::new() } else { raw_model.clone() };
            let mut matched: Vec<&String> = self.ai.models.iter().filter(|m| filter.is_empty() || m.to_ascii_lowercase().contains(&filter)).collect();
            if let Some(ix) = matched.iter().position(|m| m.to_ascii_lowercase() == raw_model) {
                let selected = matched.remove(ix);
                matched.insert(0, selected);
            }
            let total_match = matched.len();
            let model_toggle_id = "ai-model-toggle";
            let mut model_control = div()
                .flex().items_center().h(px(34.)).rounded(px(3.))
                .border_1().border_color(c(if models_open { INK } else { 0xc9c3b6 })).bg(c(0xfdfcf9))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                    if event.keystroke.key == "escape" && this.ai.models_open {
                        this.ai.models_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(div().flex_1().min_w(px(0.)).h(px(28.)).pl(px(10.))
                    .debug_selector(|| "ai-model-input".to_owned())
                    .text_size(px(11.5)).text_color(c(INK)).child(Input::new(&self.ai_model_input)))
                .child(div().id(model_toggle_id).debug_selector(|| model_toggle_id.to_owned())
                    .w(px(30.)).h(px(32.)).flex_shrink_0().flex().items_center().justify_center()
                    .text_size(px(10.)).text_color(c(if models_open { INK } else { MUTED })).cursor_pointer()
                    .hover(|s| s.bg(c(0xece8de))).rounded_r(px(2.))
                    .child(if models_open { "▴" } else { "▾" })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.ai.models.is_empty() {
                            this.ai.notice = Some("还没有模型列表：先点「获取可用模型」，或直接手输模型名".into());
                            this.ai.notice_error = false;
                        } else {
                            this.ai.models_open = !this.ai.models_open;
                            if this.ai.models_open {
                                this.ai_model_input.update(cx, |input, cx| input.focus(window, cx));
                            }
                        }
                        cx.notify();
                    })));
            if models_open { model_control = model_control.border_color(c(0x4f68ff)); }
            let mut model_field = div().relative().w(px(252.)).flex_shrink_0().flex().flex_col().gap(px(4.))
                .child(div().flex().items_center().gap(px(6.))
                    .child(mono("MODEL", 9., INK_SOFT))
                    .child(mono(if self.ai.models.is_empty() { "手输模型名" } else if models_open { "输入筛选 · 点选模型" } else { "点击展开 / 输入筛选" }, 8.5, FAINT)))
                .child(model_control);
            if models_open {
                let mut list = div().id("ai-model-list").debug_selector(|| "ai-model-list".to_owned())
                    .absolute().top(px(54.)).right(px(0.)).w(px(448.)).max_h(px(232.))
                    .rounded(px(4.)).border_1().border_color(c(LINE)).bg(c(CARD))
                    .flex().flex_col().py(px(3.)).overflow_y_scroll();
                list = list.child(div().px(px(10.)).pt(px(4.)).pb(px(5.)).flex().items_center().justify_between()
                    .border_b_1().border_color(c(LINE2))
                    .child(mono(format!("可用 {} · 匹配 {} · 输入关键词继续筛选", self.ai.models.len(), total_match), 8.5, MUTED))
                    .child(mono("点 ▴ 收起", 8., FAINT)));
                if matched.is_empty() {
                    list = list.child(div().px(px(10.)).py(px(10.)).text_size(px(10.5)).text_color(c(MUTED))
                        .child("没有匹配的模型；可以直接保存手输的模型名，或改关键词。"));
                } else {
                    for (idx, name) in matched.iter().enumerate() {
                        let selected = name.to_ascii_lowercase() == raw_model;
                        let chosen = (*name).clone();
                        let mut option = div().id(format!("ai-model-option-{idx}"))
                            .debug_selector(move || format!("ai-model-option-{idx}"))
                            .h(px(28.)).mx(px(4.)).px(px(8.)).rounded(px(2.))
                            .flex().items_center().gap(px(8.)).cursor_pointer()
                            .text_size(px(10.5)).text_color(c(if selected { INK } else { INK_SOFT }))
                            .child(div().flex_1().min_w(px(0.)).overflow_hidden().child(mono(truncate(name, 56), 10., if selected { INK } else { INK_SOFT })))
                            .child(mono(if selected { "✓ 当前" } else { "" }, 8.5, MINT))
                            .on_click(cx.listener(move |this, _, window, cx| this.ai_pick_model(chosen.clone(), window, cx)));
                        option = if selected { option.bg(c(0xedf3ff)).font_weight(FontWeight::SEMIBOLD) }
                            else { option.hover(|s| s.bg(c(0xf2f0ea))) };
                        list = list.child(option);
                    }
                }
                model_field = model_field.child(deferred(list));
            }
            let busy = self.ai.is_busy();
            let mut fetch_btn = about_button("ai-fetch-models", if busy { "正在获取模型…" } else { "获取可用模型" }, false, !busy);
            if !busy {
                fetch_btn = fetch_btn.on_click(cx.listener(|this, _, _, cx| this.ai_fetch_models(cx)));
            }
            card = card
                .child(providers)
                .child(div().flex().items_end().gap(px(8.))
                    .child(div().id("ai-key-field").w(px(360.)).flex_shrink_0()
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                            if this.ai.models_open { this.ai.models_open = false; cx.notify(); }
                        }))
                        .child(key_field))
                    .child(div().id("ai-base-field").flex_1().min_w(px(0.)).debug_selector(|| "ai-base-field".to_owned())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                            if this.ai.models_open { this.ai.models_open = false; cx.notify(); }
                        }))
                        .child(base_field))
                    .child(model_field))
                .child(div().flex().items_center().gap(px(8.))
                    .child(fetch_btn)
                    .child(about_button("ai-save-config", "保存配置", true, true)
                        .on_click(cx.listener(|this, _, window, cx| this.ai_save_config(window, cx))))
                    .child(about_button("ai-clear-config", "清除已保存配置", false, true)
                        .h(px(28.)).px(px(11.)).text_size(px(9.5))
                        .on_click(cx.listener(|this, _, window, cx| this.ai_clear_config(window, cx))))
                    .child(div().flex_1())
                    .child(mono(preset.hint, 8.5, FAINT)));
            if let Some(n) = &self.ai.notice {
                card = card.child(div().px(px(9.)).py(px(6.)).rounded(px(3.))
                    .bg(c(if self.ai.notice_error { 0xfff0eb } else { 0xedf7f3 }))
                    .text_size(px(9.5)).text_color(c(if self.ai.notice_error { 0xb43d12 } else { 0x0d735d })).child(n.clone()));
            }
        } else if self.ai.notice_error {
            if let Some(n) = &self.ai.notice {
                card = card.child(div().text_size(px(9.)).text_color(c(CORAL)).child(n.clone()));
            }
        }
        card
    }

    /// 05 灵感工坊：一句话生成、云端种子衍生、音乐质感画像与推荐。
    fn creative_page(&self, _window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let ai_panel = self.ai_settings_panel(_window, cx);
        let ai = self.ai.effective();
        let active_provider = creative::provider_preset(&self.ai.effective_provider).name;
        let busy = self.creative.is_busy();
        let audio = self.hub.audio.snapshot();
        let insight = creative::audio_insight(&audio);
        let recs = self.creative.advisor.recommendations();
        let recs_ready = self.creative.advisor.ready();
        let recs_filled = self.creative.advisor.filled();
        let generate_label = if busy { "正在构思…" } else if ai.is_some() { "AI 生成" } else { "本地生成" };
        let provider_hint: &'static str = match &ai {
            Some(_) => "AI 仅接收文字与摘要信息，不上传原始画面或音频。",
            None => "本地生成无需联网；需要 AI 编导时展开上方「AI 服务配置」。",
        };
        const EXAMPLES: [&str; 4] = [
            "深海荧光蓝到薄荷青，像极光流动，少量星点闪烁",
            "暖橙落日渐变到紫罗兰，用复古声浪条纹铺满键盘",
            "粉白糖樱爱心，中心更亮，缓慢心跳脉冲",
            "新年红金折光，锐利闪电与热闹的节拍星火",
        ];
        let header = div()
            .flex().items_end().justify_between().pb(px(12.))
            .child(
                div().flex().flex_col().gap(px(3.))
                    .child(mono("CREATE / PROMPT · VARIATION · MUSIC", 8., FAINT))
                    .child(div().text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("灵感工坊"))
                    .child(div().text_size(px(11.5)).text_color(c(MUTED)).child("用一句话、一个云端种子，或此刻的音乐质感，得到可以直接上键盘的灯效。")),
            )
            .child(
                div().flex().items_center().gap(px(8.)).pb(px(4.))
                    .child(div().px(px(9.)).py(px(5.)).rounded_full().bg(c(if ai.is_some() { 0xe8f2ff } else { 0xe6f7f1 }))
                        .text_size(px(9.5)).font_weight(FontWeight::MEDIUM).text_color(c(if ai.is_some() { 0x2864c7 } else { 0x0a7f65 }))
                        .child(if ai.is_some() { format!("AI 编导 · {}", active_provider) } else { "本地灵感引擎".into() }))
                    .child(div().px(px(9.)).py(px(5.)).rounded_full().bg(c(PANEL)).border_1().border_color(c(LINE))
                        .text_size(px(9.5)).text_color(c(INK_SOFT)).child("所有结果先预览，再应用")),
            );

        // ── 文字创作卡 ─────────────────────────────────────────────
        let mut mode_row = div().flex().items_center().gap(px(6.));
        for (m, id, label) in [
            (creative::CreativeMode::Static, "creative-mode-static", "静态预设"),
            (creative::CreativeMode::Animation, "creative-mode-animation", "动态动画"),
        ] {
            let active = self.creative.mode == m;
            let mut b = div().id(id).debug_selector(move || id.to_owned()).h(px(30.)).px(px(13.)).rounded(px(3.))
                .flex().items_center().gap(px(6.)).cursor_pointer().text_size(px(11.)).font_weight(FontWeight::MEDIUM)
                .child(if m == creative::CreativeMode::Animation { "≋ " } else { "▦ " })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| { this.creative.mode = m; cx.notify(); }));
            if active {
                b = b.bg(c(INK)).text_color(c(0xffffff)).hover(|s| s.bg(c(0x2f2d29)));
            } else {
                b = b.bg(c(0xffffff)).border_1().border_color(c(LINE)).text_color(c(INK_SOFT)).hover(|s| s.bg(c(PANEL)));
            }
            mode_row = mode_row.child(b);
        }
        mode_row = mode_row.child(div().flex_1()).child(mono("描述越具体，构图与配色越贴近你的想象", 8.5, FAINT));

        let mut generate_btn = div().id("creative-generate").debug_selector(|| "creative-generate".to_owned())
            .h(px(36.)).px(px(20.)).rounded(px(3.)).flex().items_center().justify_center().gap(px(7.))
            .text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(generate_label);
        if busy || self.creative_prompt.read(cx).value().trim().is_empty() {
            generate_btn = generate_btn.bg(c(0xd8d3c8)).text_color(c(0xffffff));
        } else {
            generate_btn = generate_btn.bg(c(0xff5a1f)).text_color(c(0xffffff)).cursor_pointer()
                .hover(|s| s.bg(c(0xe84812))).on_click(cx.listener(|this, _, _, cx| this.creative_generate(cx)));
        }
        let mut examples_row = div().flex().flex_wrap().items_center().gap(px(6.));
        for (idx, example) in EXAMPLES.iter().enumerate() {
            examples_row = examples_row.child(
                div().id(format!("creative-example-{idx}")).debug_selector(move || format!("creative-example-{idx}"))
                    .px(px(9.)).h(px(25.)).rounded_full().bg(c(0xf1eee6)).border_1().border_color(c(LINE2))
                    .flex().items_center().text_size(px(9.5)).text_color(c(INK_SOFT)).cursor_pointer()
                    .hover(|s| s.bg(c(0xffffff)).border_color(c(LINE)))
                    .child(format!("例 {} · {}", idx + 1, truncate(example, 20)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.creative_prompt.update(cx, |input, cx| input.set_value(example.to_string(), window, cx));
                        cx.notify();
                    })),
            );
        }
        let composer = div().flex().flex_col().gap(px(10.)).p(px(18.)).rounded(px(4.))
            .bg(c(0xffffff)).border_1().border_color(c(LINE))
            .child(div().flex().items_center().justify_between()
                .child(div().flex().items_center().gap(px(8.))
                    .child(mono("01 / DESCRIBE", 8., FAINT))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("一句话，点亮它")))
                .child(mono("HSV / PATTERN / MOTION", 8., FAINT)))
            .child(div().flex().items_center().h(px(40.)).rounded(px(4.)).border_1().border_color(c(0xc9c3b6)).bg(c(0xfdfcf9))
                .px(px(12.))
                .child(div().flex_1().min_w(px(0.)).h(px(34.))
                    .text_size(px(13.)).text_color(c(INK)).child(Input::new(&self.creative_prompt))))
            .child(examples_row)
            .child(div().flex().items_center().gap(px(10.))
                .child(mode_row)
                .child(generate_btn))
            .child(div().text_size(px(9.)).text_color(c(FAINT)).child(provider_hint));

        let notice_card = self.creative.notice.as_ref().map(|msg| {
            let is_busy = busy;
            div().px(px(12.)).py(px(8.)).rounded(px(3.)).bg(c(if is_busy { 0xf0f4ff } else { 0xfff5e8 }))
                .border_1().border_color(c(if is_busy { 0xcfdcff } else { 0xffd8ad }))
                .text_size(px(10.)).text_color(c(if is_busy { 0x315bc7 } else { 0x8a4a12 })).child(msg.clone())
        });

        // ── 成品预览 ───────────────────────────────────────────────
        let result_card = if let Some(out) = &self.creative.output {
            let poster = out.poster_frame().to_vec();
            let is_anim = out.mode == creative::CreativeMode::Animation;
            let parent = out.parent_cloud_id.map(|id| format!("衍生自 #{id} · {}", out.parent_title.as_deref().map(|s| truncate(s, 14)).unwrap_or_default()));
            let provider_color = if out.provider.contains("AI") { 0x4f68ff } else { 0x0a9b7b };
            let palette_dots = out.recipe.as_ref().map(|r| {
                let mut dots = div().flex().items_center().gap(px(5.));
                for col in r.palette { dots = dots.child(div().w(px(16.)).h(px(16.)).rounded_full().bg(hex_rgb(col)).border_1().border_color(ca(0x30000000))); }
                dots
            });
            let mut preview_meta = div().flex().flex_col().gap(px(8.)).flex_1()
                .child(div().flex().items_center().gap(px(6.))
                    .child(div().px(px(7.)).py(px(3.)).rounded(px(2.)).bg(c(0x263244)).text_size(px(9.)).text_color(c(0x9fe3d2)).child(out.mode.label()))
                    .child(div().px(px(7.)).py(px(3.)).rounded(px(2.)).bg(c(0x263244)).text_size(px(9.)).text_color(c(0xc7d2e5)).child(if is_anim { "循环 GIF · 应用后播放" } else { "88 槽 · 逐键 RGB" })))
                .child(div().text_size(px(10.)).text_color(c(0xd8deea)).child(format!("{} 帧 · {:.2} 秒 · 预览取代表帧", out.frame_count(), out.duration_ms() as f32 / 1000.0)))
                .child(mono(format!("seed {:08X}", out.seed & 0xffff_ffff), 8.5, 0x8fa0b8));
            if let Some(dots) = palette_dots { preview_meta = preview_meta.child(dots); }
            if let Some(p) = parent { preview_meta = preview_meta.child(div().text_size(px(9.)).text_color(c(0x9fe3d2)).child(p)); }
            let mut card = div().flex().flex_col().gap(px(10.)).p(px(18.)).rounded(px(4.))
                .bg(c(0xffffff)).border_1().border_color(c(LINE))
                .child(div().flex().items_center().justify_between()
                    .child(div().flex().items_center().gap(px(8.))
                        .child(mono("02 / RESULT", 8., FAINT))
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child(out.title.clone())))
                    .child(div().px(px(8.)).py(px(3.)).rounded_full().bg(ca(match provider_color { 0x4f68ff => 0x183366ff, _ => 0x1846a179 }))
                        .text_size(px(9.)).font_weight(FontWeight::MEDIUM).text_color(c(provider_color)).child(out.provider.clone())))
                .child(div().text_size(px(10.5)).text_color(c(INK_SOFT)).child(out.description.clone()))
                .child(div().flex().gap(px(16.)).items_center().p(px(14.)).rounded(px(4.)).bg(c(0x171b22)).border_1().border_color(c(0x242b37))
                    .child(self.preset_keyboard_preview(&poster, true))
                    .child(preview_meta))
                .child(div().flex().items_center().gap(px(8.))
                    .child(about_button("creative-apply", "应用并查看大键盘", true, !busy)
                        .on_click(cx.listener(|this, _, _, cx| this.creative_apply(cx))))
                    .child(about_button("creative-save", "保存到场景", false, !busy)
                        .on_click(cx.listener(|this, _, _, cx| this.creative_save_scene(cx))))
                    .child(div().flex_1())
                    .child(mono(if is_anim { "保存后写入 generated/*.gif" } else { "保存为独立手绘场景" }, 8., FAINT)));
            if let Some(n) = notice_card { card = card.child(n); }
            card
        } else {
            let mut empty = div().flex().flex_col().gap(px(10.)).p(px(18.)).rounded(px(4.))
                .bg(c(0xffffff)).border_1().border_color(c(LINE))
                .child(mono("02 / RESULT", 8., FAINT))
                .child(div().flex().items_center().gap(px(12.)).py(px(10.))
                    .child(div().w(px(46.)).h(px(46.)).rounded(px(4.)).bg(c(PANEL)).border_1().border_color(c(LINE2))
                        .flex().items_center().justify_center().text_size(px(20.)).text_color(c(FAINT)).child("✦"))
                    .child(div().flex().flex_col().gap(px(3.))
                        .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(c(INK_SOFT)).child("你的第一束光会出现在这里"))
                        .child(div().text_size(px(10.)).text_color(c(MUTED)).child("静态是一张逐键配方，动画是连续的 24 帧循环；也可以让右边「云端种子」或「音乐画像」来开场。"))))
                .child(div().h(px(1.)).bg(c(LINE2)))
                .child(div().flex().items_center().gap(px(14.))
                    .child(mono("静态 → Paint 逐键", 9., MUTED))
                    .child(mono("动画 → GIF 循环", 9., MUTED))
                    .child(mono("不改动云端原预设", 9., MUTED))
                    .child(div().flex_1())
                    .child(mono("LOCAL FIRST", 8., FAINT)));
            if let Some(n) = notice_card { empty = empty.child(n); }
            empty
        };

        let left_col = div().flex().flex_col().gap(px(12.)).flex_1().min_w(px(0.)).child(composer).child(result_card);

        // ── 音乐质感画像（只读分析）───────────────────────────────
        let mut audio_card = div().flex().flex_col().gap(px(9.)).p(px(16.)).rounded(px(4.))
            .bg(c(0xffffff)).border_1().border_color(c(LINE))
            .child(div().flex().items_center().justify_between()
                .child(mono("MUSIC TEXTURE / LIVE", 8., FAINT))
                .child(div().flex().items_center().gap(px(5.))
                    .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(c(if audio.active { 0x00b88c } else { 0xb8b1a3 })))
                    .child(mono(if audio.active { "采集中" } else { "未采集" }, 8.5, if audio.active { 0x07856c } else { FAINT }))))
            .child(div().flex().items_center().justify_between().gap(px(8.))
                .child(div().flex().flex_col().gap(px(2.)).flex_1()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("此刻的音色，适合什么光"))
                    .child(div().text_size(px(9.)).text_color(c(MUTED)).child("频谱质心 / 平坦度 / 瞬态 / 低频能量 → 3 个候选")))
                .child({
                    let id = "creative-audio-toggle";
                    let mut b = div().id(id).debug_selector(|| id.to_owned()).h(px(29.)).px(px(10.)).rounded(px(3.))
                        .flex().items_center().text_size(px(9.5)).font_weight(FontWeight::MEDIUM).cursor_pointer()
                        .child(if audio.active { "停止分析" } else { "采集系统声音" })
                        .on_click(cx.listener(|this, _, _, cx| this.creative_start_audio(cx)));
                    b = if audio.active { b.border_1().border_color(c(LINE)).bg(c(0xffffff)).text_color(c(INK_SOFT)).hover(|s| s.bg(c(PANEL))) }
                        else { b.bg(c(0x1e8f79)).text_color(c(0xffffff)).hover(|s| s.bg(c(0x177563))) };
                    b
                }))
            .child(div().text_size(px(8.5)).text_color(c(FAINT)).child("仅本机分析系统回环音频的低层声学特征；不上传音频，不写键盘。不是乐器识别。"));

        let metric = |label: &'static str, value: f32, detail: &'static str, color: u32, active: bool| {
            let v = value.clamp(0.0, 1.0);
            div().flex().items_center().gap(px(8.)).h(px(20.))
                .child(div().w(px(103.)).text_size(px(9.5)).text_color(c(INK_SOFT)).child(label))
                .child(div().flex_1().h(px(6.)).rounded_full().bg(c(0xece8df)).overflow_hidden()
                    .child(div().h_full().w(px(if active { 176.0 * v } else { 0.0 })).rounded_full().bg(c(color))))
                .child(mono(format!("{:>3.0}%", if active { v * 100.0 } else { 0.0 }), 8.5, if active { INK_SOFT } else { FAINT }))
                .child(div().w(px(50.)).text_size(px(8.)).text_color(c(FAINT)).child(detail))
        };
        let live = audio.active && audio.music_active;
        if audio.active {
            let brightness_text = if insight.brightness > 0.56 { "明亮" } else if insight.brightness < 0.32 { "暖暗" } else { "均衡" };
            let texture_text = if insight.texture() > 0.55 { "宽带" } else if insight.texture() < 0.2 { "音调" } else { "湿润" };
            let pulse_text = if insight.pulse > 0.55 { "强劲" } else if insight.pulse < 0.18 { "舒缓" } else { "律动" };
            audio_card = audio_card
                .child(div().flex().flex_col().gap(px(3.)).pt(px(2.))
                    .child(metric("频谱亮度", insight.brightness, brightness_text, 0x35a7ff, live))
                    .child(metric("暖色倾向", insight.warmth(), if insight.warmth() > 0.6 { "偏暖" } else { "偏冷" }, 0xff8d4a, live))
                    .child(metric("宽带质感", insight.texture(), texture_text, 0x8a6dff, live))
                    .child(metric("节拍瞬态", insight.pulse, pulse_text, 0x00b88c, live))
                    .child(metric("音乐能量", insight.energy, if insight.energy > 0.55 { "充沛" } else { "轻柔" }, 0xffcc45, live))
                    .child(mono(format!("低频能量 {:.0}% · 平滑平坦度 {:.3} · 32 段 FFT → 150 帧稳定窗（约 5 秒）", audio.bass * 100.0, audio.flatness), 8., FAINT)));
            if !live {
                audio_card = audio_card.child(div().p(px(9.)).rounded(px(3.)).bg(c(0xf4f1ea)).text_size(px(9.5)).text_color(c(MUTED)).child("采集已开启，等待音乐活动（播放系统声音或游戏音效）…"));
            } else if !recs_ready {
                let progress = (recs_filled as f32 / creative::RECOMMENDATION_WINDOW_FRAMES as f32).clamp(0.0, 1.0);
                audio_card = audio_card.child(
                    div().flex().flex_col().gap(px(7.)).p(px(10.)).rounded(px(3.)).bg(c(0xf4f1ea))
                        .child(div().flex().items_center().justify_between()
                            .child(div().text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(c(INK_SOFT)).child("正在稳定音色窗口…"))
                            .child(mono(format!("{} / {} 帧", recs_filled, creative::RECOMMENDATION_WINDOW_FRAMES), 8.5, MUTED)))
                        .child(div().h(px(5.)).w_full().rounded_full().bg(c(0xe3dfd6)).overflow_hidden()
                            .child(div().h_full().w(relative(progress)).rounded_full().bg(c(0x00a984))))
                        .child(div().text_size(px(9.)).text_color(c(MUTED)).child("约 5 秒后给出 3 个候选；窗口未满时不展示或应用半成品推荐。")));
            } else {
                for (i, rec) in recs.iter().enumerate() {
                    let score_pct = (rec.score.max(0.0) * 100.0).round() as u32;
                    let chosen = rec.clone();
                    audio_card = audio_card.child(
                        div().flex().flex_col().gap(px(4.)).p(px(9.)).rounded(px(3.)).bg(c(0xf7f5ef)).border_1().border_color(c(LINE2))
                            .child(div().flex().items_center().gap(px(6.))
                                .child(mono(format!("#{}", i + 1), 8., FAINT))
                                .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child(rec.title))
                                .child(div().flex().items_center().gap(px(3.))
                                    .child(div().w(px(9.)).h(px(9.)).rounded_full().bg(hex_rgb(rec.from)))
                                    .child(div().w(px(9.)).h(px(9.)).rounded_full().bg(hex_rgb(rec.to)))
                                    .child(div().w(px(9.)).h(px(9.)).rounded_full().bg(hex_rgb(rec.accent))))
                                .child(div().flex_1())
                                .child(mono(format!("匹配 {score_pct}"), 8., MINT)))
                            .child(div().text_size(px(9.)).text_color(c(INK_SOFT)).child(rec.reason.clone()))
                            .child(div().flex().items_center().gap(px(6.))
                                .child(mono(effect_meta(rec.effect).name, 8.5, MUTED))
                                .child(div().flex_1())
                                .child(about_button(
                                    match i { 0 => "creative-rec-0", 1 => "creative-rec-1", _ => "creative-rec-2" },
                                    "应用此方案", false, true,
                                ).h(px(25.)).px(px(10.)).text_size(px(9.5)).on_click(cx.listener(move |this, _, _, cx| this.creative_apply_audio(chosen.clone(), cx)))))
                    );
                }
            }
        } else {
            audio_card = audio_card.child(div().rounded(px(3.)).bg(c(0xf4f1ea)).p(px(12.)).flex().flex_col().gap(px(4.))
                .child(div().text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(c(INK_SOFT)).child("还没有听到音乐"))
                .child(div().text_size(px(9.5)).text_color(c(MUTED)).child("点右上「采集系统声音」只启动本机分析，不需要点亮键盘，也不会自动改写当前灯效。")));
        }

        // ── 云端种子变奏 ───────────────────────────────────────────
        let mut seeds = div().flex().flex_col().gap(px(7.)).p(px(16.)).rounded(px(4.))
            .bg(c(0xffffff)).border_1().border_color(c(LINE))
            .child(div().flex().items_center().justify_between()
                .child(mono("CLOUD SEED / REMIX", 8., FAINT))
                .child(mono(format!("{} 条 · 公开来源保留", self.cloud.cards.len()), 8., FAINT)))
            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("在原预设上继续生长"))
            .child(div().text_size(px(9.)).text_color(c(MUTED)).child("读取已转换的 Field75 帧与时机，只改颜色 / 明暗 / 节奏；不改原预设，不上传社区。"));
        let mut kind_tabs = div().flex().items_center().gap(px(5.));
        for (kind, id, label) in [
            (mhub::CloudKind::Still, "creative-seed-still", "静态种子"),
            (mhub::CloudKind::Gif, "creative-seed-gif", "GIF 种子"),
        ] {
            let active = self.cloud.kind == kind;
            let mut b = div().id(id).debug_selector(move || id.to_owned()).h(px(27.)).px(px(11.)).rounded(px(3.))
                .flex().items_center().text_size(px(10.)).font_weight(FontWeight::MEDIUM).cursor_pointer()
                .child(label).on_click(cx.listener(move |this, _, _, cx| { this.cloud_select_kind(kind); cx.notify(); }));
            b = if active { b.bg(c(INK)).text_color(c(0xffffff)) } else { b.bg(c(PANEL)).border_1().border_color(c(LINE2)).text_color(c(INK_SOFT)).hover(|s| s.bg(c(0xeeebe3))) };
            kind_tabs = kind_tabs.child(b);
        }
        seeds = seeds.child(kind_tabs);
        let seed_kind_label = if self.cloud.kind == mhub::CloudKind::Gif { "GIF" } else { "静态" };
        if (self.cloud.loading || !self.cloud.attempted) && self.cloud.cards.is_empty() {
            seeds = seeds.child(div().py(px(14.)).flex().items_center().justify_center().text_size(px(10.)).text_color(c(MUTED)).child(format!("正在载入云端{seed_kind_label}预设…")));
        } else if self.cloud.cards.is_empty() && self.cloud.error.is_some() {
            let msg = self.cloud.error.clone().unwrap_or_default();
            seeds = seeds.child(div().py(px(8.)).flex().flex_col().gap(px(6.))
                .child(div().text_size(px(10.)).text_color(c(CORAL)).child(format!("载入失败：{}", truncate(&msg, 46))))
                .child(about_button("creative-seed-retry", "重试载入", false, true).on_click(cx.listener(|this, _, window, cx| this.cloud_reload_all(window, cx)))));
        } else if self.cloud.cards.is_empty() && !self.cloud.keyword.is_empty() {
            let keyword = truncate(&self.cloud.keyword, 16);
            seeds = seeds.child(div().py(px(8.)).flex().flex_col().gap(px(6.))
                .child(div().text_size(px(10.)).text_color(c(INK_SOFT)).child(format!("搜索「{keyword}」没有命中可用的云端种子。")))
                .child(about_button("creative-seed-clear", "清除搜索并查看全部", false, true).on_click(cx.listener(|this, _, window, cx| this.cloud_reload_all(window, cx)))));
        } else if self.cloud.cards.is_empty() {
            seeds = seeds.child(div().py(px(8.)).flex().flex_col().gap(px(6.))
                .child(div().text_size(px(10.)).text_color(c(MUTED)).child(format!("当前类目暂无可用云端{seed_kind_label}种子。")))
                .child(about_button("creative-seed-retry", "重新载入", false, true).on_click(cx.listener(|this, _, window, cx| this.cloud_reload_all(window, cx)))));
        } else {
            let mut shown = 0usize;
            for card in self.cloud.cards.iter() {
                if shown >= 4 { break; }
                let Some(draft) = card.draft.clone() else { continue };
                if draft.frames.is_empty() { continue; }
                shown += 1;
                let id_u = draft.id;
                let title = truncate(&card.title, 18);
                let seed_draft = draft.clone();
                let active = !busy && ai.is_some();
                seeds = seeds.child(
                    div().flex().items_center().gap(px(7.)).p(px(7.)).rounded(px(3.)).bg(c(0xf7f5ef)).border_1().border_color(c(LINE2))
                        .child(div().w(px(30.)).h(px(22.)).rounded(px(2.)).bg(hex_rgb(draft.frames.first().and_then(|f| f.iter().find(|c| **c != [0,0,0]).copied()).unwrap_or([60,64,72]))))
                        .child(div().flex().flex_col().flex_1().min_w(px(0.))
                            .child(div().text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(c(INK)).child(title))
                            .child(mono(format!("#{} · {} 帧 · {}", id_u, draft.frames.len(), draft.device), 8., FAINT)))
                        .child(div().id(format!("creative-vary-{id_u}")).debug_selector(move || format!("creative-vary-{id_u}"))
                            .h(px(26.)).px(px(10.)).rounded(px(3.)).bg(c(if active { 0x4f68ff } else { 0x1b6f5d }))
                            .flex().items_center().text_size(px(9.5)).font_weight(FontWeight::MEDIUM).text_color(c(0xffffff)).cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .child(if ai.is_some() { "AI 变奏" } else { "生成变奏" })
                            .on_click(cx.listener(move |this, _, _, cx| this.creative_vary(seed_draft.clone(), cx)))),
                );
            }
            if shown == 0 {
                seeds = seeds.child(div().py(px(12.)).text_size(px(10.)).text_color(c(MUTED)).child("这一页没有可用的已转换预设；切到另一类种子，或到云端社区刷新。"));
            }
            seeds = seeds.child(div().flex().items_center().gap(px(6.))
                .child(mono("先在上面写一句期望，再点变奏；留空则自动选配色方向。", 8., FAINT)));
        }

        let right_col = div().w(px(356.)).flex_shrink_0().flex().flex_col().gap(px(12.)).child(audio_card).child(seeds);

        div().id("creative-page").debug_selector(|| "creative-page".to_owned())
            .flex().flex_col().flex_1().min_w(px(0.)).min_h(px(0.)).overflow_y_scroll()
            .px(px(28.)).pt(px(16.)).pb(px(20.))
            .child(header)
            .child(ai_panel)
            .child(div().flex().items_start().gap(px(14.)).child(left_col).child(right_col))
    }

    fn about_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let version = updater::CURRENT_VERSION;
        let connected = *self.hub.connected.lock().unwrap();
        let state = &self.about.state;
        let status_label = self.about.status_label();
        let (accent, badge_bg, badge_fg, headline, desc): (u32, u32, u32, String, String) =
            match state {
                UpdateUiState::Idle => (
                    INK_SOFT,
                    0xece9e2,
                    MUTED,
                    "检查是否有新版本".into(),
                    "从公开 GitHub Releases 获取最新正式版；只读取版本与发布说明，不上传设备、场景或使用数据。".into(),
                ),
                UpdateUiState::Checking => (
                    0x4f7dff,
                    0xe8edff,
                    0x3455c4,
                    "正在检查更新…".into(),
                    "正在连接 GitHub API 的 /releases/latest · 只比较语义版本，不自动安装预发布版。".into(),
                ),
                UpdateUiState::UpToDate { release } => (
                    MINT,
                    0xe3f3ed,
                    0x006f58,
                    "当前已是最新正式版".into(),
                    format!(
                        "本机 v{version} · GitHub 最新正式版 {} · {}",
                        release.tag, release.title
                    ),
                ),
                UpdateUiState::Available { release } => {
                    let hint = if release.install.is_some() {
                        format!(
                            "当前 v{version} → 最新 {}。下载后核对 SHA-256 与 PE 文件头，再退出应用、替换并自动重启。",
                            release.tag
                        )
                    } else {
                        format!(
                            "发现 {}，但该 Release 没有带摘要的 Field75HE.exe 安装包，请打开发布页面手动下载。",
                            release.tag
                        )
                    };
                    (0xff5a1f, 0xffe9dd, 0xb33515, format!("发现新版本 {}", release.tag), hint)
                }
                UpdateUiState::Downloading { release, .. } => (
                    0x4f7dff,
                    0xe8edff,
                    0x3455c4,
                    format!("正在下载 {}", release.tag),
                    "下载到当前程序旁的 .update 暂存文件；在大小与 SHA-256 校验全部通过前，不会改动正在运行的版本。".into(),
                ),
                UpdateUiState::Ready { release, .. } => (
                    MINT,
                    0xe3f3ed,
                    0x006f58,
                    format!("{} 已下载并通过校验", release.tag),
                    "点「立即重启并安装」后应用退出；独立安装助手会备份旧版为 .old、替换程序并重新启动。若程序正在输出灯效，请先交还键盘。".into(),
                ),
                UpdateUiState::Installing { release } => (
                    MINT,
                    0xe3f3ed,
                    0x006f58,
                    format!("正在切换到 {}…", release.tag),
                    "安装助手正在等待旧进程退出，随后替换并启动新版本。".into(),
                ),
                UpdateUiState::Error { message } => (
                    CORAL,
                    0xf6ebe6,
                    CORAL,
                    "这次没有完成更新".into(),
                    message.clone(),
                ),
            };

        // ---------- 顶部版本铭牌 ----------
        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .pb(px(14.))
            .border_b_1()
            .border_color(c(LINE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(mono("ABOUT / VERSION & UPDATES", 8.5, FAINT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(text_of("关于 Field75", 30., INK, FontWeight::SEMIBOLD))
                            .child(mono("DESKTOP CONSOLE · WINDOWS x64", 9.5, MUTED)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(c(MUTED))
                            .child("版本、发布记录与应用更新。只连接本项目公开的 GitHub Releases。"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.))
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(36.))
                            .text_color(c(INK))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("v{version}")),
                    )
                    .child(mono("CURRENT VERSION", 7.5, FAINT)),
            );

        // ---------- 左：更新主卡 ----------
        let mut update_body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(18.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(mono("APPLICATION UPDATE", 8.5, FAINT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .px(px(9.))
                            .rounded(px(3.))
                            .bg(c(badge_bg))
                            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(c(accent)))
                            .child(mono(status_label, 9., badge_fg)),
                    ),
            )
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(INK))
                    .child(headline),
            )
            .child(
                div()
                    .max_w(px(720.))
                    .text_size(px(11.5))
                    .text_color(c(if matches!(state, UpdateUiState::Error { .. }) { CORAL } else { MUTED }))
                    .child(desc),
            );

        // 下载进度：相对宽度条 + 已下载 / 总量。
        if let UpdateUiState::Downloading { release, got, total } = state {
            let total = if *total > 0 {
                *total
            } else {
                release.install.as_ref().map(|asset| asset.size).unwrap_or(0)
            };
            let frac = if total > 0 {
                (*got as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            update_body = update_body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .pt(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(mono(
                                format!(
                                    "{:.1} / {:.1} MB",
                                    *got as f64 / 1_048_576.0,
                                    total as f64 / 1_048_576.0
                                ),
                                9.5,
                                INK_SOFT,
                            ))
                            .child(mono(format!("{:.0}%", frac * 100.0), 9.5, INK)),
                    )
                    .child(
                        div()
                            .h(px(8.))
                            .w_full()
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(c(0xe3e0d8))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(frac))
                                    .rounded(px(4.))
                                    .bg(c(0x4f7dff)),
                            ),
                    ),
            );
        }

        if let UpdateUiState::Ready { release, staged, bytes } = state {
            if let Some(asset) = release.install.as_ref() {
                update_body = update_body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(ca(0x008f7240))
                        .bg(c(0xedf7f3))
                        .child(mono("READY", 8., 0x006f58).font_weight(FontWeight::SEMIBOLD))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(10.5))
                                .text_color(c(INK_SOFT))
                                .child(format!(
                                    "{} · {:.1} MB · SHA-256 已校验",
                                    staged
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "Field75HE.exe.update".into()),
                                    if *bytes > 0 { *bytes as f64 / 1_048_576.0 } else { asset.size as f64 / 1_048_576.0 }
                                )),
                        ),
                );
            }
        }

        if let UpdateUiState::UpToDate { release } = state {
            let date: String = release.published_at.chars().take(10).collect();
            update_body = update_body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(c(LINE2))
                    .bg(c(PANEL))
                    .child(mono("LATEST", 8., 0x006f58).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(10.5))
                            .text_color(c(INK_SOFT))
                            .child(format!("{} · 发布于 {date}", release.title)),
                    )
                    .child(mono(&release.tag, 9., MUTED)),
            );
        }

        let show_release = match state {
            UpdateUiState::Available { release }
            | UpdateUiState::Downloading { release, .. }
            | UpdateUiState::Ready { release, .. } => Some(release),
            _ => None,
        };
        if let Some(release) = show_release {
            let mut notes = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(13.))
                .rounded(px(3.))
                .border_1()
                .border_color(c(LINE2))
                .bg(c(PANEL))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb(px(2.))
                        .child(mono(format!("RELEASE NOTES · {}", release.tag), 8., FAINT))
                        .child(mono(
                            format!(
                                "发布 {}",
                                release.published_at.chars().take(16).collect::<String>()
                            ),
                            8.,
                            FAINT,
                        )),
                );
            let lines = release_notes_lines(&release.notes, 8);
            if lines.is_empty() {
                notes = notes.child(div().text_size(px(10.5)).text_color(c(MUTED)).child("该版本没有填写更新说明。"));
            }
            for (line, heading) in lines {
                let mut row = div()
                    .text_size(px(if heading { 11.2 } else { 10.5 }))
                    .text_color(c(if heading { INK } else { INK_SOFT }));
                if heading {
                    row = row.font_weight(FontWeight::SEMIBOLD);
                }
                notes = notes.child(row.child(line));
            }
            update_body = update_body.child(notes);
        }

        // 按状态提供唯一明确主操作 + 手动发布页兜底。
        let mut actions = div().flex().items_center().gap(px(8.)).pt(px(4.));
        match state {
            UpdateUiState::Idle | UpdateUiState::UpToDate { .. } => {
                actions = actions
                    .child(
                        about_button("about-check-update", "检查更新", true, true)
                            .on_click(cx.listener(|this, _, _, cx| this.about_request_check(cx))),
                    )
                    .child(
                        about_button("about-open-releases", "打开 Releases", false, true)
                            .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                    );
            }
            UpdateUiState::Checking => {
                actions = actions
                    .child(about_button("about-check-update", "正在检查…", true, false))
                    .child(
                        about_button("about-open-releases", "打开 Releases", false, true)
                            .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                    );
            }
            UpdateUiState::Available { release } => {
                if release.install.is_some() {
                    let next = release.clone();
                    actions = actions
                        .child(
                            about_button(
                                "about-download-update",
                                format!("下载更新 {}", release.tag),
                                true,
                                true,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.about_download(next.clone(), cx))),
                        )
                        .child(
                            about_button("about-open-releases", "打开发布页面", false, true)
                                .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                        );
                } else {
                    actions = actions
                        .child(
                            about_button("about-open-releases", "打开发布页面", true, true)
                                .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                        )
                        .child(
                            about_button("about-check-update", "重新检查", false, true)
                                .on_click(cx.listener(|this, _, _, cx| this.about_request_check(cx))),
                        );
                }
            }
            UpdateUiState::Downloading { .. } => {
                actions = actions
                    .child(about_button("about-download-update", "正在下载并校验…", true, false))
                    .child(
                        about_button("about-open-releases", "打开 Releases", false, true)
                            .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                    );
            }
            UpdateUiState::Ready { .. } => {
                actions = actions
                    .child(
                        about_button("about-install-update", "立即重启并安装", true, true)
                            .on_click(cx.listener(|this, _, _, cx| this.about_apply_update(cx))),
                    )
                    .child(
                        about_button("about-open-releases", "打开发布页面", false, true)
                            .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                    );
            }
            UpdateUiState::Installing { .. } => {
                actions = actions
                    .child(about_button("about-install-update", "正在重启并安装…", true, false));
            }
            UpdateUiState::Error { .. } => {
                let retry_release = self
                    .about
                    .last_release
                    .clone()
                    .filter(|release| release.install.is_some());
                if let Some(next) = retry_release {
                    actions = actions
                        .child(
                            about_button("about-download-update", "重试下载", true, true)
                                .on_click(cx.listener(move |this, _, _, cx| this.about_download(next.clone(), cx))),
                        )
                        .child(
                            about_button("about-check-update", "重新检查", false, true)
                                .on_click(cx.listener(|this, _, _, cx| this.about_request_check(cx))),
                        );
                } else {
                    actions = actions
                        .child(
                            about_button("about-check-update", "重新检查", true, true)
                                .on_click(cx.listener(|this, _, _, cx| this.about_request_check(cx))),
                        )
                        .child(
                            about_button("about-open-releases", "打开发布页面", false, true)
                                .on_click(cx.listener(|_, _, _, _| open_project_url(updater::RELEASES_URL))),
                        );
                }
            }
        }
        update_body = update_body.child(actions).child(mono(
            "只访问 GitHub 公开 Releases · 不下载预发布版 · 不上传设备 / 场景数据 · 失败不会改动旧版",
            8.,
            FAINT,
        ));

        let update_card = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .rounded(px(4.))
            .overflow_hidden()
            .border_1()
            .border_color(c(LINE))
            .bg(c(CARD))
            .child(div().h(px(4.)).w_full().flex_shrink_0().bg(c(accent)))
            .child(update_body);

        // ---------- 右：本机信息 / 链接 / 声明 ----------
        let mut device_card = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(4.))
            .border_1()
            .border_color(c(LINE))
            .bg(c(CARD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(mono("THIS DEVICE", 8., FAINT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .w(px(6.))
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(c(if connected { MINT } else { 0xb7b3aa })),
                            )
                            .child(mono(
                                if connected { "HID 输出中" } else { "HID 待接管" },
                                8.5,
                                if connected { 0x006f58 } else { MUTED },
                            )),
                    ),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(INK))
                    .child("Field75 HE V2"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .text_size(px(10.5))
                    .text_color(c(MUTED))
                    .child("83 个可寻址灯位 · 93 个实体键帽")
                    .child("NuPhyIO 2.2.9 EG 协议 / 固件 112 基线"),
            );
        let mut metrics = div().flex().gap(px(7.));
        for (value, label) in [("83", "可寻址灯位"), ("93", "实体键帽"), ("1 B", "硬件亮度写入")] {
            metrics = metrics.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(9.))
                    .rounded(px(3.))
                    .bg(c(PANEL))
                    .border_1()
                    .border_color(c(LINE2))
                    .child(mono(value, 16., INK).font_weight(FontWeight::SEMIBOLD))
                    .child(div().text_size(px(8.5)).text_color(c(MUTED)).child(label)),
            );
        }
        device_card = device_card.child(metrics);

        let mut links = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(14.))
            .rounded(px(4.))
            .border_1()
            .border_color(c(LINE))
            .bg(c(CARD))
            .child(mono("PROJECT / LINKS", 8., FAINT).mb(px(4.)).px(px(4.)));
        for (row_id, title, detail, url, bar) in [
            (
                "about-link-repo",
                "GitHub 源码与文档",
                "qingkong9579/nuphy-field75-he-console",
                updater::REPOSITORY_URL,
                MINT,
            ),
            (
                "about-link-releases",
                "Releases 与更新日志",
                "github.com/qingkong9579/nuphy-field75-he-console/releases",
                updater::RELEASES_URL,
                0x4f7dff,
            ),
            (
                "about-link-issues",
                "问题反馈",
                "github.com/qingkong9579/nuphy-field75-he-console/issues",
                updater::ISSUES_URL,
                0xff5a1f,
            ),
        ] {
            links = links.child(
                div()
                    .id(row_id)
                    .debug_selector(move || row_id.to_string())
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(8.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(PANEL)))
                    .child(div().w(px(3.)).h(px(26.)).rounded(px(1.5)).bg(c(bar)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(div().text_size(px(11.5)).text_color(c(INK)).child(title))
                            .child(mono(detail, 7.5, FAINT)),
                    )
                    .child(mono("↗", 13., FAINT))
                    .on_click(cx.listener(move |_, _, _, _| open_project_url(url))),
            );
        }

        let note_card = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .rounded(px(4.))
            .border_1()
            .border_color(c(LINE2))
            .bg(c(PANEL))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(2.))
                            .bg(c(INK))
                            .text_size(px(7.5))
                            .text_color(c(0xffffff))
                            .child("UNOFFICIAL"),
                    )
                    .child(mono("非官方适配项目", 9.5, INK_SOFT).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(c(MUTED))
                    .child("与 NuPhy / NuPhyIO 官方无隶属关系。仅适配 Field75 HE V2 实时逐键灯效与官方全局亮度，不替代官方固件更新工具。"),
            )
            .child(mono("Rust · GPUI · hidapi · ONNX Runtime", 8., FAINT));

        let right_col = div()
            .w(px(338.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(device_card)
            .child(links)
            .child(note_card);

        div()
            .id("about-page")
            .debug_selector(|| "about-page".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(28.))
            .pt(px(14.))
            .pb(px(16.))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(14.))
                    .pt(px(14.))
                    .child(update_card)
                    .child(right_col),
            )
    }

    /// 按 Field75 HE V2 的真实键位画一张云端预设缩略图：93 个实体键全部出现，
    /// 83 个可编程灯位取当前转换帧的 RGB，G1–G8 / Vol- / ☀+ 保持无 RGB 的实物样式。
    /// 静态只画首帧；GIF 页签按各预设转换后的帧延迟循环（与卡片加载共用时间基准）。
    fn preset_keyboard_preview(&self, colors: &[[u8; 3]], available: bool) -> Div {
        use preset_preview::{cap_style, PREVIEW_WIDTH};
        let bezel = 6.0_f32;
        let inner_w = PREVIEW_WIDTH - bezel * 2.0;
        let bounds = &self.model.bounds;
        let unit = inner_w / bounds.width;
        let inner_h = unit * bounds.height;
        let outer_h = inner_h + bezel * 2.0;
        let gap = (unit * 0.10).clamp(0.55, 1.15);
        let radius = (unit * 0.15).clamp(1.4, 2.3);
        let mut layer = div().relative().w(px(inner_w)).h(px(inner_h));
        for key in self.model.visible_keys() {
            let x = (key.x - bounds.min_x) * unit + gap * 0.5;
            let y = (key.y - bounds.min_y) * unit + gap * 0.5;
            let w = (key.w * unit - gap).max(3.0);
            let h = (key.h * unit - gap).max(2.4);
            let style = cap_style(&key.label, key.led, colors);
            let mut cap = div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .rounded(px(radius))
                .overflow_hidden()
                .bg(hex_rgb(style.fill))
                .border_1()
                .border_color(ca(if style.lit {
                    0x40000000
                } else if style.programmable {
                    0x30000000
                } else {
                    0x24000000
                }))
                .flex()
                .items_center()
                .justify_center();
            // 微型键帽字样是“像键盘”的质感来源；极长键名放不下时宁可不画，不截成残字。
            let font_px = ((h * 0.62).min(unit * 0.45)).clamp(3.2, 5.2);
            let ems: f32 = key
                .label
                .chars()
                .map(|ch| {
                    if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
                        0.66
                    } else if ch.is_ascii() {
                        0.55
                    } else {
                        1.0
                    }
                })
                .sum();
            if ems * font_px <= w - 1.6 {
                cap = cap.child(
                    div()
                        .whitespace_nowrap()
                        .line_height(px(font_px))
                        .text_size(px(font_px))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hex_rgb(style.legend))
                        .child(key.label.clone()),
                );
            }
            layer = layer.child(cap);
        }
        div()
            .w(px(PREVIEW_WIDTH))
            .h(px(outer_h))
            .flex_shrink_0()
            .rounded(px(6.5))
            .p(px(bezel))
            .bg(c(if available { 0xd9d5cb } else { 0xd2cfc7 }))
            .border_1()
            .border_color(c(0xb5b0a6))
            .opacity(if available { 1.0 } else { 0.45 })
            .child(layer)
    }

    fn cloud_card(&self, card: &mhub::CloudCard, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = card.item.id;
        let previewing = self.cloud.preview_id == Some(id);
        let imported = self.cloud_card_imported(card);
        let kind_color = match card.kind {
            mhub::CloudKind::Still => 0xff5a1f,
            mhub::CloudKind::Gif => 0x5b6cff,
        };
        let elapsed_ms = self.cloud.thumb_epoch.elapsed().as_millis() as u64;
        let colors: &[[u8; 3]] = card
            .draft
            .as_ref()
            .and_then(|draft| {
                preset_preview::visible_frame(
                    &draft.frames,
                    &draft.delays_cs,
                    draft.kind,
                    elapsed_ms,
                    self.page == Page::Cloud && self.cloud.kind == mhub::CloudKind::Gif,
                )
            })
            .unwrap_or(&[]);
        let preview = div()
            .id(format!("cloud-thumb-{id}"))
            .debug_selector(move || format!("cloud-thumb-{id}"))
            .child(self.preset_keyboard_preview(colors, card.available));
        let dynamic_frames = card
            .draft
            .as_ref()
            .is_some_and(|draft| draft.kind == mhub::CloudKind::Gif && draft.frames.len() > 1);
        let meta = format!("#{id} · 源 {} → Field75 HE V2", truncate(&card.device, 12));
        let frame_info = if !card.available {
            "不可用".to_string()
        } else if card.kind == mhub::CloudKind::Gif {
            if card.frames > mhub::MAX_GIF_FRAMES {
                format!(
                    "{} → {} 帧 · {:.1}s{}",
                    card.frames,
                    mhub::MAX_GIF_FRAMES,
                    card.duration_ms as f64 / 1000.0,
                    if dynamic_frames { " · 缩略逐帧轮播" } else { "" }
                )
            } else {
                format!(
                    "{} 帧 · {:.1}s{}",
                    card.frames,
                    card.duration_ms as f64 / 1000.0,
                    if dynamic_frames { " · 缩略逐帧轮播" } else { "" }
                )
            }
        } else {
            "1 帧 · 逐键静态 · 83 灯位映射".to_string()
        };
        let stat = if let Some(err) = &card.decode_error {
            format!("不可用：{}", truncate(err, 30))
        } else {
            format!(
                "作者 {} · 下载 {} · 赞 {} · 藏 {}",
                truncate(&card.author, 12),
                thousand(card.item.down_num.unwrap_or(0)),
                thousand(card.item.like_num.unwrap_or(0)),
                thousand(card.item.collect_num.unwrap_or(0))
            )
        };
        let stat_color = if card.available { MUTED } else { CORAL };
        let mut info = div().flex().flex_col().gap(px(4.)).flex_1().min_w(px(0.));
        info = info.child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w(px(0.))
                .overflow_hidden()
                .child(mono(meta, 8., FAINT))
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(2.))
                        .bg(c(kind_color))
                        .text_size(px(7.5))
                        .text_color(c(0xffffff))
                        .child(card.kind.short()),
                )
                .child(div().flex_1()),
        );
        info = info.child(
            div()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(if card.available { INK } else { MUTED }))
                .child(truncate(&card.title, 22)),
        );
        info = info.child(div().text_size(px(9.)).text_color(c(stat_color)).child(stat));
        if card.available {
            info = info.child(mono(frame_info, 8., FAINT).whitespace_nowrap());
        }

        let mut actions = div().flex().flex_col().items_end().gap(px(5.));
        let favorited = self.cloud_is_favorite(id, card.kind);
        let heart_btn = div()
            .id(format!("cloud-favorite-{id}"))
            .debug_selector(move || format!("cloud-favorite-{id}"))
            .h(px(22.))
            .px(px(7.))
            .rounded(px(2.))
            .border_1()
            .border_color(c(if favorited { 0xe7a7b8 } else { LINE2 }))
            .bg(c(if favorited { 0xfdeef2 } else { PANEL }))
            .flex()
            .items_center()
            .text_size(px(9.))
            .text_color(c(if favorited { 0xb83f61 } else { MUTED }))
            .cursor_pointer()
            .hover(|s| s.bg(c(if favorited { 0xfbe2e9 } else { 0xffffff })))
            .child(if favorited { "♥ 已收藏" } else { "♡ 收藏" })
            .on_click(cx.listener(move |this, _, _, cx| {
                let card = this.cloud.cards.iter().find(|c| c.item.id == id).cloned();
                if let Some(card) = card {
                    this.cloud_toggle_favorite(&card);
                }
                cx.notify();
            }));
        actions = actions.child(heart_btn);
        let preview_label = if previewing { "预览中" } else { "预览" };
        let mut preview_btn = div()
            .id(format!("cloud-preview-{id}"))
            .debug_selector(move || format!("cloud-preview-{id}"))
            .h(px(25.))
            .px(px(10.))
            .rounded(px(2.))
            .border_1()
            .border_color(c(if previewing { MINT } else { LINE }))
            .flex()
            .items_center()
            .text_size(px(10.))
            .text_color(c(if previewing { 0x008f72 } else { INK_SOFT }))
            .child(preview_label);
        if card.available {
            // 只捕获数字 ID，按需从状态里取卡片；避免每帧把整条含压缩载荷的 CloudItem 深拷贝进闭包。
            preview_btn = preview_btn
                .cursor_pointer()
                .hover(|s| s.bg(c(0xffffff)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let card = this.cloud.cards.iter().find(|c| c.item.id == id).cloned();
                    if let Some(card) = card {
                        this.cloud_preview(&card);
                    }
                    cx.notify();
                }));
        }
        actions = actions.child(preview_btn);

        let import_label = if imported { "更新" } else { "导入" };
        let mut import_btn = div()
            .id(format!("cloud-import-{id}"))
            .debug_selector(move || format!("cloud-import-{id}"))
            .h(px(25.))
            .px(px(12.))
            .rounded(px(2.))
            .bg(c(if card.available { INK } else { 0xb7b3aa }))
            .flex()
            .items_center()
            .text_size(px(10.))
            .text_color(c(0xffffff))
            .child(import_label);
        if card.available {
            import_btn = import_btn
                .cursor_pointer()
                .hover(|s| s.bg(c(0x2a2a26)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let card = this.cloud.cards.iter().find(|c| c.item.id == id).cloned();
                    if let Some(card) = card {
                        this.cloud_import(&card);
                    }
                    cx.notify();
                }));
        }
        actions = actions.child(import_btn);

        div()
            .id(format!("cloud-card-{id}"))
            .debug_selector(move || format!("cloud-card-{id}"))
            .flex()
            .items_center()
            .gap(px(12.))
            .flex_1()
            .min_w(px(0.))
            .h(px(120.))
            .p(px(10.))
            .rounded(px(3.))
            .border_1()
            .border_color(c(if previewing { MINT } else { LINE2 }))
            .bg(c(if previewing { 0xffffff } else { CARD }))
            .hover(|s| s.bg(c(0xffffff)))
            .child(preview)
            .child(info)
            .child(actions)
    }

    fn stage(&self, state: &LightState, frame: &FrameSnapshot, cx: &mut Context<Self>) -> Div {
        let meta = effect_meta(state.effect);
        let game_page = self.page == Page::Sync && self.sync_mode == SyncMode::Game;
        let stage_code = if game_page {
            "SYNC · GAME".to_string()
        } else {
            format!(
                "{:02}",
                engine::EFFECTS.iter().position(|m| m.kind == state.effect).unwrap_or(0) + 1
            )
        };
        let stage_name = if game_page { "游戏联动".to_string() } else { meta.name.to_string() };
        let stage_desc = if game_page {
            format!("游戏事件灯环叠层 · 基础灯效：{}", meta.name)
        } else {
            meta.desc.to_string()
        };
        let connected = *self.hub.connected.lock().unwrap();
        let transport = self.hub.transport.lock().unwrap().clone();
        let error = if state.effect == EffectKind::Screen {
            self.hub.screen_error.lock().unwrap().clone()
        } else {
            self.hub.error.lock().unwrap().clone()
        };
        let fps = *self.hub.fps.lock().unwrap();
        let frames = *self.hub.frames.lock().unwrap();
        // 没开始输出时不计帧也不显示 FPS（预览刷新不算输出帧）。
        let fps_text = if state.running { fps.round().to_string() } else { "—".to_string() };
        let frames_text = if state.running { frames.to_string() } else { "0".to_string() };
        let status_text = if state.running {
            match transport.mode {
                TransportMode::Slowed => format!(
                    "设备忙 · 已降速至 {:.0} fps，恢复后自动升回",
                    transport.effective_fps
                ),
                TransportMode::Connecting => "正在连接键盘…".to_string(),
                TransportMode::Normal => format!(
                    "正在实时输出 · 键盘已接管 · 有效 {:.0} fps · 写入 {:.0} ms",
                    transport.effective_fps, transport.ack_ms
                ),
                TransportMode::Idle => "正在实时输出 · 键盘已接管".to_string(),
            }
        } else {
            "预览中，不写键盘；开始输出后使用官方全局亮度".to_string()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .px(px(28.))
            .pt(px(12.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .pb(px(10.))
                    .border_b_1()
                    .border_color(c(LINE2))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(mono(
                                format!("LIGHT STAGE / {stage_code}"),
                                8.5,
                                FAINT,
                            ))
                            .child(
                                div()
                                    .font_family("Bahnschrift")
                                    .text_size(px(32.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(INK))
                                    .child(stage_name),
                            )
                            .child(div().text_size(px(11.5)).text_color(c(MUTED)).child(stage_desc)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(18.))
                            .child(self.readout(fps_text, "FPS"))
                            .child(self.readout(frames_text, "帧"))
                            .child(self.readout("83", "可点灯位")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.keyboard(state, frame, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .border_t_1()
                    .border_color(c(LINE2))
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(c(if state.running && connected {
                                if transport.mode == TransportMode::Slowed { 0xe0a020 } else { MINT }
                            } else {
                                0xb7b3aa
                            })),
                    )
                    .child(mono(status_text, 10.5, FAINT))
                    .child(mono(
                        format!(
                            "调度 · 合并 {} · 去重 {} · 保活 {} · 过期 {}",
                            transport.scheduler.replaced,
                            transport.scheduler.deduped,
                            transport.scheduler.keepalive,
                            transport.scheduler.late_dropped
                        ),
                        9.,
                        FAINT,
                    ))
                    .child(div().flex_1())
                    .child(mono(error.unwrap_or_default(), 10., CORAL)),
            )
    }
}

impl Render for Field75App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 云端列表在后台线程抓取；每帧开头无阻塞轮询结果（加载中会持续 request animation frame）。
        self.cloud_poll_search();
        self.cloud_poll();
        self.about_poll();
        self.creative_poll();
        self.ai_poll();
        let audio_frame = self.hub.audio.snapshot();
        self.creative.observe_audio(&audio_frame);
        // 音频线程可能因为所选设备被拔掉而回落到系统默认；在界面刷新时把选择同步回“跟随系统默认”。
        self.reconcile_audio_selection();
        let state = self.hub.state();
        if self.color.open {
            let current = self.picker_color_for_state(&state);
            if current != Some(self.color.rgb) {
                self.sync_color_picker_from_target(window, cx);
            }
        }
        let frame = self.hub.frame();
        let connected = *self.hub.connected.lock().unwrap();
        let ownership = self.hub.ownership();
        #[cfg(feature = "snapshot")]
        if !self.snapshot_done {
            if let Ok(path) = std::env::var("FIELD75_SNAPSHOT") {
                if self.started.elapsed() > self.snapshot_after {
                    self.snapshot_done = true;
                    if let Ok(image) = window.render_to_image() {
                        let _ = image.save(&path);
                        eprintln!("snapshot saved: {path}");
                    }
                }
            }
        }

        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(PAPER))
            .font_family("MiSans")
            .text_color(c(INK))
            .child(self.title_bar(connected, &state, window.is_maximized()))
            .child({
                let mut main = div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.sidebar(&state, cx));
                if self.page == Page::Cloud {
                    main = main.child(self.cloud_page(window, cx));
                } else if self.page == Page::About {
                    main = main.child(self.about_page(cx));
                } else if self.page == Page::Create {
                    main = main.child(self.creative_page(window, cx));
                } else {
                    main = main
                        .child(self.stage(&state, &frame, cx))
                        .child(self.inspector(&state, &frame, window, cx));
                }
                main
            })
            .child(
                div()
                    .h(px(62.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .px(px(28.))
                    .border_t_1()
                    .border_color(c(LINE))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(mono("实时帧只写 RAM · 亮度走官方 SetFunc", 10.5, INK_SOFT))
                            .child(mono("交还键盘时恢复进入前的全局亮度。", 10.5, MUTED)),
                    )
                    .child(div().flex_1())
                    .child(mono(
                        format!(
                            "HID · {} · 83 灯位 · 重连 {} · g{}",
                            ownership.phase.label(),
                            *self.hub.reconnects.lock().unwrap(),
                            ownership.generation
                        ),
                        8.,
                        FAINT,
                    ))
                    .child(
                        div()
                            .id("btn-start")
                            .h(px(36.))
                            .min_w(px(132.))
                            .px(px(18.))
                            .rounded(px(3.))
                            .bg(c(INK))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.5))
                            .text_color(c(0xffffff))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(0x2a2a26)))
                            .active(|s| s.bg(c(0x3a3a34)))
                            .child(if state.running { "交还键盘" } else { "开始输出" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_running();
                                cx.notify();
                            })),
                    ),
            );

        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(2) {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .bottom(px(78.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(14.))
                                .py(px(7.))
                                .rounded(px(2.))
                                .bg(c(INK))
                                .text_size(px(11.))
                                .text_color(c(0xffffff))
                                .child(msg.clone()),
                        ),
                );
            }
        }

        // 空闲的静态画面不再无条件 60fps 重绘：只有输出中 / 有动画 / toast / 叠层 / 游戏联动开启 /
        // 连接状态过渡 / 交互后的短暂宽限期 / snapshot 截图等待时才继续要帧。
        // 引擎线程的空闲帧率也已在 engine 里同步降低（动态 ≤20fps、静态 4fps）。
        let sig = ui_signature(&state);
        if sig != self.ui_signature {
            let first_paint = self.ui_signature == 0;
            self.ui_signature = sig;
            self.ui_grace_until = Instant::now()
                + if first_paint { Duration::from_secs(2) } else { Duration::from_millis(600) };
        }
        let toast_active = self
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2));
        let overlay_active = self.hub.overlay.lock().unwrap().is_some();
        let game_busy = *self.hub.game_enabled.lock().unwrap();
        let transport_busy = self.hub.transport.lock().unwrap().mode != TransportMode::Idle;
        let snapshot_waiting = cfg!(feature = "snapshot") && !self.snapshot_done;
        let keep_animating = state.running
            || effect_is_animated(&state)
            || toast_active
            || overlay_active
            || game_busy
            || connected
            || transport_busy
            || self.cloud.loading
            || self.about.is_busy()
            || self.creative.is_busy()
            || self.ai.is_busy()
            || (self.page == Page::Create && self.hub.audio.snapshot().active)
            || self.cloud.search_deadline.is_some()
            || Instant::now() < self.ui_grace_until
            || snapshot_waiting;
        if keep_animating {
            window.request_animation_frame();
        }
        root
    }
}

/// 同一时间只允许一个实例：两个进程抢同一个 HID 接口会让键盘灯交替闪（接管→丢掉→再接管）。
#[cfg(windows)]
fn claim_single_instance() -> bool {
    // 仅测试构建：允许在用户已打开正式程序时并排运行无硬件输出版本做截图 / UI 回归。
    #[cfg(feature = "snapshot")]
    if std::env::var("FIELD75_SNAPSHOT_ALLOW_SECOND").ok().as_deref() == Some("1") {
        return true;
    }
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = OsStr::new("Local\\Field75LightingConsole")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return true; // 拿不到互斥体就按单实例处理，别拦住正常使用
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        let _ = handle; // 句柄随进程存活，进程退出时由系统回收
        true
    }
}

#[cfg(not(windows))]
fn claim_single_instance() -> bool {
    true
}

fn main() {
    // 注意：单实例锁要等所有 CLI 探针分支处理完、真正要开 GUI 之前再拿；
    // 否则主控制台开着时，README 里的 FIELD75_*_PROBE 诊断命令会被直接挡回。
    if std::env::var("FIELD75_FOREGROUND_PROBE").is_ok() {
        println!(
            "FOREGROUND exe={:?}",
            foreground::foreground_process_name().map(|p| foreground::normalize_exe_name(&p))
        );
        return;
    }
    if std::env::var("FIELD75_UPDATE_PROBE").is_ok() {
        let started = Instant::now();
        let probe_current = std::env::var("FIELD75_UPDATE_PROBE_CURRENT")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| updater::CURRENT_VERSION.into());
        match updater::fetch_latest(&probe_current) {
            Ok(check) => {
                let info = check.release();
                println!(
                    "update probe: available={} current=v{} latest={} title={:?} published={} elapsed_ms={}",
                    check.is_available(),
                    probe_current,
                    info.tag,
                    info.title,
                    info.published_at,
                    started.elapsed().as_millis()
                );
                match &info.install {
                    Some(asset) => println!(
                        "  install asset: {} {} bytes sha256={} url={}",
                        asset.name, asset.size, asset.sha256, asset.url
                    ),
                    None => println!("  install asset: unavailable (manual Release download only)"),
                }
                if let Ok(dest) = std::env::var("FIELD75_UPDATE_PROBE_DOWNLOAD") {
                    let dest = if dest.is_empty() || dest == "1" {
                        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("target")
                            .join("update-probe")
                            .join(updater::RELEASE_ASSET_NAME)
                    } else {
                        PathBuf::from(dest)
                    };
                    if let Some(parent) = dest.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Some(asset) = &info.install {
                        let mut last_report = u64::MAX;
                        match updater::download_and_verify(asset, &dest, |got, total| {
                            if last_report == u64::MAX
                                || got >= last_report.saturating_add(8 * 1024 * 1024)
                                || got == total
                            {
                                println!("  download {got} / {total} bytes");
                                last_report = got;
                            }
                        }) {
                            Ok((sha256, bytes)) => {
                                println!(
                                    "  download ok: {bytes} bytes sha256={sha256} total_elapsed_ms={}",
                                    started.elapsed().as_millis()
                                );
                                let _ = std::fs::remove_file(&dest);
                            }
                            Err(e) => {
                                eprintln!("  download failed: {e}");
                                std::process::exit(1);
                            }
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("update probe failed after {} ms: {e}", started.elapsed().as_millis());
                std::process::exit(1);
            }
        }
        return;
    }
    // 无 GUI 探针：验证公开云端抓取 + 解码 + 转换（可选写出 GIF 素材）
    if std::env::var("FIELD75_CLOUD_PROBE").is_ok() {
        let kind = if std::env::var("FIELD75_CLOUD_KIND").ok().as_deref() == Some("gif") {
            mhub::CloudKind::Gif
        } else {
            mhub::CloudKind::Still
        };
        let model_name = std::env::var("FIELD75_CLOUD_MODEL")
            .unwrap_or_else(|_| mhub::CLOUD_MODELS[0].to_string());
        let keyword = std::env::var("FIELD75_CLOUD_KEYWORD").unwrap_or_default();
        let model = Model::load();
        let started = Instant::now();
        match mhub::load_feed_query(&model, &model_name, kind, 1, 3, &keyword, None) {
            Ok(feed) => {
                println!(
                    "cloud ok: total={} cards={} elapsed_ms={}",
                    feed.total,
                    feed.cards.len(),
                    started.elapsed().as_millis()
                );
                for card in &feed.cards {
                    println!(
                        "  #{} {} · {} · {} · {} frames={} dur_ms={} preview={:?} error={:?}",
                        card.item.id,
                        card.title,
                        card.device,
                        card.author,
                        card.kind.short(),
                        card.frames,
                        card.duration_ms,
                        card.preview,
                        card.decode_error
                    );
                }
                if let Ok(dir) = std::env::var("FIELD75_CLOUD_PROBE_WRITE") {
                    let out = PathBuf::from(dir);
                    let _ = std::fs::create_dir_all(&out);
                    for card in &feed.cards {
                        match mhub::Draft::build(&card.item, &model) {
                            Ok(draft) if draft.kind == mhub::CloudKind::Gif => {
                                let path = out.join(format!("probe-{}.gif", card.item.id));
                                match mhub::write_gif(&draft, &model, &path) {
                                    Ok(()) => println!(
                                        "  wrote {} ({} frames, {} ms, {} bytes)",
                                        path.display(),
                                        draft.frames.len(),
                                        draft.duration_ms,
                                        std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
                                    ),
                                    Err(e) => println!("  write error #{}: {e}", card.item.id),
                                }
                            }
                            Ok(draft) => println!(
                                "  static #{} colors={:?} unmapped={:?} invalid={}",
                                card.item.id,
                                draft.frames.first().and_then(|f| f.get(41)),
                                draft.unmapped,
                                draft.invalid_colors
                            ),
                            Err(e) => println!("  build error #{}: {e}", card.item.id),
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("cloud probe error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if std::env::var("FIELD75_HID_PROBE").is_ok() {
        match hidapi::HidApi::new() {
            Ok(api) => {
                for d in api.device_list() {
                    if d.vendor_id() == 0x19f5 {
                        println!(
                            "HID {:04x}:{:04x} usage_page={} usage={} iface={} path={}",
                            d.vendor_id(),
                            d.product_id(),
                            d.usage_page(),
                            d.usage(),
                            d.interface_number(),
                            d.path().to_string_lossy()
                        );
                    }
                }
                if std::env::var("FIELD75_HID_WRITE").is_ok() {
                    match engine::probe_write() {
                        Ok(()) => println!("HID write ok (0xDD frame)"),
                        Err(e) => eprintln!("HID write error: {e}"),
                    }
                }
            }
            Err(e) => eprintln!("HID init error: {e}"),
        }
        return;
    }
    if let Ok(secs) = std::env::var("FIELD75_HID_BENCH") {
        match secs.parse::<u64>() {
            Ok(s) => match engine::probe_bench(s) {
                Ok(()) => {}
                Err(e) => eprintln!("bench error: {e}"),
            },
            Err(_) => eprintln!("FIELD75_HID_BENCH expects seconds"),
        }
        return;
    }
    if std::env::var("FIELD75_HID_ACK_PROBE").is_ok() {
        match engine::probe_ack() {
            Ok(()) => println!("probe_ack done"),
            Err(e) => eprintln!("probe_ack error: {e}"),
        }
        return;
    }
    if let Ok(mode) = std::env::var("FIELD75_HID_READBACK") {
        let test = mode.eq_ignore_ascii_case("test")
            || std::env::var("FIELD75_HID_READBACK_TEST").is_ok();
        if let Err(e) = engine::probe_readback(test) {
            eprintln!("probe_readback error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Ok(mode) = std::env::var("FIELD75_HID_BRIGHTNESS") {
        let result = match mode.trim().to_ascii_lowercase().as_str() {
            "read" => engine::probe_brightness_state(),
            "sweep" => engine::probe_hardware_brightness(None),
            other => match other.parse::<u8>() {
                Ok(level) => engine::probe_hardware_brightness(Some(level)),
                Err(_) => Err(format!(
                    "FIELD75_HID_BRIGHTNESS 需为 read / sweep / 0–100，收到 {other:?}"
                )),
            },
        };
        if let Err(e) = result {
            eprintln!("probe_hardware_brightness error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::var("FIELD75_HID_RUNTIME_PROBE").is_ok() {
        if let Err(e) = engine::probe_runtime_brightness_integration() {
            eprintln!("runtime brightness probe error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::var("FIELD75_HID_OVERLAY_PROBE").is_ok() {
        match engine::probe_overlay() {
            Ok(()) => {}
            Err(e) => eprintln!("probe_overlay error: {e}"),
        }
        return;
    }
    if let Ok(path) = std::env::var("FIELD75_MEDIA_PROBE") {
        match media::load_media(std::path::Path::new(path.trim())) {
            Ok(asset) => {
                let f = &asset.frames[0];
                println!(
                    "MEDIA frames={} animated={} size={}x{} total_ms={} center={:?}",
                    asset.frames.len(),
                    asset.animated,
                    f.w,
                    f.h,
                    asset.total_ms,
                    media::sample_frame(f, 0.5, 0.5, 1.0)
                );
            }
            Err(e) => eprintln!("MEDIA error: {e}"),
        }
        return;
    }
    if std::env::var("FIELD75_SCREEN_PROBE").is_ok() {
        if std::env::var("FIELD75_SCREEN_DIAG").is_ok() {
            #[cfg(windows)]
            screen::diag();
        }
        let model = Model::load();
        let positions = model.led_positions();
        match screen::ScreenCapturer::new() {
            Ok(mut cap) => {
                for i in 0..3 {
                    match cap.sample(&positions, 0.35) {
                        Ok(cols) => {
                            let nonblack = cols
                                .iter()
                                .filter(|c| c[0] as u32 + c[1] as u32 + c[2] as u32 > 12)
                                .count();
                            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                            for c in &cols {
                                r += c[0] as u32;
                                g += c[1] as u32;
                                b += c[2] as u32;
                            }
                            println!(
                                "SCREEN sample {i}: avg=({},{},{}) nonblack_leds={nonblack} first5={:?}",
                                r / 88,
                                g / 88,
                                b / 88,
                                &cols[..5]
                            );
                        }
                        Err(e) => eprintln!("SCREEN sample error: {e}"),
                    }
                    std::thread::sleep(Duration::from_millis(120));
                }
            }
            Err(e) => eprintln!("SCREEN error: {e}"),
        }
        return;
    }
    if std::env::var("FIELD75_GSI_INSTALL").is_ok() {
        match games::install_gsi_configs() {
            Ok(paths) => {
                for p in paths {
                    println!("GSI config -> {p}");
                }
            }
            Err(e) => eprintln!("GSI install error: {e}"),
        }
        return;
    }
    if let Ok(path) = std::env::var("FIELD75_VISION_PROBE") {
        match vision::probe_image(path.trim()) {
            Ok(()) => {}
            Err(e) => eprintln!("VISION probe error: {e}"),
        }
        return;
    }
    if let Ok(dir) = std::env::var("FIELD75_VISION_REPLAY") {
        let fps = std::env::var("FIELD75_VISION_REPLAY_FPS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(5.0);
        // VALORANT 已屏蔽：回放默认只跑三角洲行动；显式传 valorant 会被 replay_dir 拒绝并提示。
        let game = std::env::var("FIELD75_VISION_GAME").unwrap_or_else(|_| "deltaforce".into());
        match vision::replay_dir(dir.trim(), fps, game.trim()) {
            Ok(()) => {}
            Err(e) => eprintln!("VISION replay error: {e}"),
        }
        return;
    }
    if let Ok(mode) = std::env::var("FIELD75_AUDIO_PROBE") {
        let ctl = audio::AudioController::new();
        // FIELD75_AUDIO_PROBE_DEVICE=<id> 可指定设备；不设则跟随系统默认
        let device = std::env::var("FIELD75_AUDIO_PROBE_DEVICE").ok();
        ctl.start(
            if mode == "system" { AudioMode::System } else { AudioMode::Mic },
            device,
        );
        std::thread::sleep(Duration::from_secs(3));
        let f = ctl.snapshot();
        println!(
            "AUDIO active={} source={} level={:.3} bass={:.3} bands={:?}",
            f.active,
            f.source.label(),
            f.level,
            f.bass,
            f.bands.map(|v| (v * 100.0) as i32)
        );
        ctl.stop();
        return;
    }
    if std::env::var("FIELD75_AUDIO_DEVICES").is_ok() {
        for (label, input) in [("输入", true), ("输出", false)] {
            println!("{label}设备（* 为系统默认）:");
            for d in audio::list_devices(input) {
                println!("  {} {} [{}{}]", if d.is_default { "*" } else { " " }, d.name, d.id, if d.is_default { " 默认" } else { "" });
            }
        }
        return;
    }
    if !claim_single_instance() {
        eprintln!("已经有一个灯效控制台在运行了，先关掉那个窗口。");
        return;
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let restore = Bounds {
                origin: point(px(60.), px(30.)),
                size: size(px(1440.), px(900.)),
            };
            let bounds = WindowBounds::Windowed(restore);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("Field75 HE V2 · 灯效控制台")),
                    // 关掉系统标题栏的绘制，但保留窗口边框 / 阴影 / 贴靠；
                    // 标题栏内容由 title_bar() 自己画，拖动和三个按钮走原生 caption 区域。
                    appears_transparent: true,
                    ..Default::default()
                }),
                is_resizable: true,
                // 键盘层固定 820px，外层机壳还有 p(14)×2 + 1px 边框×2 = 30px → 850px；
                // 加 188 侧栏 + 338 检视栏 + 56 舞台内边距 = 1432，取 1436 留 4px 余量。
                window_min_size: Some(size(px(1436.), px(820.))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Field75App::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(all(test, feature = "snapshot"))]
mod ui_tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};

    /// 真实渲染窗口后模拟「按下 → 拖到 85% → 松开」，亮度滑块的数值应跟随指针。
    #[gpui::test]
    fn dragging_brightness_slider_follows_pointer(cx: &mut TestAppContext) {
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx
            .debug_bounds("ticktrack-Brightness")
            .expect("brightness slider is drawn");
        let y = bounds.center().y;
        let start = point(bounds.left() + bounds.size.width * 0.2, y);
        let end = point(bounds.left() + bounds.size.width * 0.85, y);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        // GPUI 的 on_drag 在鼠标移动超过阈值的那一帧才建立 active_drag，
        // on_drag_move 从下一帧移动开始收到事件——真实拖动也是连续多次 move。
        for frac in [0.35_f32, 0.5, 0.7, 0.85] {
            let p = point(bounds.left() + bounds.size.width * frac, y);
            cx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::default());
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let brightness = app.read_with(cx, |app, _| app.hub.state().brightness);
        assert!(
            (80..=90).contains(&brightness),
            "brightness after drag = {brightness}"
        );
    }

    /// 任意取色器：HSV 滑条 → RGB 滑条 → HEX 键盘输入 → RGB 十进制输入；
    /// 并验证只改当前端点、切到「终点」后改的是 to 而不是 from。
    #[gpui::test]
    fn color_picker_hsv_hex_rgb_inputs_and_endpoint_routing(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let initial = app.read_with(cx, |app, _| (app.hub.state().from, app.hub.state().to));
        assert_eq!(initial.0, [0, 212, 255]);
        let toggle = cx.debug_bounds("color-picker-toggle").expect("自定义取色入口应显示");
        cx.simulate_click(toggle.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("color-picker-panel").is_some());
        assert!(cx.debug_bounds("color-track-H").is_some());
        assert!(cx.debug_bounds("color-track-S").is_some());
        assert!(cx.debug_bounds("color-track-V").is_some());
        assert!(cx.debug_bounds("color-track-R").is_none(), "HSV 页签不显示 RGB 滑条");
        assert!(cx.debug_bounds("color-input-hex").is_some());
        assert!(cx.debug_bounds("color-input-r").is_some());

        // 点色相轨道中点 → H≈180°；饱和、明度仍为 1 → 青色。
        let h_track = cx.debug_bounds("color-track-H").unwrap();
        cx.simulate_click(h_track.center(), Modifiers::default());
        cx.run_until_parked();
        let (from, hsv) = app.read_with(cx, |app, _| (app.hub.state().from, app.color.hsv));
        assert!((175.0..=185.0).contains(&hsv[0]), "hsv={hsv:?}");
        assert_eq!(from, [0, 255, 255]);

        // 切到 RGB 模型，拖动红通道中点到约 128。
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let tab = cx.debug_bounds("color-tab-RGB").expect("RGB 页签");
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("color-track-R").is_some());
        assert!(cx.debug_bounds("color-track-H").is_none());
        let r_track = cx.debug_bounds("color-track-R").unwrap();
        cx.simulate_click(r_track.center(), Modifiers::default());
        cx.run_until_parked();
        let from = app.read_with(cx, |app, _| app.hub.state().from);
        assert!((122..=133).contains(&from[0]), "R midpoint got {from:?}");
        assert_eq!((from[1], from[2]), (255, 255));

        // 真正从输入框键入 HEX（无 # 也接受），即时写 from。
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.color.hex_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            });
        });
        cx.simulate_keystrokes("3a7bd5");
        cx.run_until_parked();
        let (from, r_text, hex_text) = app.read_with(cx, |app, cx| {
            (
                app.hub.state().from,
                app.color.r_input.read(cx).value().to_string(),
                app.color.hex_input.read(cx).value().to_string(),
            )
        });
        assert_eq!(from, [0x3a, 0x7b, 0xd5]);
        assert_eq!(r_text, "58");
        assert_eq!(hex_text, "3a7bd5");

        // 真实键入 R 通道 42：只改 R，G/B 保持，HEX 框同步为规范化大写。
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.color.r_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
            });
        });
        cx.simulate_keystrokes("42");
        cx.run_until_parked();
        let (from, hex_text) = app.read_with(cx, |app, cx| {
            (
                app.hub.state().from,
                app.color.hex_input.read(cx).value().to_string(),
            )
        });
        assert_eq!(from, [42, 123, 213]);
        assert_eq!(hex_text, "#2A7BD5");

        // 非法 RGB 提交不写状态，显示错误提示。
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.color.g_input.update(cx, |input, cx| {
                    input.set_value("999", window, cx);
                });
                app.on_color_text_changed(ColorField::G, true, window, cx);
            });
        });
        assert_eq!(app.read_with(cx, |app, _| app.hub.state().from), [42, 123, 213]);
        assert!(app.read_with(cx, |app, _| app.color.error.is_some()));

        // 非法 HEX 也不写状态。
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.color.hex_input.update(cx, |input, cx| {
                    input.set_value("#12345", window, cx);
                });
                app.on_color_text_changed(ColorField::Hex, true, window, cx);
            });
        });
        assert_eq!(app.read_with(cx, |app, _| app.hub.state().from), [42, 123, 213]);

        // 切到终点：取色器同步为 to 的原色，写 HEX 只改 to，from 不动。
        let chip_to = cx.debug_bounds("chip-to").expect("终点色块");
        cx.simulate_click(chip_to.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let to_before = app.read_with(cx, |app, _| (app.hub.state().to, app.color.rgb));
        assert_eq!(to_before.0, [255, 45, 149]);
        assert_eq!(to_before.1, to_before.0);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.color.hex_input.update(cx, |input, cx| {
                    input.set_value("#FF8800", window, cx);
                });
                app.on_color_text_changed(ColorField::Hex, true, window, cx);
            });
        });
        let (from, to) = app.read_with(cx, |app, _| (app.hub.state().from, app.hub.state().to));
        assert_eq!(from, [42, 123, 213], "编辑终点时起点不能被改");
        assert_eq!(to, [255, 136, 0]);
    }

    /// 一级分区切换 + 游戏联动只出现在「光影同步 → 游戏联动」页。
    #[gpui::test]
    fn page_tabs_switch_and_game_panel_is_its_own_page(cx: &mut TestAppContext) {
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("game-toggle").is_none(), "灯效页不应有游戏联动");

        // 灯效 → 音乐律动
        let tab = cx.debug_bounds("page-02").expect("music tab");
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (page, effect) = app.read_with(cx, |app, _| (app.page, app.hub.state().effect));
        assert_eq!(page, Page::Music);
        assert!(is_audio(effect), "音乐律动分区应自动选中音频效果");
        assert!(cx.debug_bounds("game-toggle").is_none(), "音乐律动页不应有游戏联动");

        // 音乐律动 → 光影同步（默认屏幕同步）
        let tab = cx.debug_bounds("page-03").expect("sync tab");
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (page, mode, effect) = app.read_with(cx, |app, _| {
            (app.page, app.sync_mode, app.hub.state().effect)
        });
        assert_eq!(page, Page::Sync);
        assert_eq!(mode, SyncMode::Screen);
        assert_eq!(effect, EffectKind::Screen);
        assert!(cx.debug_bounds("game-toggle").is_none(), "屏幕同步页不应有游戏联动");

        // 屏幕同步 → 游戏联动
        let row = cx.debug_bounds("sync-mode-1").expect("game mode row");
        cx.simulate_click(row.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (page, mode) = app.read_with(cx, |app, _| (app.page, app.sync_mode));
        assert_eq!(page, Page::Sync);
        assert_eq!(mode, SyncMode::Game);
        assert!(cx.debug_bounds("game-toggle").is_some(), "游戏联动页应显示游戏面板");

        // 回到灯效页：恢复之前的效果，游戏面板消失
        let tab = cx.debug_bounds("page-01").expect("effects tab");
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (page, effect) = app.read_with(cx, |app, _| (app.page, app.hub.state().effect));
        assert_eq!(page, Page::Effects);
        assert_eq!(effect, EffectKind::Gradient);
        assert!(cx.debug_bounds("game-toggle").is_none());
    }

    /// 回归：只给真正读取参数的效果显示颜色 / 速度控件；静态图 / 空素材不显示缩放、饱和、速度。
    #[gpui::test]
    fn controls_are_hidden_for_effects_that_never_read_them(cx: &mut TestAppContext) {
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        // 默认渐变：角度在，速度不在（旧版有速度死滑块）。
        assert!(cx.debug_bounds("ticktrack-Angle").is_some());
        assert!(cx.debug_bounds("ticktrack-Speed").is_none(), "渐变是静态图，不应显示速度");
        assert!(cx.debug_bounds("swatch-0").is_some(), "渐变应显示起点/终点色板");

        // 彩虹：颜色区整块收起，速度保留且生效。
        let b = cx.debug_bounds("nav-5").expect("rainbow nav");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("swatch-0").is_none(), "彩虹颜色由算法生成，不应显示色板");
        assert!(cx.debug_bounds("ticktrack-Speed").is_some(), "彩虹速度应生效并显示");
        // 星光：不再显示颜色区；速度已接入渲染器，保留。
        let b = cx.debug_bounds("nav-7").expect("sparkle nav");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("swatch-0").is_none(), "星光不应显示颜色色板");
        assert!(cx.debug_bounds("ticktrack-Speed").is_some());
        // 手绘：颜色当画笔，速度不显示。
        let b = cx.debug_bounds("nav-2").expect("paint nav");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("swatch-0").is_some(), "手绘的颜色是画笔色");
        assert!(cx.debug_bounds("ticktrack-Speed").is_none(), "手绘没有时间轴，不应显示速度");
        // 律动频谱：颜色是起点/终点双色；没有“速度”，有灵敏度。
        // （图片 / GIF 的控件显隐在 1440×900 快照 audit/after/image.png 里验证：未选素材无缩放/饱和/速度。）
        let b = cx.debug_bounds("page-02").expect("music tab");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let b = cx.debug_bounds("nav-9").expect("rhythm nav");
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("swatch-0").is_some());
        assert!(cx.debug_bounds("ticktrack-Speed").is_none());
        assert!(cx.debug_bounds("ticktrack-Sensitivity").is_some());
        let _ = app;
    }

    /// 新音乐风格：进入音乐页可按导航切到三频灯砖 / 双束追光 / 霓虹像素，颜色与参数区正确出现。
    #[gpui::test]
    fn added_music_styles_are_selectable_with_controls(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let tab = cx.debug_bounds("page-02").expect("music tab");
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for (nav_id, kind, key) in [
            ("nav-12", EffectKind::BassTiles, "\"bass_tiles\""),
            ("nav-13", EffectKind::Spotlights, "\"spotlights\""),
            ("nav-14", EffectKind::NeonMatrix, "\"neon_matrix\""),
            ("nav-15", EffectKind::HeartPulse, "\"heart_pulse\""),
            ("nav-16", EffectKind::ConcentricRipple, "\"concentric_ripple\""),
            ("nav-17", EffectKind::SoundWings, "\"sound_wings\""),
            ("nav-18", EffectKind::LightningBolt, "\"lightning_bolt\""),
            ("nav-19", EffectKind::LaserBeams, "\"laser_beams\""),
            ("nav-20", EffectKind::NeonCity, "\"neon_city\""),
            ("nav-21", EffectKind::RhythmRunway, "\"rhythm_runway\""),
            ("nav-22", EffectKind::LiquidMetal, "\"liquid_metal\""),
        ] {
            let row = cx
                .debug_bounds(nav_id)
                .unwrap_or_else(|| panic!("missing {nav_id} for {kind:?}"));
            cx.simulate_click(row.center(), Modifiers::default());
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let current = app.read_with(cx, |app, _| app.hub.state().effect);
            assert_eq!(current, kind);
            assert_eq!(serde_json::to_string(&kind).unwrap(), key);
            assert!(cx.debug_bounds("swatch-0").is_some(), "{kind:?} 应显示双色渐变板");
            assert!(cx.debug_bounds("ticktrack-Sensitivity").is_some());
            assert!(cx.debug_bounds("ticktrack-BeatSens").is_some());
            assert!(cx.debug_bounds("ticktrack-Speed").is_some());
        }
    }

    /// 云端卡片离线回归：预览不改场景；静态导入写 88 色 paint；GIF 预览/导入写本地 GIF 素材并落 scenes.json。
    #[gpui::test]
    fn cloud_cards_import_preview_and_scene_file_offline(cx: &mut TestAppContext) {
        let raw_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("mhub-presets")
            .join("raw");
        let still_json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(raw_dir.join("community-1002-ace_75-p1.json"))
                .expect("raw still fixture"),
        )
        .unwrap();
        let gif_json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(raw_dir.join("community-1003-ace_75-p1.json"))
                .expect("raw gif fixture"),
        )
        .unwrap();
        let still_items: Vec<mhub::CloudItem> =
            serde_json::from_value(still_json["data"]["list"].clone()).unwrap();
        let gif_items: Vec<mhub::CloudItem> =
            serde_json::from_value(gif_json["data"]["list"].clone()).unwrap();
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("cloud-ui-test-tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.scene_path = tmp.join("scenes.json");
            app.cloud.favorites_path = tmp.join("mhub-favorites.json");
            app.cloud.favorites.clear();
            app.cloud.favorites_only = false;
            app.scenes.clear();
            app.page = Page::Cloud;
            app.cloud.attempted = true;
            app.cloud.loading = false;
            app.cloud.loading_more = false;
            app.cloud.rx = None;
            app.cloud.kind = mhub::CloudKind::Still;
            app.cloud.cards = mhub::build_cards(&app.model, &still_items, mhub::CloudKind::Still)
                .into_iter()
                .take(2)
                .collect();
            assert_eq!(app.cloud.cards.len(), 2);
            let card = app.cloud.cards[0].clone();
            assert!(card.available, "静态卡片应可解码：{:?}", card.decode_error);

            // 预览：切到灯效页、只改当前状态，不写场景、不建 scenes.json。
            app.cloud_preview(&card);
            assert_eq!(app.page, Page::Effects);
            let st = app.hub.state();
            assert_eq!(st.effect, EffectKind::Paint);
            assert_eq!(st.custom.len(), 88);
            assert!(st.custom.iter().any(|c| *c != [0, 0, 0]));
            assert_eq!(st.brightness, 100);
            assert_eq!(app.cloud.preview_id, Some(card.item.id));
            assert!(app.scenes.is_empty(), "预览不应写入我的场景");
            assert!(!app.scene_path.exists(), "预览不应创建 scenes.json");

            // 导入静态：写入 scenes.json，且重复导入是更新而不是追加。
            app.cloud_import(&card);
            assert_eq!(app.scenes.len(), 1);
            assert_eq!(app.page, Page::Cloud);
            let saved: Vec<Scene> =
                serde_json::from_str(&std::fs::read_to_string(&app.scene_path).unwrap()).unwrap();
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].effect, EffectKind::Paint);
            assert_eq!(saved[0].brightness, 100);
            assert_eq!(saved[0].cloud_id, Some(card.item.id));
            assert_eq!(saved[0].custom.as_ref().unwrap().len(), 88);

            // 模拟旧版 Python 批处理装的静态场景（没有 cloud_id）：同名同色应识别为同一条并更新，
            // 而不是再塞一条，也不能覆盖内容不同的同名手绘场景。
            let base_name = app.scenes[0].name.clone();
            app.scenes[0].cloud_id = None;
            app.cloud_import(&card);
            assert_eq!(app.scenes.len(), 1, "重复导入应更新同一条云端场景");
            assert_eq!(app.scenes[0].name, base_name);
            assert_eq!(app.scenes[0].cloud_id, Some(card.item.id));

            // 社区里「渐变粉」有多条不同 ID/不同颜色：必须各存一条，第二条名字追加 · #ID。
            let duplicate_title_cards: Vec<mhub::CloudCard> =
                mhub::build_cards(&app.model, &still_items, mhub::CloudKind::Still)
                    .into_iter()
                    .filter(|c| c.title == "渐变粉" && c.available)
                    .collect();
            assert!(duplicate_title_cards.len() >= 2, "raw fixture should hold duplicate titles");
            let dup_a = duplicate_title_cards[0].clone();
            let dup_b = duplicate_title_cards[1].clone();
            assert_ne!(dup_a.item.id, dup_b.item.id);
            app.cloud_import(&dup_a);
            assert_eq!(app.scenes.len(), 2);
            assert_eq!(app.scenes[1].name, "迈从·渐变粉 · Ace 75");
            app.cloud_import(&dup_b);
            assert_eq!(app.scenes.len(), 3, "同名不同 ID 的预设不能互相覆盖");
            assert_eq!(
                app.scenes[2].name,
                format!("{} · #{}", dup_b.scene_name, dup_b.item.id)
            );
            assert_ne!(app.scenes[1].name, app.scenes[2].name);
            assert!(app.cloud_card_imported(&dup_a));
            assert!(app.cloud_card_imported(&dup_b));

            // GIF：生成到临时目录的 mhub-cloud 下，预览切灯效页并载入动画，导入后落盘。
            app.cloud.kind = mhub::CloudKind::Gif;
            app.cloud.cards = mhub::build_cards(&app.model, &gif_items, mhub::CloudKind::Gif)
                .into_iter()
                .take(1)
                .collect();
            let gcard = app.cloud.cards[0].clone();
            assert!(gcard.available, "GIF 卡片应可解码：{:?}", gcard.decode_error);
            app.cloud_preview(&gcard);
            assert_eq!(app.page, Page::Effects);
            let st = app.hub.state();
            assert_eq!(st.effect, EffectKind::Image);
            assert!(st.media.is_some(), "GIF 应已加载为图片灯效素材");
            assert_eq!(st.rate, 60);
            let gif_path = app.media_path.clone().expect("GIF 预览路径");
            assert!(gif_path.exists());
            assert!(gif_path.starts_with(&tmp), "测试素材必须落在临时目录");
            app.cloud_import(&gcard);
            assert_eq!(app.scenes.len(), 4);
            let gif_name = gif_path.file_name().unwrap().to_string_lossy().to_string();
            assert_eq!(gif_name, format!("mchose-1003-{}.gif", gcard.item.id));
            let saved: Vec<Scene> =
                serde_json::from_str(&std::fs::read_to_string(&app.scene_path).unwrap()).unwrap();
            assert_eq!(saved.len(), 4);
            assert_eq!(saved[3].effect, EffectKind::Image);
            assert_eq!(saved[3].cloud_id, Some(gcard.item.id));
            let mp = saved[3].media_path.clone().expect("GIF 场景应保存素材路径");
            assert!(std::path::Path::new(&mp).exists());
            assert_eq!(saved[3].brightness, 100);
            assert!(app.cloud_card_imported(&gcard));

            // 第二次导入同一 GIF：Windows 上要能覆盖已有素材，且列表不重复；模拟旧版无 cloud_id 的
            // GIF 场景时也能凭 mchose-<id>.gif 文件名认回同一条。
            app.scenes[3].cloud_id = None;
            app.cloud_import(&gcard);
            assert_eq!(app.scenes.len(), 4);
            assert_eq!(app.scenes[3].cloud_id, Some(gcard.item.id));
            assert!(gif_path.exists());
            assert!(std::fs::metadata(&gif_path).unwrap().len() > 1000);
            let names: std::collections::HashSet<String> =
                app.scenes.iter().map(|s| s.name.clone()).collect();
            assert_eq!(names.len(), 4, "场景名必须唯一");
        });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 本地收藏：收藏落盘、收藏视图后台解码、关键词防抖（输入法组字期间不查）、本地筛选、取消收藏。
    #[gpui::test]
    fn cloud_favorites_persist_and_search_locally(cx: &mut TestAppContext) {
        let raw_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("mhub-presets")
            .join("raw");
        let still_json: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(raw_dir.join("community-1002-ace_75-p1.json")).unwrap(),
        )
        .unwrap();
        let still_items: Vec<mhub::CloudItem> =
            serde_json::from_value(still_json["data"]["list"].clone()).unwrap();
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("cloud-favorites-test-tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.scene_path = tmp.join("scenes.json");
            app.cloud.favorites_path = tmp.join("mhub-favorites.json");
            app.cloud.favorites.clear();
            app.cloud.favorites_only = false;
            app.cloud.keyword.clear();
            app.cloud.pending_keyword = None;
            app.cloud.search_deadline = None;
            let card = mhub::build_card(&app.model, &still_items[0], mhub::CloudKind::Still);
            assert!(card.available, "fixture card should decode: {:?}", card.decode_error);
            app.cloud.cards = vec![card.clone()];
            app.cloud.total = 1;
            app.cloud.loaded_at = Some(Instant::now());
            app.cloud_toggle_favorite(&card);
            assert_eq!(app.cloud.favorites.len(), 1);
            assert!(app.cloud_is_favorite(card.item.id, card.kind));
            let saved: Vec<mhub::CloudFavorite> = serde_json::from_str(
                &std::fs::read_to_string(&app.cloud.favorites_path).unwrap(),
            )
            .unwrap();
            assert_eq!(saved.len(), 1);
            assert_eq!(saved[0].item.id, card.item.id);
            // 进入本地收藏视图（后台解码，不访问网络）。
            app.cloud.favorites_only = true;
            app.cloud_show_favorites();
        });
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            app.update(cx, |app, _cx| app.cloud_poll());
            if app.read_with(cx, |app, _| !app.cloud.loading && app.cloud.rx.is_none()) {
                break;
            }
        }
        let (loading, cards, total) = app.read_with(cx, |app, _| (app.cloud.loading, app.cloud.cards.len(), app.cloud.total));
        assert!(!loading, "收藏后台解码应完成");
        assert_eq!((cards, total), (1, 1));
        assert!(app.read_with(cx, |app, _| app.cloud.cards[0].available));

        // 输入法组字期间不触发；上屏后的非组字 Change 经过 420ms 防抖才提交。
        app.update(cx, |app, _cx| {
            app.cloud_on_search_change("渐变".into(), false);
            assert!(app.cloud.search_deadline.is_some());
            app.cloud_on_search_change("渐".into(), true);
            assert!(app.cloud.search_deadline.is_none(), "组字中不应发起查询");
            // IME 上屏后再来一次非组字的 Change，这时才开始 420ms 防抖。
            app.cloud_on_search_change("渐变".into(), false);
            assert!(app.cloud.search_deadline.is_some());
        });
        std::thread::sleep(Duration::from_millis(450));
        app.update(cx, |app, _cx| app.cloud_poll_search());
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            app.update(cx, |app, _cx| app.cloud_poll());
            if app.read_with(cx, |app, _| !app.cloud.loading && app.cloud.rx.is_none()) {
                break;
            }
        }
        let (kw, cards) = app.read_with(cx, |app, _| (app.cloud.keyword.clone(), app.cloud.cards.len()));
        assert_eq!(kw, "渐变");
        assert_eq!(cards, 1, "本地收藏按标题筛选仍命中「渐变粉爱心灯效」");

        // 不存在的关键词：不访问网络，本地结果为空并正常结束 loading。
        app.update(cx, |app, _cx| {
            app.cloud_on_search_change("绝对不存在的关键词".into(), false);
        });
        std::thread::sleep(Duration::from_millis(450));
        app.update(cx, |app, _cx| {
            app.cloud_poll_search();
        });
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            app.update(cx, |app, _cx| app.cloud_poll());
            if app.read_with(cx, |app, _| !app.cloud.loading && app.cloud.rx.is_none()) {
                break;
            }
        }
        let (kw, cards) = app.read_with(cx, |app, _| (app.cloud.keyword.clone(), app.cloud.cards.len()));
        assert_eq!(kw, "绝对不存在的关键词");
        assert_eq!(cards, 0);

        // 清空关键词并取消收藏：文件同步写回 []，收藏视图立即移除卡片。
        app.update(cx, |app, _cx| app.cloud_apply_search(String::new()));
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            app.update(cx, |app, _cx| app.cloud_poll());
            if app.read_with(cx, |app, _| !app.cloud.loading && app.cloud.rx.is_none()) {
                break;
            }
        }
        let card = app.read_with(cx, |app, _| app.cloud.cards[0].clone());
        assert_eq!(card.item.id, still_items[0].id);
        app.update(cx, |app, _cx| {
            app.cloud_toggle_favorite(&card);
            assert!(app.cloud.favorites.is_empty());
            assert!(app.cloud.cards.is_empty());
            assert_eq!(app.cloud.total, 0);
            app.cloud.favorites_only = false;
        });
        let saved: Vec<mhub::CloudFavorite> = serde_json::from_str(
            &std::fs::read_to_string(tmp.join("mhub-favorites.json")).unwrap(),
        )
        .unwrap();
        assert!(saved.is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 搜索框接的是 gpui-base InputState：真实键盘输入、退格与 Escape 清空都应生效，并进入 420ms 防抖。
    #[gpui::test]
    fn cloud_search_input_handles_typing_backspace_and_escape(cx: &mut TestAppContext) {
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("cloud-search-test-tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.scene_path = tmp.join("scenes.json");
            app.cloud.favorites_path = tmp.join("mhub-favorites.json");
            app.cloud.favorites.clear();
            app.page = Page::Cloud;
            app.cloud.attempted = true;
            app.cloud.loading = false;
            app.cloud.loading_more = false;
            app.cloud.rx = None;
            app.cloud.kind = mhub::CloudKind::Still;
            app.cloud.keyword.clear();
            app.cloud.pending_keyword = None;
            app.cloud.search_deadline = None;
            app.cloud.cards.clear();
            app.cloud.total = 0;
            app.cloud.loaded_at = Some(Instant::now());
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx.debug_bounds("cloud-search").expect("search box should be drawn");
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_keystrokes("love");
        cx.run_until_parked();
        let (value, pending, has_deadline) = app.read_with(cx, |app, cx| {
            (
                app.cloud_search.read(cx).value().to_string(),
                app.cloud.pending_keyword.clone(),
                app.cloud.search_deadline.is_some(),
            )
        });
        assert_eq!(value, "love");
        assert_eq!(pending.as_deref(), Some("love"));
        assert!(has_deadline, "非组字输入应启动 420ms 防抖");

        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
        assert_eq!(app.read_with(cx, |app, cx| app.cloud_search.read(cx).value().to_string()), "lov");

        // clean_on_escape：Escape 清空输入并触发 Change；提交后的关键词仍为空，不会发网络请求。
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        let (value, pending, loading) = app.read_with(cx, |app, cx| {
            (
                app.cloud_search.read(cx).value().to_string(),
                app.cloud.pending_keyword.clone(),
                app.cloud.loading,
            )
        });
        assert_eq!(value, "");
        assert!(pending.is_none());
        assert!(!loading);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 云端缩略图回归：转换后的 Draft 直接驱动 Field75 实体布局卡片；GIF 只在自己的
    /// 云端页签里唤醒缩略时钟，离开后停止；卡宽 / 操作按钮仍完整可点。
    #[gpui::test]
    fn cloud_thumbnails_render_field75_and_animate_only_on_cloud_gif_tab(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        let id = 424242_u64;
        let mut frame_a = vec![[0u8; 3]; 88];
        let mut frame_b = vec![[0u8; 3]; 88];
        // Esc / J：两帧互换，模拟真实 GIF 的逐键变色，并带一部分未点亮键 / 非 RGB 键。
        frame_a[41] = [255, 0, 0];
        frame_a[0] = [0, 222, 176];
        frame_b[41] = [0, 80, 255];
        frame_b[0] = [255, 200, 0];
        let draft = mhub::Draft {
            id,
            title: "双帧测试".into(),
            device: "Ace 75".into(),
            author: "测试作者".into(),
            share_code: "THUMB".into(),
            kind: mhub::CloudKind::Gif,
            frames: vec![frame_a, frame_b],
            delays_cs: vec![5, 5],
            source_frames: 2,
            duration_ms: 100,
            notes: Vec::new(),
            unmapped: Vec::new(),
            invalid_colors: 0,
        };
        let card = mhub::CloudCard {
            item: mhub::CloudItem {
                id,
                create_name: Some("测试作者".into()),
                device_name: Some("Ace 75".into()),
                down_num: Some(1200),
                like_num: Some(34),
                collect_num: Some(56),
                ..Default::default()
            },
            kind: mhub::CloudKind::Gif,
            title: draft.title.clone(),
            author: draft.author.clone(),
            device: draft.device.clone(),
            scene_name: draft.scene_name(),
            preview: vec![[255, 0, 0], [0, 222, 176]],
            fingerprint: None,
            frames: 2,
            duration_ms: 100,
            available: true,
            decode_error: None,
            draft: Some(draft),
        };
        app.update(cx, |app, _cx| {
            app.page = Page::Cloud;
            app.cloud.kind = mhub::CloudKind::Gif;
            app.cloud.cards = vec![card];
            app.cloud.total = 1;
            app.cloud.page = 1;
            app.cloud.attempted = true;
            app.cloud.loading = false;
            app.cloud.error = None;
            app.cloud.loaded_at = Some(Instant::now());
            app.cloud.thumb_epoch = Instant::now();
            app.cloud.thumb_ticks = 0;
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let thumb = cx.debug_bounds("cloud-thumb-424242").expect("Field75 缩略预览");
        assert!((231.0..=233.0).contains(&thumb.size.width.as_f32()), "缩略宽 {:?}", thumb.size.width);
        assert!((98.0..=100.0).contains(&thumb.size.height.as_f32()), "缩略高 {:?}", thumb.size.height);
        assert!(cx.debug_bounds("cloud-preview-424242").is_some());
        assert!(cx.debug_bounds("cloud-import-424242").is_some());
        assert!(cx.debug_bounds("cloud-favorite-424242").is_some());

        // GPUI 测试时钟：进入动态视图后，定时任务推进节拍（120ms 一次）并触发重绘。
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        let first = app.read_with(cx, |app, _| app.cloud.thumb_ticks);
        assert!(first >= 1, "云端 GIF 页应启动缩略时钟，ticks={first}");
        cx.executor().advance_clock(Duration::from_millis(260));
        cx.run_until_parked();
        let second = app.read_with(cx, |app, _| app.cloud.thumb_ticks);
        assert!(second >= first + 2, "120ms 节拍应继续：{first} → {second}");

        // 离开云端页后不再刷新缩略；GIF 预览对象仍留在列表中供返回。
        app.update(cx, |app, _cx| app.page = Page::Effects);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(700));
        cx.run_until_parked();
        let paused = app.read_with(cx, |app, _| app.cloud.thumb_ticks);
        assert_eq!(paused, second, "不在云端页时缩略时钟不得重绘");
        assert!(!app.read_with(cx, |app, _| app.cloud_thumbnails_active()));
    }

    /// 关于/更新页：位于左侧菜单最下方；可用、下载、就绪各状态都画出正确主按钮；
    /// 后台事件只按当前请求 seq 更新状态；打开关于页不改变灯效。
    #[gpui::test]
    fn about_page_shows_update_states_and_polls_events(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        let original_effect = app.read_with(cx, |app, _| app.hub.state().effect);
        let release = updater::ReleaseInfo {
            tag: "v0.2.0".into(),
            version: semver::Version::new(0, 2, 0),
            title: "Field75 HE Console v0.2.0".into(),
            notes: "## 更新\n- 云端缩略预览\n- 关于与自动更新".into(),
            release_url: format!("{}/tag/v0.2.0", updater::RELEASES_URL),
            published_at: "2026-12-27T00:00:00Z".into(),
            install: Some(updater::InstallAsset {
                name: "Field75HE.exe".into(),
                url: format!("{}/download/v0.2.0/Field75HE.exe", updater::RELEASES_URL),
                size: 53_093_376,
                sha256: "ab".repeat(32),
            }),
        };
        app.update(cx, |app, cx| {
            // 测试不访问外网：标记已检查，直接切页并注入 Release 状态。
            app.about.attempted = true;
            app.switch_page(Page::About, cx);
            app.about.state = UpdateUiState::Available { release: release.clone() };
            app.about.last_release = Some(release.clone());
        });
        cx.run_until_parked();
        assert_eq!(app.read_with(cx, |app, _| app.page), Page::About);
        assert_eq!(app.read_with(cx, |app, _| app.hub.state().effect), original_effect);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("page-06").is_some(), "侧栏应有固定在最下方的「06 关于」");
        let page = cx.debug_bounds("about-page").expect("关于页应渲染");
        assert!(page.size.width > px(1000.) && page.size.height > px(500.));
        assert!(cx.debug_bounds("about-download-update").is_some(), "有更新应显示下载主按钮");
        assert!(cx.debug_bounds("about-open-releases").is_some());
        assert!(cx.debug_bounds("about-link-repo").is_some());
        assert!(cx.debug_bounds("about-link-releases").is_some());
        assert!(cx.debug_bounds("about-link-issues").is_some());

        // 下载进度 + 完成事件：seq 匹配时 Progress 写进度，Downloaded 进入 Ready 并记录真实字节数。
        let (tx, rx) = mpsc::channel();
        app.update(cx, |app, _cx| {
            app.about.seq = 7;
            app.about.rx = Some(rx);
            app.about.state = UpdateUiState::Downloading {
                release: release.clone(),
                got: 0,
                total: 53_093_376,
            };
        });
        tx.send(AboutEvent::Progress { seq: 7, got: 12_345_678, total: 53_093_376 }).unwrap();
        app.update(cx, |app, _cx| app.about_poll());
        assert!(app.read_with(cx, |app, _| matches!(
            &app.about.state,
            UpdateUiState::Downloading { got: 12_345_678, total: 53_093_376, .. }
        )));
        // 完成后进入 Ready，记录实际文件字节数（Feed 备用通道初始 size=0 时预览也能显示大小）。
        tx.send(AboutEvent::Downloaded {
            seq: 7,
            result: Ok((PathBuf::from("target").join("mock-Field75HE.exe.update"), "ab".repeat(32), 53_093_376)),
        })
        .unwrap();
        app.update(cx, |app, _cx| app.about_poll());
        let (staged, bytes) = app.read_with(cx, |app, _| match &app.about.state {
            UpdateUiState::Ready { staged, bytes, .. } => (staged.clone(), *bytes),
            _ => panic!("Downloaded 事件后应进入 Ready"),
        });
        assert_eq!(staged.file_name().unwrap().to_string_lossy(), "mock-Field75HE.exe.update");
        assert_eq!(bytes, 53_093_376);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("about-install-update").is_some(), "Ready 应显示重启安装按钮");
        assert!(cx.debug_bounds("about-download-update").is_none());

        // 过期 seq 的检查结果不能覆盖当前状态；错误态能展示重试。
        let (stale_tx, stale_rx) = mpsc::channel();
        app.update(cx, |app, _cx| app.about.rx = Some(stale_rx));
        stale_tx
            .send(AboutEvent::Checked {
                seq: 6,
                result: Err("stale".into()),
            })
            .unwrap();
        app.update(cx, |app, _cx| app.about_poll());
        assert!(matches!(app.read_with(cx, |app, _| matches!(app.about.state, UpdateUiState::Ready { .. })), true));
        app.update(cx, |app, _cx| {
            app.about.state = UpdateUiState::Error { message: "离线测试".into() };
            app.about.last_release = Some(release);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("about-download-update").is_some(), "下载失败后可直接重试");
        assert!(cx.debug_bounds("about-check-update").is_some());
    }

    /// 自动切场景：绑定 exe → 自动应用；遍历绑定应用保留原始快照；离开恢复；手动改过则保留；关闭恢复。
    #[gpui::test]
    fn auto_switch_restores_scene_and_respects_manual_override(cx: &mut TestAppContext) {
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("auto-switch-test-tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, cx| {
            app.scene_path = tmp.join("scenes.json");
            app.cloud.favorites_path = tmp.join("mhub-favorites.json");
            let value = serde_json::json!([
                {
                    "name": "专注", "effect": "solid", "color": [10, 20, 30],
                    "from": [0, 0, 0], "to": [0, 0, 0], "angle": 0.0, "speed": 1.0,
                    "brightness": 23, "auto_apps": ["code.exe"]
                },
                {
                    "name": "游戏", "effect": "gradient", "color": [0, 0, 0],
                    "from": [255, 0, 0], "to": [0, 0, 255], "angle": 0.0, "speed": 1.0,
                    "brightness": 77, "auto_apps": ["game.exe"]
                }
            ]);
            app.scenes = serde_json::from_value(value).unwrap();
            {
                let mut st = app.hub.state.lock().unwrap();
                st.effect = EffectKind::Gradient;
                st.from = [1, 2, 3];
                st.to = [4, 5, 6];
                st.brightness = 70;
                st.speed = 1.23;
            }
            app.auto.enabled = true;
            app.auto.active_app.clear();

            app.auto_commit_foreground("code.exe".into());
            let st = app.state();
            assert_eq!((st.effect, st.brightness), (EffectKind::Solid, 23));
            assert_eq!(app.auto.applied_name.as_deref(), Some("专注"));
            assert!(app.auto.restore.is_some());

            // 直接切到另一个绑定应用：保留最初的快照，而不是把“专注”当成恢复目标。
            app.auto_commit_foreground("game.exe".into());
            let st = app.state();
            assert_eq!((st.effect, st.brightness), (EffectKind::Gradient, 77));
            assert_eq!(app.auto.applied_name.as_deref(), Some("游戏"));

            // 离开到未绑定应用：恢复快照（含颜色与速度等细节）。
            app.auto_commit_foreground("notepad.exe".into());
            let st = app.state();
            assert_eq!(st.effect, EffectKind::Gradient);
            assert_eq!(st.brightness, 70);
            assert_eq!((st.from, st.to), ([1, 2, 3], [4, 5, 6]));
            assert!((st.speed - 1.23).abs() < 1e-6);
            assert!(app.auto.restore.is_none());
            assert!(app.auto.applied_name.is_none());

            // 自动应用后手动改亮度：离开绑定应用时保留手动值，不强行恢复。
            app.auto_commit_foreground("game.exe".into());
            assert_eq!(app.state().brightness, 77);
            app.hub.state.lock().unwrap().brightness = 33;
            app.auto_commit_foreground("notepad.exe".into());
            assert_eq!(app.state().brightness, 33);
            assert_eq!(app.state().effect, EffectKind::Gradient);
            assert!(app.auto.restore.is_none());

            // 关闭自动切换：若当前自动场景未被手动改过，立即恢复进入前的状态。
            app.auto_commit_foreground("code.exe".into());
            assert_eq!((app.state().effect, app.state().brightness), (EffectKind::Solid, 23));
            app.auto_set_enabled(false, cx);
            assert!(!app.auto.enabled);
            assert_eq!(app.state().brightness, 33);
            assert_eq!(app.state().effect, EffectKind::Gradient);

            // 绑定/解绑写入 scenes.json，路径被归一化为小写 basename；同一 app 从旧场景移到新场景。
            app.auto_bind_scene(0, r"C:\Program Files\Microsoft VS Code\Code.EXE");
            assert_eq!(app.scenes[0].auto_apps, vec!["code.exe".to_string()]);
            app.auto_bind_scene(1, "Code.exe");
            assert!(app.scenes[0].auto_apps.is_empty());
            assert_eq!(
                app.scenes[1].auto_apps,
                vec!["code.exe".to_string(), "game.exe".to_string()]
            );
            let saved: Vec<Scene> =
                serde_json::from_str(&std::fs::read_to_string(&app.scene_path).unwrap()).unwrap();
            assert!(saved[0].auto_apps.is_empty());
            assert_eq!(
                saved[1].auto_apps,
                vec!["code.exe".to_string(), "game.exe".to_string()]
            );
            app.auto_unbind_scene(1, "CODE.EXE");
            assert_eq!(app.scenes[1].auto_apps, vec!["game.exe".to_string()]);
        });
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui::test]
    fn ai_config_only_activates_after_save_and_creative_apply_keeps_brightness(cx: &mut TestAppContext) {
        let tmp = std::env::temp_dir().join(format!("field75-ai-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.ai.settings_path = tmp.join("ai-settings.json");
            app.ai.key_path = tmp.join("ai-key.dpapi");
            app.ai.effective = None;
            app.ai.effective_provider.clear();
            app.ai.saved = false;
            app.ai.using_env = false;
            app.ai.api_key.clear();
            app.ai.key_provider.clear();
            app.ai.expanded = true;
        });

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.ai_select_provider("magpie", window, cx);
                assert!(app.ai.effective().is_none(), "只选择免 Key 服务不能立即激活 AI");
                let draft = app.ai_draft_config(cx, false).expect("草稿仍应可用于获取模型");
                assert_eq!(draft.model, "auto/deepseek-v4.1-flash");
                app.ai_model_input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
                assert!(app.ai_draft_config(cx, false).is_some(), "获取模型时允许模型框为空");
                assert!(app.ai_draft_config(cx, true).is_none(), "真正保存 / 生成仍必须有模型名");
                app.ai_model_input.update(cx, |input, cx| input.set_value(String::from("auto/deepseek-v4.1-flash"), window, cx));
                app.ai_save_config(window, cx);
                let active = app.ai.effective().expect("保存成功后 AI 配置才生效");
                assert_eq!(active.base_url, "http://127.0.0.1:3425/v1");
                assert_eq!(app.ai.effective_provider, "magpie");
            });
        });
        assert!(tmp.join("ai-settings.json").is_file(), "保存应落盘非秘密设置");

        app.update(cx, |app, cx| {
            {
                let mut st = app.hub.state.lock().unwrap();
                st.effect = EffectKind::Gradient;
                st.brightness = 37;
                st.speed = 1.2;
            }
            let preset = creative::generate_local("粉白糖樱爱心，中心更亮", creative::CreativeMode::Static, 7, &app.model);
            app.creative.output = Some(preset);
            app.creative_apply(cx);
        });
        let st = app.read_with(cx, |app, _| app.hub.state());
        assert_eq!(st.effect, EffectKind::Paint);
        assert_eq!(st.brightness, 37, "应用创作结果必须保留用户当前全局亮度");

        let plan = creative::AudioRecommendation {
            title: "测试呼吸",
            effect: EffectKind::Breath,
            from: [255, 100, 60],
            to: [255, 80, 110],
            accent: [255, 220, 160],
            speed: 0.7,
            sensitivity: 0.85,
            score: 0.5,
            reason: String::new(),
        };
        app.update(cx, |app, cx| app.creative_apply_audio(plan, cx));
        let st = app.read_with(cx, |app, _| app.hub.state());
        assert_eq!(st.effect, EffectKind::Breath);
        assert_eq!(st.brightness, 37, "应用音乐推荐必须保留用户当前全局亮度");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[gpui::test]
    fn ai_model_dropdown_closes_on_escape_and_outside_input(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.page = Page::Create;
            app.cloud.attempted = true;
            app.cloud.loading = false;
            app.cloud.cards.clear();
            app.cloud.error = Some("离线 UI 测试".into());
            app.ai.expanded = true;
            app.ai.models = vec![String::from("model-a"), String::from("model-b")];
            app.ai.model = String::from("model-a");
            app.ai.models_open = false;
        });
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.ai_model_input.update(cx, |input, cx| input.set_value(String::from("model-a"), window, cx));
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("ai-model-list").is_none(), "初始列表应收起");
        let model_input = cx.debug_bounds("ai-model-input").expect("模型输入框应渲染");
        cx.simulate_click(model_input.center(), Modifiers::default());
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let focused = cx.update(|window, cx| app.read_with(cx, |app, cx| app.ai_model_input.read(cx).focus_handle(cx).is_focused(window)));
        assert!(focused, "点击模型输入框后它应获得焦点");
        app.update(cx, |app, _cx| app.ai.models_open = true);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("ai-model-list").is_some(), "测试前模型列表应展开");

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!app.read_with(cx, |app, _| app.ai.models_open), "Escape 应收起模型列表");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("ai-model-list").is_none());

        app.update(cx, |app, _cx| app.ai.models_open = true);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("ai-model-list").is_some());
        let base_field = cx.debug_bounds("ai-base-field").expect("Base URL 输入框应渲染");
        cx.simulate_click(base_field.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let (model_focused, base_focused, open) = cx.update(|window, cx| app.read_with(cx, |app, cx| {
            (
                app.ai_model_input.read(cx).focus_handle(cx).is_focused(window),
                app.ai_base_input.read(cx).focus_handle(cx).is_focused(window),
                app.ai.models_open,
            )
        }));
        assert!(!open, "焦点移到其它输入框后应收起模型列表: model_focused={model_focused} base_focused={base_focused} open={open}");
        assert!(cx.debug_bounds("ai-model-list").is_none());
    }

    #[gpui::test]
    fn creative_empty_search_offers_clear_action_instead_of_retry(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::base::init(cx));
        let (app, cx) = cx.add_window_view(|window, cx| Field75App::new(window, cx));
        cx.run_until_parked();
        app.update(cx, |app, _cx| {
            app.page = Page::Create;
            app.cloud.kind = mhub::CloudKind::Still;
            app.cloud.cards.clear();
            app.cloud.total = 0;
            app.cloud.attempted = true;
            app.cloud.loading = false;
            app.cloud.loading_more = false;
            app.cloud.error = None;
            app.cloud.keyword = String::from("没有结果的关键词");
            app.cloud.pending_keyword = None;
            app.cloud.search_deadline = None;
            app.cloud.favorites_only = false;
            app.cloud.loaded_at = Some(Instant::now());
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("creative-seed-clear").is_some(), "空搜索应提供清除搜索入口");
        assert!(cx.debug_bounds("creative-seed-retry").is_none(), "正常空搜索不应伪装成载入失败");
        assert!(cx.debug_bounds("creative-page").is_some());
    }
}

#[cfg(test)]
mod game_tab_tests {
    use super::*;

    /// VALORANT（无畏契约）已屏蔽：游戏页签只剩 5 个，不存在 valorant 页签，三角洲行动仍在。
    #[test]
    fn valorant_tab_is_gone() {
        assert_eq!(GAME_TABS.len(), 5);
        assert!(GAME_TABS.iter().all(|t| t.key() != "valorant"));
        assert!(GAME_TABS.iter().all(|t| t.title() != "VALORANT"));
        assert!(GAME_TABS.contains(&GameTab::DeltaForce));
        assert_eq!(GAME_TABS.iter().filter(|t| **t == GameTab::DeltaForce).count(), 1);
    }

    /// 五个页签必须一一映射到真正控制数据源的 GameSource，不能只是 UI 文案。
    #[test]
    fn tabs_map_to_distinct_game_sources() {
        let mapped: Vec<GameSource> = GAME_TABS.iter().map(|t| game_source_for(*t)).collect();
        assert_eq!(
            mapped,
            vec![
                GameSource::Cs2,
                GameSource::Dota2,
                GameSource::Osu,
                GameSource::DeltaForce,
                GameSource::Custom
            ]
        );
        assert_eq!(game_tab_from_env_for_test("osu"), GameTab::Osu);
        assert_eq!(game_source_for(GameTab::DeltaForce), GameSource::DeltaForce);
    }

    fn game_tab_from_env_for_test(value: &str) -> GameTab {
        match value {
            "dota2" => GameTab::Dota2,
            "osu" => GameTab::Osu,
            "deltaforce" => GameTab::DeltaForce,
            "custom" => GameTab::Custom,
            _ => GameTab::Cs2,
        }
    }
}

#[cfg(test)]
mod scene_and_layout_tests {
    use super::*;

    fn minimal_scene_json() -> &'static str {
        r#"{
            "name": "场景 1", "effect": "gradient", "color": [0,222,176],
            "from": [0,212,255], "to": [255,45,149], "angle": 0.0, "speed": 1.0, "brightness": 70
        }"#
    }

    /// 旧场景缺字段时用默认值；新字段（帧率 / 手绘 / 素材路径 / 音频源）必须能完整 round-trip。
    #[test]
    fn scene_roundtrip_keeps_rate_custom_media_and_audio_source() {
        let mut s: Scene = serde_json::from_str(minimal_scene_json()).expect("旧场景可读");
        assert_eq!(s.rate, 40, "旧场景缺 rate 时默认 40");
        assert!(s.custom.is_none());
        assert!(s.media_path.is_none());
        assert!(s.audio_source.is_none());
        s.rate = 60;
        s.effect = EffectKind::Paint;
        s.custom = Some(vec![[1, 2, 3]; 88]);
        s.media_path = Some("C:/pics/a.gif".into());
        s.audio_source = Some(AudioMode::System);
        let json = serde_json::to_string(&s).unwrap();
        let back: Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(back.rate, 60);
        assert_eq!(back.custom.as_ref().unwrap().len(), 88);
        assert_eq!(back.custom.as_ref().unwrap()[87], [1, 2, 3]);
        assert_eq!(back.media_path.as_deref(), Some("C:/pics/a.gif"));
        assert_eq!(back.audio_source, Some(AudioMode::System));
    }

    /// 场景缩略色块：渐变显示起点 / 终点，中心扩散取色板槽位，不再误用无关的 `color`。
    #[test]
    fn scene_thumbnail_uses_the_color_the_effect_really_reads() {
        let mut s: Scene = serde_json::from_str(minimal_scene_json()).expect("场景可读");
        assert_eq!(scene_swatch_colors(&s), (s.from, s.to));
        s.effect = EffectKind::RhythmSpectrum;
        s.color = [1, 2, 3];
        assert_eq!(scene_swatch_colors(&s), (s.from, s.to), "音频渐变效果不读 color");
        s.effect = EffectKind::RadialSpread;
        assert_eq!(scene_swatch_colors(&s), (s.palette[0], s.palette[1]));
        s.effect = EffectKind::Breath;
        s.color = [9, 8, 7];
        assert_eq!(scene_swatch_colors(&s), ([9, 8, 7], [9, 8, 7]));
    }

    #[test]
    fn gradient_direction_labels_follow_angle_and_coordinate_system() {
        assert_eq!(gradient_direction_label(0.0), "左 → 右");
        assert_eq!(gradient_direction_label(45.0), "左上 → 右下");
        assert_eq!(gradient_direction_label(90.0), "上 → 下");
        assert_eq!(gradient_direction_label(135.0), "右上 → 左下");
        assert_eq!(gradient_direction_label(180.0), "右 → 左");
        assert_eq!(gradient_direction_label(225.0), "右下 → 左上");
        assert_eq!(gradient_direction_label(270.0), "下 → 上");
        assert_eq!(gradient_direction_label(315.0), "左下 → 右上");
        assert_eq!(gradient_direction_label(360.0), "左 → 右");
    }
}

#[cfg(test)]
mod audio_color_tests {
    use super::*;

    /// 回归锁：音频律动的默认配色回到 12 月 18 日版本（第十轮 Hive 原色），
    /// 极光锚色 / 色流实验已撤掉；当时存下的极光配色会被识别为「未改动默认」并换回 Hive 原色。
    #[test]
    fn audio_defaults_are_back_to_dec18_hive_colors() {
        assert_eq!(
            audio_default_colors(EffectKind::RhythmSpectrum),
            Some(([0xff, 0x00, 0x00], [0x00, 0x00, 0xff]))
        );
        assert_eq!(
            audio_default_colors(EffectKind::FireworkBurst),
            Some(([0xff, 0x5a, 0x1f], [0xff, 0xff, 0xff]))
        );
        assert_eq!(
            audio_default_colors(EffectKind::StarlightPulse),
            Some(([0x19, 0x41, 0xff], [0xff, 0x14, 0x5f]))
        );
        for (kind, from, to) in [
            (EffectKind::BassTiles, [0xff, 0x4d, 0x1f], [0x18, 0xc8, 0xff]),
            (EffectKind::Spotlights, [0x4f, 0x7d, 0xff], [0xff, 0xd1, 0x5c]),
            (EffectKind::NeonMatrix, [0x00, 0xe5, 0xb8], [0xff, 0x2b, 0xd6]),
            (EffectKind::HeartPulse, [0xff, 0x24, 0x59], [0xff, 0x9a, 0xd2]),
            (EffectKind::ConcentricRipple, [0x18, 0xd9, 0xff], [0x7c, 0x5c, 0xff]),
            (EffectKind::SoundWings, [0x00, 0xf5, 0xc8], [0xff, 0x4f, 0xd8]),
            (EffectKind::LightningBolt, [0xff, 0xf2, 0x4f], [0x7a, 0x5c, 0xff]),
            (EffectKind::LaserBeams, [0xff, 0x2d, 0x55], [0x2d, 0xe6, 0xff]),
            (EffectKind::NeonCity, [0x1e, 0x90, 0xff], [0xff, 0x3d, 0xbe]),
            (EffectKind::RhythmRunway, [0xff, 0xb0, 0x00], [0xff, 0x2b, 0xd6]),
            (EffectKind::LiquidMetal, [0x3b, 0x8c, 0xff], [0xb3, 0x66, 0xff]),
        ] {
            assert_eq!(audio_default_colors(kind), Some((from, to)));
            assert!(is_audio(kind) && uses_gradient(kind) && uses_speed(kind));
            assert!(is_audio_default_pair(from, to));
        }
        assert_eq!(audio_default_colors(EffectKind::RadialSpread), None);
        assert_eq!(
            default_palette(),
            [[0xff, 0x00, 0x00], [0xbe, 0x00, 0xff], [0xff, 0xf5, 0x00], [0x00, 0xff, 0x46]]
        );
        // 旧场景里若还留着第十一/十二轮的极光锚色/调色板，视为「没改过的默认」，自动换回 Hive 原色。
        for (_, from, to) in RETIRED_AUDIO_COLORS {
            assert!(is_untouched_color_pair(from, to));
            assert!(is_audio_default_pair(from, to));
        }
        assert!(is_untouched_color_pair(DEFAULT_GRADIENT_PAIR.0, DEFAULT_GRADIENT_PAIR.1));
        // 用户自己选的颜色不能被误判成默认。
        assert!(!is_untouched_color_pair([0x12, 0x34, 0x56], [0x65, 0x43, 0x21]));
        // 第十一/十二轮存下的场景多了 `color_flow` 字段：旧场景仍能读进来（未知字段忽略）。
        let old = r#"{
            "name": "旧场景", "effect": "rhythm_spectrum", "color": [0,222,176],
            "from": [0,229,255], "to": [255,43,214], "angle": 0.0, "speed": 1.0, "brightness": 70,
            "color_flow": 2.0
        }"#;
        let s: Scene = serde_json::from_str(old).expect("旧场景可读");
        assert_eq!(s.effect, EffectKind::RhythmSpectrum);
        assert_eq!(s.palette, default_palette());
        assert!(is_untouched_color_pair(s.from, s.to));
    }
}
