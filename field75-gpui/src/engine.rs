use std::f32::consts::PI;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::audio::{AudioFrame, AudioSource, BAND_COUNT};
use crate::media::{apply_saturation, sample_frame, MediaAsset};
use crate::model::Model;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    Gradient,
    Solid,
    Paint,
    Wave,
    Breath,
    Rainbow,
    Ripple,
    Sparkle,
    /// 旧版「频谱柱」`bars` 已合并到这里（保留反序列化别名，旧 scenes.json 仍可读）。
    #[serde(alias = "bars")]
    RhythmSpectrum,
    /// 旧版「频谱环」`spectrum` 已合并到这里。
    #[serde(alias = "spectrum")]
    RadialSpread,
    FireworkBurst,
    /// 旧版「脉动」`pulse` 已合并到这里。
    #[serde(alias = "pulse")]
    StarlightPulse,
    /// 三行八列灯砖：三行分别读低频 / 中频 / 高频，能量沿列扫过。
    BassTiles,
    /// 两束舞台追光 + 地面光斑：鼓点让光柱变宽、变亮并左右摇摆。
    Spotlights,
    /// 霓虹像素格：格子按时间与能量明灭，并随相位流动。
    NeonMatrix,
    /// 心形脉冲：心形随相对音量与拍点缩放，内部按径向渐变。
    HeartPulse,
    /// 同心声波：多圈细环从中心向外推进。
    ConcentricRipple,
    /// 声浪双翼：左右对称的两条翼形波形，振幅与线宽跟随响应。
    SoundWings,
    /// 闪电脉冲：主/副两条锯齿闪电随节拍加宽增亮。
    LightningBolt,
    /// 四束激光：四个定角激光束摇摆扫描，拍点加粗。
    LaserBeams,
    /// 霓虹都市：18 列楼群剪影与滚动窗格。
    NeonCity,
    /// 节奏跑道：透视射线与向前滚动的光条。
    RhythmRunway,
    /// 液态流光：七颗流动光球相互融合的金属液面。
    LiquidMetal,
    Image,
    Screen,
}

pub struct EffectMeta {
    pub kind: EffectKind,
    pub name: &'static str,
    pub desc: &'static str,
    pub group: &'static str,
}

pub const EFFECTS: &[EffectMeta] = &[
    EffectMeta { kind: EffectKind::Gradient, name: "渐变", desc: "双色沿角度过渡，适合桌面常驻", group: "静态" },
    EffectMeta { kind: EffectKind::Solid, name: "常亮", desc: "整把键盘一个颜色", group: "静态" },
    EffectMeta { kind: EffectKind::Paint, name: "手绘", desc: "逐键涂色，右键擦除", group: "静态" },
    EffectMeta { kind: EffectKind::Wave, name: "波浪", desc: "明暗沿横向流动", group: "动态" },
    EffectMeta { kind: EffectKind::Breath, name: "呼吸", desc: "整把键盘缓慢起伏", group: "动态" },
    EffectMeta { kind: EffectKind::Rainbow, name: "彩虹", desc: "色相沿键盘铺开并旋转", group: "动态" },
    EffectMeta { kind: EffectKind::Ripple, name: "涟漪", desc: "从中心向外扩散", group: "动态" },
    EffectMeta { kind: EffectKind::Sparkle, name: "星光", desc: "随机位置闪烁", group: "动态" },
    EffectMeta { kind: EffectKind::RhythmSpectrum, name: "律动频谱", desc: "可调灵敏度与方向的频段柱", group: "音频" },
    EffectMeta { kind: EffectKind::RadialSpread, name: "中心扩散", desc: "音浪从键盘中心向外扩散", group: "音频" },
    EffectMeta { kind: EffectKind::FireworkBurst, name: "烟花盛放", desc: "节拍触发绽放的火花环", group: "音频" },
    EffectMeta { kind: EffectKind::StarlightPulse, name: "星芒乐动", desc: "旋转星芒随节奏与音量脉动", group: "音频" },
    EffectMeta { kind: EffectKind::BassTiles, name: "三频灯砖", desc: "低中高三行色砖逐列点亮，能量沿横向扫过", group: "音频" },
    EffectMeta { kind: EffectKind::Spotlights, name: "双束追光", desc: "两束舞台光柱随鼓点摇摆、交叉与铺光", group: "音频" },
    EffectMeta { kind: EffectKind::NeonMatrix, name: "霓虹像素", desc: "动态灯格按能量明灭，随节奏斜向流动", group: "音频" },
    EffectMeta { kind: EffectKind::HeartPulse, name: "心形脉冲", desc: "心形随相对音量与拍点缩放，内部径向渐变", group: "音频" },
    EffectMeta { kind: EffectKind::ConcentricRipple, name: "同心声波", desc: "多圈细环从中心推出，线宽随响应变化", group: "音频" },
    EffectMeta { kind: EffectKind::SoundWings, name: "声浪双翼", desc: "左右对称翼形波随音量张开、随相位扇动", group: "音频" },
    EffectMeta { kind: EffectKind::LightningBolt, name: "闪电脉冲", desc: "双层锯齿闪电随节拍加宽增亮", group: "音频" },
    EffectMeta { kind: EffectKind::LaserBeams, name: "四束激光", desc: "四束定角激光摇摆扫描，拍点提亮", group: "音频" },
    EffectMeta { kind: EffectKind::NeonCity, name: "霓虹都市", desc: "楼群剪影随频段升降，窗格光流向上滚动", group: "音频" },
    EffectMeta { kind: EffectKind::RhythmRunway, name: "节奏跑道", desc: "透视跑道线展开，光条按能量向前奔跑", group: "音频" },
    EffectMeta { kind: EffectKind::LiquidMetal, name: "液态流光", desc: "七颗流动光球融合起伏，鼓点推大半径", group: "音频" },
    EffectMeta { kind: EffectKind::Image, name: "图片 / GIF", desc: "把图片或动图映射到 83 键灯位", group: "自定义" },
    EffectMeta { kind: EffectKind::Screen, name: "屏幕同步", desc: "实时采样桌面颜色照到键盘上", group: "同步" },
];

pub fn effect_meta(kind: EffectKind) -> &'static EffectMeta {
    EFFECTS.iter().find(|m| m.kind == kind).unwrap()
}

pub fn is_audio(kind: EffectKind) -> bool {
    matches!(
        kind,
        EffectKind::RhythmSpectrum
            | EffectKind::RadialSpread
            | EffectKind::FireworkBurst
            | EffectKind::StarlightPulse
            | EffectKind::BassTiles
            | EffectKind::Spotlights
            | EffectKind::NeonMatrix
            | EffectKind::HeartPulse
            | EffectKind::ConcentricRipple
            | EffectKind::SoundWings
            | EffectKind::LightningBolt
            | EffectKind::LaserBeams
            | EffectKind::NeonCity
            | EffectKind::RhythmRunway
            | EffectKind::LiquidMetal
    )
}

/// 使用「起点 → 终点」双色渐变的效果（渐变、律动频谱、烟花盛放、星芒乐动、
/// 三频灯砖、双束追光、霓虹像素）。
/// 中心扩散改用 Hive 的 4 色固定调色板（`LightState::palette`），不在其中。
pub fn uses_gradient(kind: EffectKind) -> bool {
    matches!(
        kind,
        EffectKind::Gradient
            | EffectKind::RhythmSpectrum
            | EffectKind::FireworkBurst
            | EffectKind::StarlightPulse
            | EffectKind::BassTiles
            | EffectKind::Spotlights
            | EffectKind::NeonMatrix
            | EffectKind::HeartPulse
            | EffectKind::ConcentricRipple
            | EffectKind::SoundWings
            | EffectKind::LightningBolt
            | EffectKind::LaserBeams
            | EffectKind::NeonCity
            | EffectKind::RhythmRunway
            | EffectKind::LiquidMetal
    )
}

/// 使用“当前颜色”单色拾取的普通效果（手绘时该颜色是画笔色）。
/// 彩虹 / 星光的颜色由算法生成，不在此列；图片 / 屏幕来自素材 / 抓屏。
pub fn uses_single_color(kind: EffectKind) -> bool {
    matches!(
        kind,
        EffectKind::Solid
            | EffectKind::Paint
            | EffectKind::Wave
            | EffectKind::Breath
            | EffectKind::Ripple
    )
}

/// 参数区“速度”滑块对这些效果真正生效。
/// 渐变 / 手绘没有时间轴；常亮本就不显示速度；图片 / GIF 只在加载到多帧动图时显示速度。
pub fn uses_speed(kind: EffectKind) -> bool {
    matches!(
        kind,
        EffectKind::Wave
            | EffectKind::Breath
            | EffectKind::Rainbow
            | EffectKind::Ripple
            | EffectKind::Sparkle
            | EffectKind::StarlightPulse
            | EffectKind::BassTiles
            | EffectKind::Spotlights
            | EffectKind::NeonMatrix
            | EffectKind::HeartPulse
            | EffectKind::ConcentricRipple
            | EffectKind::SoundWings
            | EffectKind::LightningBolt
            | EffectKind::LaserBeams
            | EffectKind::NeonCity
            | EffectKind::RhythmRunway
            | EffectKind::LiquidMetal
    )
}

/// 当前状态在无人操作时是否仍需要按帧重绘预览。
/// 常亮 / 渐变 / 手绘是静态图；图片只有动图才动；其余效果都有时间动画（含音频待命呼吸）。
pub fn effect_is_animated(state: &LightState) -> bool {
    match state.effect {
        EffectKind::Solid | EffectKind::Gradient | EffectKind::Paint => false,
        EffectKind::Image => state.media.as_ref().is_some_and(|m| m.animated),
        _ => true,
    }
}

#[derive(Clone, Debug)]
pub struct LightState {
    pub effect: EffectKind,
    pub running: bool,
    pub color: [u8; 3],
    pub from: [u8; 3],
    pub to: [u8; 3],
    pub angle: f32,
    pub brightness: u8,
    pub speed: f32,
    pub rate: u32,
    pub custom: Vec<[u8; 3]>,
    /// 音频灵敏度（0.2–3.0，默认 1）。
    pub sensitivity: f32,
    /// 节拍灵敏度（0.2–3.0，默认 1）。
    pub beat_sens: f32,
    /// 柱状/频谱方向：0=向上，1=向下，2=双向（从中间向上下）。
    pub direction: u8,
    /// 中心扩散的扩散范围（Hive expansionRange，默认 0.92）。
    pub expansion_range: f32,
    /// 扩散/爆发推进速度（Hive expansionSpeed，默认 1.0）。
    pub expansion_speed: f32,
    /// 烟花爆发的半径尺度（Hive radiusScale，默认 1.0）。
    pub radius_scale: f32,
    /// 星芒的花瓣数（Hive petalCount，默认 8）。
    pub petal_count: f32,
    /// 中心扩散的 4 色调色板（默认 Hive 原色：红 / 紫 / 黄 / 绿，按半径循环）。
    pub palette: [[u8; 3]; 4],
    /// 图片 / GIF 缩放（>1 放大，居中裁切）。
    pub scale: f32,
    /// 图片 / GIF / 屏幕色彩的饱和度（1 = 原样）。
    pub saturation: f32,
    /// 已加载的图片 / GIF 素材。
    pub media: Option<Arc<MediaAsset>>,
    pub media_name: String,
}

impl Default for LightState {
    fn default() -> Self {
        Self {
            effect: EffectKind::Gradient,
            running: false,
            color: [0x00, 0xde, 0xb0],
            from: [0x00, 0xd4, 0xff],
            to: [0xff, 0x2d, 0x95],
            angle: 0.0,
            brightness: 70,
            speed: 1.0,
            rate: 40,
            custom: vec![[0, 0, 0]; 88],
            sensitivity: 1.0,
            beat_sens: 1.0,
            direction: 0,
            expansion_range: 0.92,
            expansion_speed: 1.0,
            radius_scale: 1.0,
            petal_count: 8.0,
            palette: [
                [0xff, 0x00, 0x00],
                [0xbe, 0x00, 0xff],
                [0xff, 0xf5, 0x00],
                [0x00, 0xff, 0x46],
            ],
            scale: 1.0,
            saturation: 1.0,
            media: None,
            media_name: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FrameSnapshot {
    pub leds: [[u8; 3]; 88],
    pub audio: AudioFrame,
}

impl Default for FrameSnapshot {
    fn default() -> Self {
        Self { leds: [[0, 0, 0]; 88], audio: AudioFrame::default() }
    }
}

/// HID 传输模式：正常 / 设备忙时主动降速 / 断开重连。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportMode {
    Idle,
    Connecting,
    Normal,
    Slowed,
}

impl TransportMode {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            TransportMode::Idle => "待机",
            TransportMode::Connecting => "连接中",
            TransportMode::Normal => "正常",
            TransportMode::Slowed => "降速",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TransportStatus {
    pub mode: TransportMode,
    pub effective_fps: f32,
    pub ack_ms: f32,
    pub failures: u32,
    pub scheduler: SchedulerStats,
}

impl Default for TransportStatus {
    fn default() -> Self {
        Self {
            mode: TransportMode::Idle,
            effective_fps: 0.0,
            ack_ms: 0.0,
            failures: 0,
            scheduler: SchedulerStats::default(),
        }
    }
}

/// 输出调度器为什么选中这一帧。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendReason {
    Changed,
    KeepAlive,
}

/// 渲染线程交给输出线程的一帧。generation 用来拒绝切换/停止后仍留在队列里的旧帧。
#[derive(Clone, Debug)]
pub struct ScheduledFrame {
    pub generation: u64,
    #[allow(dead_code)]
    pub seq: u64,
    pub leds: [[u8; 3]; 88],
    #[allow(dead_code)]
    pub submitted_at: Instant,
}

/// 输出调度计数（累计值，便于界面诊断；帧数/fps 仍在 hub.frames / hub.fps 中按会话统计）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedulerStats {
    /// 渲染线程提交的帧数。
    pub submitted: u64,
    /// 尚未发送就被更新帧覆盖的旧帧数（latest-wins）。
    pub replaced: u64,
    /// 实际成功写到 HID 的帧数。
    pub written: u64,
    /// 与最后成功发送帧完全相同且在保活间隔内，跳过写入的帧数。
    pub deduped: u64,
    /// 长时间无变化后主动重发的同帧保活次数。
    pub keepalive: u64,
    /// 因 generation 过期而被丢弃的待发帧数。
    pub late_dropped: u64,
}

#[derive(Clone, Debug)]
pub enum SchedDecision {
    Send { frame: ScheduledFrame, reason: SendReason },
    Wait(Duration),
    Idle,
}

struct SchedInner {
    pending: Option<ScheduledFrame>,
    next_seq: u64,
    last_sent: Option<[[u8; 3]; 88]>,
    last_sent_at: Option<Instant>,
    last_attempt_at: Option<Instant>,
    target_fps: u32,
    stats: SchedulerStats,
}

/// HID 输出调度器（对应 M HUB 输出队列的核心规则）：
/// - 单槽 pending，渲染线程永远只覆盖最新帧（latest-wins），写入慢时不积压旧帧；
/// - 每设备串行发送，按目标帧率节流；新帧到达可以提前唤醒等待；
/// - 与最后**成功发送**的帧相同则在保活间隔内去重，不重复写 HID；
/// - 超过保活间隔才重发一次同帧；失败帧不会污染“最后已发送”记录；
/// - 待发帧 generation 过期直接丢弃。
pub struct OutputScheduler {
    inner: Mutex<SchedInner>,
    wake: std::sync::Condvar,
    keep_alive: Duration,
}

impl OutputScheduler {
    pub fn new(keep_alive: Duration) -> Self {
        Self {
            inner: Mutex::new(SchedInner {
                pending: None,
                next_seq: 0,
                last_sent: None,
                last_sent_at: None,
                last_attempt_at: None,
                target_fps: 60,
                stats: SchedulerStats::default(),
            }),
            wake: std::sync::Condvar::new(),
            keep_alive: keep_alive.max(Duration::from_millis(20)),
        }
    }

    pub fn submit(&self, generation: u64, leds: [[u8; 3]; 88], submitted_at: Instant) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        inner.next_seq = inner.next_seq.wrapping_add(1);
        let seq = inner.next_seq;
        if inner.pending.is_some() {
            inner.stats.replaced = inner.stats.replaced.wrapping_add(1);
        }
        inner.pending = Some(ScheduledFrame { generation, seq, leds, submitted_at });
        inner.stats.submitted = inner.stats.submitted.wrapping_add(1);
        drop(inner);
        self.wake.notify_one();
        seq
    }

    pub fn set_target_fps(&self, fps: u32) {
        let fps = fps.clamp(1, 120);
        let mut inner = self.inner.lock().unwrap();
        inner.target_fps = fps;
    }

    pub fn stats(&self) -> SchedulerStats {
        self.inner.lock().unwrap().stats
    }

    pub fn note_late_dropped(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.stats.late_dropped = inner.stats.late_dropped.wrapping_add(1);
    }

    /// 停止输出：清掉待发帧和链路去重状态；累计诊断计数保留。
    pub fn reset_for_idle(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.pending = None;
        inner.last_sent = None;
        inner.last_sent_at = None;
        inner.last_attempt_at = None;
    }

    /// 重连/重新打开设备：下一次必须重新发一帧完整数据，不能沿用旧链路去重状态。
    pub fn reset_link(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.last_sent = None;
        inner.last_sent_at = None;
        inner.last_attempt_at = None;
    }

    /// 纯调度决策，不阻塞、不碰 HID；便于用合成时钟做单元测试。
    pub fn poll(&self, now: Instant, running: bool, generation: u64) -> SchedDecision {
        let mut inner = self.inner.lock().unwrap();
        if !running {
            inner.pending = None;
            return SchedDecision::Idle;
        }
        let interval = Duration::from_secs_f64(1.0 / inner.target_fps.max(1) as f64);
        loop {
            if inner
                .pending
                .as_ref()
                .is_some_and(|p| p.generation != generation)
            {
                inner.pending = None;
                inner.stats.late_dropped = inner.stats.late_dropped.wrapping_add(1);
            }
            let Some(frame) = inner.pending.as_ref() else {
                // 没有新帧：最多等 50ms 再检查 running/generation；新提交会通过 condvar 立即唤醒。
                let wait = match inner.last_attempt_at {
                    Some(last) => (last + interval)
                        .checked_duration_since(now)
                        .map(|d| d.min(Duration::from_millis(50)))
                        .unwrap_or(Duration::from_millis(1)),
                    None => Duration::from_millis(50),
                };
                return SchedDecision::Wait(wait.max(Duration::from_millis(1)));
            };
            if let Some(last) = inner.last_attempt_at {
                let due = last + interval;
                if now < due {
                    // 节流等待期间不消费 pending：新帧可以继续覆盖它。
                    return SchedDecision::Wait(
                        (due - now)
                            .min(Duration::from_millis(50))
                            .max(Duration::from_millis(1)),
                    );
                }
            }
            let same = inner
                .last_sent
                .as_ref()
                .is_some_and(|sent| sent == &frame.leds);
            let fresh_enough = inner
                .last_sent_at
                .is_some_and(|t| now.saturating_duration_since(t) < self.keep_alive);
            if same && fresh_enough {
                // 与最后一次真正发送的帧相同：消费掉它但不写 HID。
                inner.pending = None;
                inner.stats.deduped = inner.stats.deduped.wrapping_add(1);
                inner.last_attempt_at = Some(now);
                continue;
            }
            let frame = inner.pending.take().expect("pending frame checked");
            inner.last_attempt_at = Some(now);
            let reason = if same { SendReason::KeepAlive } else { SendReason::Changed };
            return SchedDecision::Send { frame, reason };
        }
    }

    /// 只有 write_frame 返回成功之后才调用：失败帧绝不能写入 last_sent。
    pub fn on_write_success(&self, frame: &ScheduledFrame, reason: SendReason, now: Instant) {
        let mut inner = self.inner.lock().unwrap();
        inner.last_sent = Some(frame.leds);
        inner.last_sent_at = Some(now);
        inner.stats.written = inner.stats.written.wrapping_add(1);
        if reason == SendReason::KeepAlive {
            inner.stats.keepalive = inner.stats.keepalive.wrapping_add(1);
        }
    }

    /// 等待新帧或超时；调用方只在 writer 线程使用。
    pub fn wait_for_change(&self, timeout: Duration) {
        let inner = self.inner.lock().unwrap();
        let _ = self.wake.wait_timeout(inner, timeout.max(Duration::from_millis(1)));
    }
}

/// 游戏事件触发的短时灯效叠层。
#[derive(Clone, Debug)]
pub struct GameOverlay {
    #[allow(dead_code)]
    pub kind: String,
    #[allow(dead_code)]
    pub label: String,
    pub color: [u8; 3],
    pub start: Instant,
    pub duration: f32,
}

#[derive(Clone, Debug)]
pub struct GameStatus {
    pub gsi_ok: bool,
    pub gsi_port: u16,
    pub tosu_ok: bool,
    pub last: Option<(String, Instant)>,
}

impl Default for GameStatus {
    fn default() -> Self {
        Self { gsi_ok: false, gsi_port: crate::games::GSI_PORT_DEFAULT, tosu_ok: false, last: None }
    }
}

/// 屏幕视觉识别（VALORANT / 三角洲行动）的实时状态，给游戏联动页显示。
#[derive(Clone, Debug, Default)]
pub struct VisionStatus {
    pub running: bool,
    /// "valorant" / "deltaforce" / ""
    pub game: String,
    pub detail: String,
    pub frames: u64,
    pub fps: f32,
}

/// 键盘 HID 写入所有权阶段（设备固件为真正 owner；Sync 表示本程序持有设备并持续写入 RAM 帧）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LightingPhase {
    /// 未接管：键盘由本地固件灯效控制。
    Local,
    /// 已请求输出，正在打开 HID / 等待设备。
    Acquiring,
    /// 已取得 HID，正在输出画面；generation 对应当前所有权。
    Sync,
    /// 已请求交还，正在关闭 HID 句柄。
    Releasing,
    /// 获取或写入失败（会继续重试；错误原因保留在 last_error）。
    Failed,
}

impl LightingPhase {
    pub fn label(self) -> &'static str {
        match self {
            LightingPhase::Local => "本地固件",
            LightingPhase::Acquiring => "获取 HID",
            LightingPhase::Sync => "同步输出",
            LightingPhase::Releasing => "交还中",
            LightingPhase::Failed => "输出故障",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LightingOwnershipStatus {
    pub phase: LightingPhase,
    /// 单调递增的所有权代次：开始/停止输出、切换游戏总开关/来源都会递增。
    pub generation: u64,
    pub owner: String,
    pub last_error: Option<String>,
    pub transitions: u64,
}

impl Default for LightingOwnershipStatus {
    fn default() -> Self {
        Self {
            phase: LightingPhase::Local,
            generation: 0,
            owner: "本地固件".into(),
            last_error: None,
            transitions: 0,
        }
    }
}

fn owner_for_effect(effect: EffectKind) -> &'static str {
    if is_audio(effect) {
        "音乐律动"
    } else if effect == EffectKind::Screen {
        "屏幕同步"
    } else {
        "灯效控制台"
    }
}

pub struct Hub {
    pub state: Mutex<LightState>,
    pub frame: Mutex<FrameSnapshot>,
    pub connected: Mutex<bool>,
    pub error: Mutex<Option<String>>,
    pub frames: Mutex<u64>,
    pub fps: Mutex<f32>,
    pub reconnects: Mutex<u32>,
    pub transport: Mutex<TransportStatus>,
    pub audio: crate::audio::AudioController,
    pub demo_audio: bool,
    pub overlay: Mutex<Option<GameOverlay>>,
    /// 游戏联动总开关：默认关闭，只有用户显式开启后才启动所选游戏的接入。
    pub game_enabled: Mutex<bool>,
    /// 当前选择的游戏来源；CS2 / Dota2 共用 GSI 监听，osu! 用 tosu，三角洲用屏幕+音频识别，通用只用 /event。
    pub game_source: Mutex<crate::games::GameSource>,
    pub game_status: Mutex<GameStatus>,
    pub vision: Mutex<VisionStatus>,
    pub screen_error: Mutex<Option<String>>,
    /// 正式化的 HID 所有权状态 + 代次。旧的异步结果必须带上 generation 才能写入。
    pub ownership: Mutex<LightingOwnershipStatus>,
}

impl Hub {
    pub fn new(demo_audio: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(LightState::default()),
            frame: Mutex::new(FrameSnapshot::default()),
            connected: Mutex::new(false),
            error: Mutex::new(None),
            frames: Mutex::new(0),
            fps: Mutex::new(0.0),
            reconnects: Mutex::new(0),
            transport: Mutex::new(TransportStatus::default()),
            audio: crate::audio::AudioController::new(),
            demo_audio,
            overlay: Mutex::new(None),
            game_enabled: Mutex::new(false),
            game_source: Mutex::new(crate::games::GameSource::Cs2),
            game_status: Mutex::new(GameStatus::default()),
            vision: Mutex::new(VisionStatus::default()),
            screen_error: Mutex::new(None),
            ownership: Mutex::new(LightingOwnershipStatus::default()),
        })
    }

    pub fn state(&self) -> LightState {
        self.state.lock().unwrap().clone()
    }

    pub fn frame(&self) -> FrameSnapshot {
        *self.frame.lock().unwrap()
    }

    pub fn ownership(&self) -> LightingOwnershipStatus {
        self.ownership.lock().unwrap().clone()
    }

    pub fn generation(&self) -> u64 {
        self.ownership.lock().unwrap().generation
    }

    pub fn is_output_running(&self) -> bool {
        self.state.lock().unwrap().running
    }

    /// 唯一的输出开关入口：修改 running 的同时推进 ownership generation 并进入获取/交还阶段。
    pub fn set_output_running(&self, running: bool) -> bool {
        let (changed, effect) = {
            let mut st = self.state.lock().unwrap();
            if st.running == running {
                (false, st.effect)
            } else {
                st.running = running;
                (true, st.effect)
            }
        };
        if changed {
            {
                let mut own = self.ownership.lock().unwrap();
                own.generation = own.generation.wrapping_add(1);
                own.transitions = own.transitions.wrapping_add(1);
                own.last_error = None;
                if running {
                    own.phase = LightingPhase::Acquiring;
                    own.owner = owner_for_effect(effect).into();
                } else {
                    own.phase = LightingPhase::Releasing;
                    own.owner = "交还中".into();
                }
            }
            if !running {
                *self.overlay.lock().unwrap() = None;
            }
        } else if !running {
            *self.overlay.lock().unwrap() = None;
        }
        running
    }

    pub fn is_game_enabled(&self) -> bool {
        *self.game_enabled.lock().unwrap()
    }

    /// 游戏总开关：变化时推进 generation；关闭立即清空叠层，旧代次延时事件全部失效。
    pub fn set_game_enabled(&self, enabled: bool) -> bool {
        let changed = {
            let mut e = self.game_enabled.lock().unwrap();
            if *e == enabled {
                false
            } else {
                *e = enabled;
                true
            }
        };
        if changed {
            {
                let mut own = self.ownership.lock().unwrap();
                own.generation = own.generation.wrapping_add(1);
                own.transitions = own.transitions.wrapping_add(1);
            }
            *self.overlay.lock().unwrap() = None;
        }
        enabled
    }

    /// 切换游戏来源：推进 generation，旧来源还在路上的识别结果 / 轮询响应会被丢弃。
    pub fn select_game_source(&self, source: crate::games::GameSource) {
        let changed = {
            let mut cur = self.game_source.lock().unwrap();
            if *cur == source {
                false
            } else {
                *cur = source;
                true
            }
        };
        if changed {
            let mut own = self.ownership.lock().unwrap();
            own.generation = own.generation.wrapping_add(1);
            own.transitions = own.transitions.wrapping_add(1);
            drop(own);
            *self.overlay.lock().unwrap() = None;
        }
    }

    /// 接收一个游戏事件：设置叠层并记录最近事件（UI 显示）。默认绑定当前 generation。
    pub fn push_game_event(&self, kind: &str, label: &str, color: [u8; 3], duration: f32) {
        let generation = self.generation();
        self.push_game_event_for(generation, kind, label, color, duration);
    }

    /// 异步生产者版本：只有捕获时的 generation 仍是当前代次才接受事件。
    pub fn push_game_event_for(
        &self,
        generation: u64,
        kind: &str,
        label: &str,
        color: [u8; 3],
        duration: f32,
    ) {
        if !*self.game_enabled.lock().unwrap() {
            return;
        }
        let now = Instant::now();
        {
            // 与 set_game_enabled / select_game_source 的 generation 推进串行化：
            // 检查通过后到真正写入 overlay 之间不能再插入一次关闭/切换，否则会留下迟到叠层。
            let own = self.ownership.lock().unwrap();
            if own.generation != generation {
                return;
            }
            *self.overlay.lock().unwrap() = Some(GameOverlay {
                kind: kind.to_string(),
                label: label.to_string(),
                color,
                start: now,
                duration: duration.clamp(0.15, 6.0),
            });
        }
        self.game_status.lock().unwrap().last = Some((label.to_string(), now));
        eprintln!("[game] {kind}: {label}");
    }

    pub(crate) fn mark_ownership_synced(&self, generation: u64) {
        let effect = self.state.lock().unwrap().effect;
        let owner = owner_for_effect(effect);
        let mut own = self.ownership.lock().unwrap();
        if own.generation == generation {
            own.phase = LightingPhase::Sync;
            own.owner = owner.into();
            own.last_error = None;
        }
    }

    pub(crate) fn mark_ownership_problem(&self, generation: u64, failed: bool, error: String) {
        let mut own = self.ownership.lock().unwrap();
        if own.generation == generation {
            own.phase = if failed { LightingPhase::Failed } else { LightingPhase::Acquiring };
            own.last_error = if error.is_empty() { None } else { Some(error) };
        }
    }

    pub(crate) fn mark_ownership_releasing(&self, generation: u64) {
        let mut own = self.ownership.lock().unwrap();
        if own.generation == generation {
            own.phase = LightingPhase::Releasing;
            own.owner = "交还中".into();
        }
    }

    pub(crate) fn mark_ownership_local(&self, generation: u64) {
        let mut own = self.ownership.lock().unwrap();
        if own.generation == generation {
            own.phase = LightingPhase::Local;
            own.owner = "本地固件".into();
            own.last_error = None;
        }
    }
}

/// 降速模式的目标帧率上限。
const SLOW_FPS: u32 = 20;
/// 降速后连续成功多少帧回到正常速率。
const RECOVER_FRAMES: u32 = 16;
/// 连续失败多少帧后放弃当前设备并重连。
const RECONNECT_AFTER_FAILS: u32 = 3;

/// 输出层保活：画面长时间完全不变时，至少每 500ms 重发一帧同内容数据。
const OUTPUT_KEEPALIVE_MS: u64 = 500;

fn publish_transport(
    hub: &Arc<Hub>,
    mode: TransportMode,
    running: bool,
    has_device: bool,
    target: u32,
    ack_ms: f32,
    failures: u32,
    scheduler: &OutputScheduler,
) {
    let measured = *hub.fps.lock().unwrap();
    let mut tr = hub.transport.lock().unwrap();
    tr.mode = mode;
    tr.effective_fps = if running && has_device {
        if measured > 0.2 { measured } else { target as f32 }
    } else {
        0.0
    };
    tr.ack_ms = ack_ms;
    tr.failures = failures;
    tr.scheduler = scheduler.stats();
}

/// 专用 HID 输出线程：唯一持有设备句柄并写灯。渲染线程只往调度器投递最新帧，
/// 写入慢/设备忙时不会积压旧帧，也不会阻塞 UI 预览和音频/抓屏渲染。
fn output_writer_loop(hub: Arc<Hub>, scheduler: Arc<OutputScheduler>) {
    let mut device: Option<hidapi::HidDevice> = None;
    let mut open_failures: u32 = 0;
    let mut frames: u64 = 0;
    let mut fps_window = Instant::now();
    let mut fps_frames: u32 = 0;
    let mut next_open = Instant::now();
    let mut mode = TransportMode::Idle;
    let mut fail_frames: u32 = 0;
    let mut good_frames: u32 = 0;
    let mut ack_ms: f32 = 0.0;
    // 官方全局亮度是设备配置状态：只借用一个 brightness 字节，交还时恢复。
    // original_hw_brightness 在整个「开始输出 → 交还」会话内保留；重连不覆盖它。
    let mut hw_mode: Option<u8> = None;
    let mut original_hw_brightness: Option<(u8, u8)> = None;
    let mut applied_hw_brightness: Option<u8> = None;

    loop {
        let running = hub.is_output_running();
        let generation = hub.generation();
        let state_rate = hub.state.lock().unwrap().rate.clamp(20, 60);
        let target = if mode == TransportMode::Slowed { state_rate.min(SLOW_FPS) } else { state_rate };
        scheduler.set_target_fps(target);

        if !running {
            if let Some(dev) = device.take() {
                if let (Some(mode), Some((original_mode, original))) =
                    (hw_mode, original_hw_brightness)
                {
                    let restore_mode = if mode == original_mode { mode } else { original_mode };
                    match write_hardware_brightness(&dev, restore_mode, original) {
                        Ok(()) => eprintln!(
                            "[hid] restored hardware brightness={original} (mode {restore_mode})"
                        ),
                        Err(e) => eprintln!("[hid] restore hardware brightness failed: {e}"),
                    }
                }
                drop(dev);
                hub.mark_ownership_releasing(generation);
                eprintln!("[hid] released");
            }
            hw_mode = None;
            original_hw_brightness = None;
            applied_hw_brightness = None;
            hub.mark_ownership_local(generation);
            scheduler.reset_for_idle();
            mode = TransportMode::Idle;
            open_failures = 0;
            fail_frames = 0;
            good_frames = 0;
            ack_ms = 0.0;
            frames = 0;
            fps_frames = 0;
            fps_window = Instant::now();
            next_open = Instant::now();
            *hub.frames.lock().unwrap() = 0;
            *hub.fps.lock().unwrap() = 0.0;
            *hub.connected.lock().unwrap() = false;
            *hub.error.lock().unwrap() = None;
            publish_transport(&hub, mode, false, false, target, ack_ms, fail_frames, &scheduler);
            thread::sleep(Duration::from_millis(30));
            continue;
        }

        if mode == TransportMode::Idle {
            mode = TransportMode::Connecting;
        }
        if device.is_none() {
            if mode != TransportMode::Connecting {
                mode = TransportMode::Connecting;
            }
            if Instant::now() >= next_open {
                hub.mark_ownership_problem(generation, false, String::new());
                match open_device() {
                    Ok(dev) => {
                        if !hub.is_output_running() {
                            // 打开期间用户已停止：不把句柄留在一个待关闭的状态里。
                            drop(dev);
                            mode = TransportMode::Idle;
                            continue;
                        }
                        // 新连接先读当前工作模式与官方亮度，留作交还时恢复；失败按连接失败处理。
                        let hw = (|| -> Result<(u8, u8), String> {
                            let active_mode = read_active_light_mode(&dev)?;
                            let current = read_hardware_brightness(&dev, active_mode)?;
                            Ok((active_mode, current))
                        })();
                        let (active_mode, current_brightness) = match hw {
                            Ok(v) => v,
                            Err(e) => {
                                open_failures += 1;
                                next_open = Instant::now()
                                    + Duration::from_millis(
                                        500u64.saturating_mul(1u64 << open_failures.min(3)),
                                    );
                                *hub.connected.lock().unwrap() = false;
                                let message = format!("读取官方亮度状态失败：{e}");
                                *hub.error.lock().unwrap() = Some(message.clone());
                                hub.mark_ownership_problem(generation, true, message);
                                continue;
                            }
                        };
                        if original_hw_brightness.is_none() {
                            original_hw_brightness = Some((active_mode, current_brightness));
                        }
                        hw_mode = Some(active_mode);
                        applied_hw_brightness = None;
                        eprintln!(
                            "[hid] hardware brightness before control: mode={active_mode} brightness={current_brightness}"
                        );
                        device = Some(dev);
                        open_failures = 0;
                        fail_frames = 0;
                        good_frames = 0;
                        ack_ms = 0.0;
                        fps_frames = 0;
                        fps_window = Instant::now();
                        *hub.fps.lock().unwrap() = 0.0;
                        mode = TransportMode::Normal;
                        *hub.connected.lock().unwrap() = true;
                        *hub.error.lock().unwrap() = None;
                        // 新链路：清掉去重/节流基准，第一帧必须真正写出。
                        scheduler.reset_link();
                        hub.mark_ownership_synced(hub.generation());
                        eprintln!("[hid] connected");
                    }
                    Err(e) => {
                        open_failures += 1;
                        let message = e.clone();
                        let backoff = (500u64.saturating_mul(1 << open_failures.min(3))).min(3000);
                        next_open = Instant::now() + Duration::from_millis(backoff);
                        if open_failures >= 3 {
                            *hub.connected.lock().unwrap() = false;
                            *hub.error.lock().unwrap() = Some(e);
                            hub.mark_ownership_problem(
                                generation,
                                true,
                                format!("无法获取 HID：{message}"),
                            );
                        }
                    }
                }
            }
        }

        if device.is_none() {
            publish_transport(&hub, mode, true, false, target, ack_ms, fail_frames, &scheduler);
            thread::sleep(Duration::from_millis(30));
            continue;
        }

        // 官方亮度语义：把 state.brightness (0–100) 写入当前模式的官方全局亮度字节。
        // 控制期间不再靠 PC 端乘亮度来假装调光；值变化或重连后立即重新应用。
        let desired_brightness = hub.state.lock().unwrap().brightness.min(100);
        if applied_hw_brightness != Some(desired_brightness) {
            if let (Some(dev), Some(active_mode)) = (device.as_ref(), hw_mode) {
                match write_hardware_brightness(dev, active_mode, desired_brightness) {
                    Ok(()) => {
                        applied_hw_brightness = Some(desired_brightness);
                        eprintln!(
                            "[hid] hardware brightness={desired_brightness} (mode {active_mode})"
                        );
                    }
                    Err(e) => {
                        let message = format!("设置硬件亮度失败：{e}");
                        *hub.error.lock().unwrap() = Some(message.clone());
                        hub.mark_ownership_problem(hub.generation(), true, message);
                        publish_transport(
                            &hub,
                            mode,
                            hub.is_output_running(),
                            true,
                            target,
                            ack_ms,
                            fail_frames,
                            &scheduler,
                        );
                        thread::sleep(Duration::from_millis(30));
                        continue;
                    }
                }
            }
        }

        let decision = scheduler.poll(Instant::now(), hub.is_output_running(), hub.generation());
        match decision {
            SchedDecision::Send { frame, reason } => {
                let current_gen = hub.generation();
                if !hub.is_output_running() || frame.generation != current_gen {
                    scheduler.note_late_dropped();
                    publish_transport(&hub, mode, hub.is_output_running(), true, target, ack_ms, fail_frames, &scheduler);
                    continue;
                }
                let t0 = Instant::now();
                let result = write_frame(device.as_ref().expect("device present"), &frame.leds);
                match result {
                    Ok(()) => {
                        let done = Instant::now();
                        scheduler.on_write_success(&frame, reason, done);
                        frames += 1;
                        fps_frames += 1;
                        *hub.frames.lock().unwrap() = frames;
                        if fps_window.elapsed() >= Duration::from_millis(500) {
                            let fps = fps_frames as f32 / fps_window.elapsed().as_secs_f32();
                            *hub.fps.lock().unwrap() = fps;
                            fps_window = Instant::now();
                            fps_frames = 0;
                        }
                        ack_ms = t0.elapsed().as_secs_f32() * 1000.0;
                        fail_frames = 0;
                        *hub.error.lock().unwrap() = None;
                        *hub.connected.lock().unwrap() = true;
                        if hub.generation() == frame.generation {
                            hub.mark_ownership_synced(frame.generation);
                        }
                        if mode == TransportMode::Slowed {
                            good_frames += 1;
                            if good_frames >= RECOVER_FRAMES {
                                mode = TransportMode::Normal;
                                good_frames = 0;
                                eprintln!("[hid] recovered → {} fps", state_rate);
                            }
                        }
                    }
                    Err(e) => {
                        fail_frames += 1;
                        good_frames = 0;
                        if fail_frames >= RECONNECT_AFTER_FAILS {
                            let message = e.clone();
                            device = None;
                            fail_frames = 0;
                            fps_frames = 0;
                            fps_window = Instant::now();
                            *hub.fps.lock().unwrap() = 0.0;
                            mode = TransportMode::Connecting;
                            next_open = Instant::now() + Duration::from_millis(450);
                            *hub.error.lock().unwrap() = Some(format!("重连中：{e}"));
                            *hub.reconnects.lock().unwrap() += 1;
                            scheduler.reset_link();
                            hub.mark_ownership_problem(
                                current_gen,
                                true,
                                format!("设备重连中：{message}"),
                            );
                            eprintln!("[hid] frame rejected ×{RECONNECT_AFTER_FAILS}, reconnecting: {e}");
                        } else if mode == TransportMode::Normal {
                            mode = TransportMode::Slowed;
                            let slow = state_rate.min(SLOW_FPS);
                            *hub.error.lock().unwrap() = Some(format!("设备忙，降速中：{e}"));
                            eprintln!("[hid] frame rejected ({e}) → slowed to {slow} fps");
                        }
                    }
                }
                publish_transport(&hub, mode, hub.is_output_running(), device.is_some(), target, ack_ms, fail_frames, &scheduler);
            }
            SchedDecision::Wait(timeout) => {
                publish_transport(&hub, mode, true, true, target, ack_ms, fail_frames, &scheduler);
                scheduler.wait_for_change(timeout);
            }
            SchedDecision::Idle => {
                publish_transport(&hub, TransportMode::Idle, false, false, target, ack_ms, fail_frames, &scheduler);
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

pub fn spawn_engine(hub: Arc<Hub>, model: Model) {
    let scheduler = Arc::new(OutputScheduler::new(Duration::from_millis(OUTPUT_KEEPALIVE_MS)));
    {
        let writer_hub = hub.clone();
        let writer_sched = scheduler.clone();
        let _ = thread::Builder::new()
            .name("field75-output".into())
            .spawn(move || output_writer_loop(writer_hub, writer_sched));
    }
    // 渲染线程：只做预览渲染、屏幕采样与游戏叠层，然后把最新帧投递给输出调度器。
    thread::spawn(move || {
        let positions = model.led_positions();
        let start = Instant::now();
        let mut screen_cap: Option<crate::screen::ScreenCapturer> = None;
        let mut screen_cache: Option<([[u8; 3]; 88], Instant)> = None;
        let mut screen_error: Option<String> = None;
        let mut audio_fx = AudioFxState::default();

        loop {
            let loop_start = Instant::now();
            let ownership_gen = hub.generation();
            let state = hub.state();
            let mut audio = hub.audio.snapshot();
            if hub.demo_audio && !audio.active {
                audio = demo_audio_frame(start.elapsed().as_secs_f32());
            } else if !audio.active {
                audio = AudioFrame::default();
            }
            let sec = start.elapsed().as_secs_f32();

            // ---- 屏幕同步采样（最多 ~30fps，复用上次结果） ----
            let mut screen_colors: Option<[[u8; 3]; 88]> = None;
            if state.effect == EffectKind::Screen {
                if screen_cap.is_none() {
                    match crate::screen::ScreenCapturer::new() {
                        Ok(cap) => {
                            screen_cap = Some(cap);
                            screen_error = None;
                        }
                        Err(e) => {
                            if screen_error.as_deref() != Some(e.as_str()) {
                                eprintln!("[screen] {e}");
                            }
                            screen_error = Some(e);
                        }
                    }
                }
                if let Some(cap) = screen_cap.as_mut() {
                    let need = screen_cache
                        .as_ref()
                        .map(|(_, t)| t.elapsed() >= Duration::from_millis(33))
                        .unwrap_or(true);
                    if need {
                        match cap.sample(&positions, 0.35) {
                            Ok(cols) => {
                                screen_cache = Some((cols, Instant::now()));
                                screen_error = None;
                            }
                            Err(e) => {
                                if screen_error.as_deref() != Some(e.as_str()) {
                                    eprintln!("[screen] {e}");
                                }
                                screen_error = Some(e);
                            }
                        }
                    }
                    if let Some((cols, _)) = &screen_cache {
                        screen_colors = Some(*cols);
                    }
                }
            } else {
                screen_cap = None;
                screen_cache = None;
                screen_error = None;
            }
            *hub.screen_error.lock().unwrap() = screen_error.clone();

            // 只算效果本身的 RGB（不乘用户全局亮度）；全局亮度交给键盘官方 SetFunc。
            let mut leds = render_frame_state_full(
                &state,
                &audio,
                sec,
                &positions,
                screen_colors.as_ref(),
                &mut audio_fx,
            );

            // ---- 游戏事件叠层 ----
            let overlay = hub.overlay.lock().unwrap().clone();
            if let Some(ov) = overlay {
                let elapsed = ov.start.elapsed().as_secs_f32();
                if elapsed < ov.duration {
                    let t = (elapsed / ov.duration.max(0.05)).clamp(0.0, 1.0);
                    apply_overlay(&mut leds, &positions, ov.color, t);
                } else {
                    *hub.overlay.lock().unwrap() = None;
                }
            }

            // 旧 generation 的渲染结果不发布预览、不提交输出队列。
            if hub.generation() != ownership_gen {
                continue;
            }

            // 预览显示「键盘在该硬件亮度下预计会显示的颜色」，与发给键盘的全强度帧分开。
            let preview = simulate_hardware_brightness(&leds, state.brightness);
            {
                let mut frame = hub.frame.lock().unwrap();
                frame.leds = preview;
                frame.audio = audio;
            }

            if state.running {
                scheduler.submit(ownership_gen, leds, Instant::now());
            }

            let target = state.rate.clamp(20, 60);
            let idle_animated =
                effect_is_animated(&state) || hub.overlay.lock().unwrap().is_some();
            let effective = if state.running {
                target
            } else if idle_animated {
                target.min(20)
            } else {
                4
            };
            let frame_ms = (1000 / effective.max(1) as u64).max(16);
            if let Some(rest) = Duration::from_millis(frame_ms).checked_sub(loop_start.elapsed()) {
                thread::sleep(rest);
            }
        }
    });
}

fn open_device() -> Result<hidapi::HidDevice, String> {
    let api = hidapi::HidApi::new().map_err(|e| format!("HID 初始化失败：{e}"))?;
    let mut preferred = Vec::new();
    let mut others = Vec::new();
    for d in api.device_list() {
        if d.vendor_id() == 0x19f5 && d.product_id() == 0x6132 {
            if d.usage_page() == 1 && (d.usage() == 0 || d.usage() == 1) {
                preferred.push(d.path().to_owned());
            } else {
                others.push(d.path().to_owned());
            }
        }
    }
    if preferred.is_empty() && others.is_empty() {
        return Err("未找到 Field75 HE V2".into());
    }
    let mut last_err = String::from("打开键盘失败");
    for path in preferred.into_iter().chain(others) {
        match api.open_path(&path) {
            Ok(dev) => {
                let _ = dev.set_blocking_mode(false);
                return Ok(dev);
            }
            Err(e) => last_err = format!("打开键盘失败：{e}"),
        }
    }
    Err(last_err)
}

/// 把键盘回显的输入报文读掉，避免 IN 管道堆积后写超时（Node 版同样维护 inbox）。
fn drain_input(dev: &hidapi::HidDevice) {
    let mut buf = [0u8; 65];
    let mut guard = 0;
    while guard < 8 {
        match dev.read_timeout(&mut buf, 0) {
            Ok(n) if n > 0 => guard += 1,
            _ => break,
        }
    }
}

/// 安全写入测试：以满亮度连续写帧后退出（退出即关设备，键盘恢复原灯效）。
/// 环境变量：
///   FIELD75_HID_TEST_HEX=RRGGBB  改为整把常亮该颜色（不给则写默认渐变）
///   FIELD75_HID_TEST_SECS=秒数    持续写多久（默认 2 秒）
/// 用来单独验证 0xDD 帧格式 / 校验和是否被键盘接受。
pub fn probe_write() -> Result<(), String> {
    let dev = open_device()?;
    let model = Model::load();
    let positions = model.led_positions();
    let mut state = LightState::default();
    state.brightness = 100;
    let secs: u64 = std::env::var("FIELD75_HID_TEST_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    if let Ok(raw) = std::env::var("FIELD75_HID_TEST_HEX") {
        let h = raw.trim().trim_start_matches('#');
        if h.len() == 6 {
            let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
            state.effect = EffectKind::Solid;
            state.color = [byte(0), byte(2), byte(4)];
        }
        eprintln!("probe_write: solid #{h} for {secs}s (brightness 100)");
    } else {
        eprintln!("probe_write: default gradient for {secs}s (brightness 100)");
    }
    let frame = render_frame(&state, &AudioFrame::default(), 0.0, &positions);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        write_frame(&dev, &frame).map_err(|e| format!("{e}"))?;
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

/// 连续写帧的压力测试（`FIELD75_HID_BENCH=秒数`）：按正常路径「每块等回包」连发，
/// 打印平均帧耗时与等效 fps。
pub fn probe_bench(seconds: u64) -> Result<(), String> {
    let dev = open_device()?;
    let model = Model::load();
    let positions = model.led_positions();
    let mut state = LightState::default();
    state.brightness = 40;
    let start = Instant::now();
    let (mut ok, mut err) = (0u32, 0u32);
    let mut first_errors: Vec<String> = Vec::new();
    let mut i = 0u64;
    while start.elapsed() < Duration::from_secs(seconds) {
        state.angle = (i as f32 * 3.0) % 360.0;
        let frame = render_frame(&state, &AudioFrame::default(), i as f32 * 0.025, &positions);
        match write_frame(&dev, &frame) {
            Ok(()) => ok += 1,
            Err(e) => {
                err += 1;
                if first_errors.len() < 5 {
                    first_errors.push(e);
                }
            }
        }
        i += 1;
    }
    let elapsed = start.elapsed().as_secs_f32();
    println!(
        "bench ok={ok} err={err} elapsed={elapsed:.2}s avg_frame={:.1}ms fps={:.1} first={first_errors:?}",
        elapsed * 1000.0 / ok.max(1) as f32,
        ok as f32 / elapsed
    );
    Ok(())
}

/// 游戏事件叠层实测探针（`FIELD75_HID_OVERLAY_PROBE=1`，`FIELD75_HID_TEST_SECS` 可改循环次数）：
/// 用和应用完全相同的路径（默认渐变基础灯效 70% → render_frame_ext → apply_overlay → 0xDD），
/// 依次播放 6 个 VALORANT 事件的叠层，每个持续 1.8s、间隔 1.2s，一轮 18s，默认跑 2 轮（36s），
/// 打印每段的事件名/颜色和中心灯实际渲染色，供肉眼对照。
pub fn probe_overlay() -> Result<(), String> {
    let dev = open_device()?;
    let model = Model::load();
    let positions = model.led_positions();
    let state = LightState::default(); // 与应用默认一致：Gradient cyan→pink, brightness 70
    let events: [(&str, &str, [u8; 3]); 6] = [
        ("valorant_kill", "击杀", crate::games::color_for("valorant_kill")),
        ("valorant_damage", "受击", crate::games::color_for("valorant_damage")),
        ("valorant_skill", "技能", crate::games::color_for("valorant_skill")),
        ("valorant_win", "回合胜利", crate::games::color_for("valorant_win")),
        ("valorant_hp", "血量变化", crate::games::color_for("valorant_hp")),
        ("valorant_lose", "回合失败", crate::games::color_for("valorant_lose")),
    ];
    let rounds: u32 = std::env::var("FIELD75_HID_TEST_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let slot = 3.0f32; // 每个事件占 3s：叠层 1.8s + 1.2s 纯基础灯效
    // 静态模式：整段 3s 恒亮纯事件色（t=0，不淡出、无间隔），用来确认色相。
    let static_mode = std::env::var("FIELD75_OVERLAY_PROBE_STATIC").is_ok();
    let dur = if static_mode { slot } else { 1.8f32 };
    let total = slot * events.len() as f32 * rounds as f32;
    let center_led = positions
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.map(|(u, v)| (i, (u - 0.5).powi(2) + ((v - 0.5) * 0.5).powi(2))))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .map(|(i, _)| i)
        .unwrap_or(0);
    println!(
        "overlay probe: base=Gradient(70%) rounds={rounds} total={total:.0}s; center_led={center_led}"
    );
    let start = Instant::now();
    let mut cur: Option<(usize, f32)> = None;
    while start.elapsed().as_secs_f32() < total {
        let now = start.elapsed().as_secs_f32();
        let cycle = now % (slot * events.len() as f32);
        let idx = (cycle / slot) as usize;
        let local = cycle - idx as f32 * slot;
        let active = local < dur && idx < events.len();
        let (kind, label, color) = events[idx.min(events.len() - 1)];
        if active && cur.map(|(i, _)| i) != Some(idx) {
            cur = Some((idx, now));
            println!(
                "  t={now:5.2}s  overlay [{idx}] {kind} ({label}) color=#{:02X}{:02X}{:02X} dur={dur:.1}s",
                color[0], color[1], color[2]
            );
        }
        let mut leds = render_frame_ext(&state, &AudioFrame::default(), now, &positions, None);
        if active {
            let tt = if static_mode { 0.0 } else { (local / dur).clamp(0.0, 1.0) };
            apply_overlay(&mut leds, &positions, color, tt);
        }
        if active && local < 0.03 {
            println!(
                "     start frame: center_led rgb={:?} (base was {:?})",
                leds[center_led],
                render_frame_ext(&state, &AudioFrame::default(), now, &positions, None)[center_led]
            );
        }
        write_frame(&dev, &leds)?;
        let next = ((now * 60.0).floor() + 1.0) / 60.0;
        let wait = next - start.elapsed().as_secs_f32();
        if wait > 0.0 {
            thread::sleep(Duration::from_secs_f32(wait));
        }
    }
    println!("overlay probe done");
    Ok(())
}

/// 探针：对一帧的 5 个分块「发一包、等回包」，打印每个输入报文（ACK / 回显 / 其他）与耗时。
/// 用来确认官方网页驱动的「发一条命令等一条回复」规则在这把键盘的 0xDD 上是否成立。
pub fn probe_ack() -> Result<(), String> {
    let dev = open_device()?;
    let model = Model::load();
    let positions = model.led_positions();
    let mut state = LightState::default();
    state.brightness = 100;
    let frame = render_frame(&state, &AudioFrame::default(), 0.0, &positions);
    let mut rgb = Vec::new();
    for c in &frame {
        rgb.extend_from_slice(c);
    }
    if std::env::var("FIELD75_HID_BURST").is_ok() {
        println!("probe_ack[burst]: write 5 chunks back-to-back, then read replies for 600ms");
        for (i, chunk) in rgb.chunks(56).enumerate() {
            let buf = frame_packet(0xdd, i * 56, chunk);
            let t0 = Instant::now();
            dev.write(&buf).map_err(|e| format!("write: {e}"))?;
            println!("  write chunk {i} took {}ms", t0.elapsed().as_millis());
        }
        let t0 = Instant::now();
        let mut got = 0;
        let mut rbuf = [0u8; 65];
        while t0.elapsed() < Duration::from_millis(600) && got < 12 {
            if let Ok(n) = dev.read_timeout(&mut rbuf, 5) {
                if n > 0 {
                    println!(
                        "  reply at {}ms n={n} head={:02x} {:02x} addr={:02x} {:02x}",
                        t0.elapsed().as_millis(),
                        rbuf[0],
                        rbuf[1],
                        rbuf[6],
                        rbuf[7]
                    );
                    got += 1;
                }
            }
        }
        println!("  burst got {got} replies");
        return Ok(());
    }
    println!("probe_ack: send 5 chunks, wait up to 300ms for reply after each");
    for (i, chunk) in rgb.chunks(56).enumerate() {
        let buf = frame_packet(0xdd, i * 56, chunk);
        let t0 = Instant::now();
        dev.write(&buf).map_err(|e| format!("write: {e}"))?;
        let write_ms = t0.elapsed().as_millis();
        let mut rbuf = [0u8; 65];
        let mut replies = 0;
        let mut first_at: Option<Duration> = None;
        while t0.elapsed() < Duration::from_millis(300) {
            match dev.read_timeout(&mut rbuf, 2) {
                Ok(n) if n > 0 => {
                    let hex: String = rbuf[..n.min(12)]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    println!(
                        "  chunk {i} reply n={n} [{hex}] write={write_ms}ms total={}ms",
                        t0.elapsed().as_millis()
                    );
                    replies += 1;
                    if first_at.is_none() {
                        first_at = Some(t0.elapsed());
                    }
                }
                _ => {}
            }
            if replies > 0 && t0.elapsed() >= first_at.unwrap() + Duration::from_millis(20) {
                break;
            }
        }
        if replies == 0 {
            println!("  chunk {i} NO REPLY within 300ms");
        }
    }
    Ok(())
}

/// 等回包的默认超时。键盘空闲时 1–4 ms 回包，忙/省电状态实测会到 70–90 ms，
/// 所以默认给 150 ms；`write_frame` 还会按实测回包耗时自适应收紧/放宽。
const ACK_TIMEOUT_MS: u64 = 150;

fn ack_timeout() -> Duration {
    Duration::from_millis(
        std::env::var("FIELD75_ACK_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(ACK_TIMEOUT_MS),
    )
}

/// 0xDD RAM 帧：每条报文 65 字节（report id 0），地址按 56 字节分块。
/// 与官方网页驱动的命令队列规则一致：一条命令发出去后等设备的回包（0xAA + 同 cmd），收到才发下一块。
/// 单块超时会重发一次（重写同一块是幂等的），两次都失败才向上报错交给传输状态机。
/// 把上层 RGB 灯珠数组打包成 0xDD 帧载荷。
/// 每灯三字节就是 **R,G,B**（与早先 `FIELD75_HID_TEST_HEX=FF0000/00FF00/0000FF` 实测
/// 「红→绿→蓝」一致；曾怀疑过 BGR，实测是误判，不要交换通道）。
fn pack_led_bytes(leds: &[[u8; 3]; 88]) -> Vec<u8> {
    let mut out = Vec::with_capacity(leds.len() * 3);
    for c in leds {
        out.extend_from_slice(c);
    }
    out
}

fn write_frame(dev: &hidapi::HidDevice, leds: &[[u8; 3]; 88]) -> Result<(), String> {
    let rgb = pack_led_bytes(leds);
    let mut timeout = ack_timeout();
    for (i, chunk) in rgb.chunks(56).enumerate() {
        let buf = frame_packet(0xdd, i * 56, chunk);
        let mut last_err = String::new();
        let mut done = false;
        for _attempt in 0..2 {
            let t_chunk = Instant::now();
            // 清掉上一块可能残留的报文，避免把迟到的旧回包当成这一块的 ACK。
            drain_input(dev);
            if let Err(e) = dev.write(&buf) {
                last_err = format!("写第 {i} 块失败：{e}");
                continue;
            }
            match wait_ack(dev, 0xdd, timeout) {
                Ok(()) => {
                    done = true;
                    // 自适应超时：快设备收紧到 80 ms，慢设备放宽到实测的 3 倍（上限 400 ms）。
                    let took = t_chunk.elapsed();
                    if took < Duration::from_millis(25) {
                        timeout = Duration::from_millis(80);
                    } else if took * 2 > timeout {
                        timeout = (took * 3).min(Duration::from_millis(400));
                    }
                    break;
                }
                Err(e) => last_err = format!("第 {i} 块（addr {}）{e}", i * 56),
            }
        }
        if !done {
            return Err(last_err);
        }
    }
    Ok(())
}

/// 等设备对刚才那条命令的回包：首字节 0xAA、第二字节与命令号相同。
/// 期间读到的 0x55 回显或其它报文都跳过；超时返回错误。
fn wait_ack(dev: &hidapi::HidDevice, cmd: u8, timeout: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    let mut buf = [0u8; 65];
    loop {
        match dev.read_timeout(&mut buf, 1) {
            Ok(n) if n >= 2 && buf[0] == 0xAA && buf[1] == cmd => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("等待回包时读设备失败：{e}")),
        }
        if t0.elapsed() >= timeout {
            return Err(format!("等待回包超时（{} ms）", timeout.as_millis()));
        }
    }
}

/// 构造一条 65 字节报文（首字节是 report id 0）。
fn frame_packet(cmd: u8, addr: usize, chunk: &[u8]) -> [u8; 65] {
    let mut buf = [0u8; 65];
    buf[1] = 0x55;
    buf[2] = cmd;
    buf[5] = chunk.len() as u8;
    buf[6] = (addr & 0xff) as u8;
    buf[7] = ((addr >> 8) & 0xff) as u8;
    buf[9..9 + chunk.len()].copy_from_slice(chunk);
    // 校验和（与网页版 checksum 一致）：len + addr 低/高字节 + buf[7] + 全部 payload 之和取低 8 位，
    // 落在 report 偏移 3（带 report id 前缀后是 buf[4]）。缺了这个设备会直接忽略整帧。
    let mut sum = chunk.len() as u32 + buf[6] as u32 + buf[7] as u32 + buf[8] as u32;
    for b in chunk {
        sum += *b as u32;
    }
    buf[4] = (sum & 0xff) as u8;
    buf
}

// ---------------------------------------------------------------------------
// 官方硬件全局亮度：SetFunc / GetFunc
// ---------------------------------------------------------------------------
//
// 官方 EG SDK `setLightState(currentMode, Main, {brightness})` 把主灯状态
// `[mode, brightness, speed, direction, isRGB, colorIndex, R, G, B]` 写到
// `SetFunc (0x06)`，地址 = currentMode × 64 + 8 + 1。亮度只占一个字节 0–100。
// 本轮真机确认：这个字节控制键盘对实时 RAM 帧（0xDD）也生效的全局亮度；
// 它不同于旧版应用只把 PC 侧 RGB 乘百分比。只写这一个字节，不动模式 / 颜色 /
// 其它功能字节；交还键盘时恢复进入输出前的原字节。
const EG_GET_BASE: u8 = 0x04;
const EG_GET_FUNC: u8 = 0x05;
const EG_SET_FUNC: u8 = 0x06;
const EG_FUNC_MODE_STRIDE: usize = 64;
const EG_MAIN_LIGHT_STATE_OFFSET: usize = 8;
const EG_MAIN_BRIGHTNESS_INDEX: usize = EG_MAIN_LIGHT_STATE_OFFSET + 1;
const EG_MODE_COUNT: u8 = 3;

/// 2026-12-26 V112 真机测得：官方全局亮度字节 → 0xDD 输出在线性衰减表里的分子。
///
/// 逐点写 SetFunc，再把已知 `0xDD` 帧用 0xDE 回读；每个采样点全部通道都满足
/// `回读 = floor(输入 × gain / 256)`。这里只用于 UI 预览模拟真实输出，
/// 设备端真正调光仍由键盘固件执行；不把此表当作色彩 / 光学标定。
const HARDWARE_BRIGHTNESS_ANCHORS: [(u8, u16); 26] = [
    (0, 0),
    (1, 23),
    (2, 24),
    (3, 25),
    (5, 27),
    (8, 30),
    (10, 32),
    (12, 34),
    (15, 38),
    (20, 46),
    (25, 56),
    (30, 66),
    (35, 76),
    (40, 86),
    (45, 97),
    (50, 110),
    (55, 122),
    (60, 135),
    (65, 150),
    (70, 165),
    (75, 180),
    (80, 195),
    (85, 210),
    (90, 228),
    (95, 246),
    (100, 256),
];

/// 预览用：估算给定官方全局亮度对应的机内输出增益（/256）。
/// 实测点直接返回；未测的整数百分比在相邻两个实测点之间线性插值。
pub fn hardware_brightness_gain(brightness: u8) -> u16 {
    let b = brightness.min(100);
    let last = HARDWARE_BRIGHTNESS_ANCHORS.len() - 1;
    if b <= HARDWARE_BRIGHTNESS_ANCHORS[0].0 {
        return HARDWARE_BRIGHTNESS_ANCHORS[0].1;
    }
    for pair in HARDWARE_BRIGHTNESS_ANCHORS.windows(2) {
        let (lo_b, lo_g) = pair[0];
        let (hi_b, hi_g) = pair[1];
        if b == hi_b {
            return hi_g;
        }
        if b < hi_b {
            let t = (b - lo_b) as f32 / (hi_b - lo_b) as f32;
            return (lo_g as f32 + (hi_g as f32 - lo_g as f32) * t).round() as u16;
        }
    }
    HARDWARE_BRIGHTNESS_ANCHORS[last].1
}

/// 预览用：模拟当前键盘在该全局亮度下对一帧全强度颜色的回读结果。
/// 不是软件调光：真正发往键盘的帧保持全强度，0xDD 与 SetFunc 分工与官方亮度语义一致。
pub fn simulate_hardware_brightness(
    full_frame: &[[u8; 3]; 88],
    brightness: u8,
) -> [[u8; 3]; 88] {
    let gain = hardware_brightness_gain(brightness);
    if gain >= 256 {
        return *full_frame;
    }
    let mut preview = [[0u8; 3]; 88];
    for (dst, src) in preview.iter_mut().zip(full_frame) {
        for c in 0..3 {
            dst[c] = ((src[c] as u16 * gain) / 256) as u8;
        }
    }
    preview
}

fn parse_eg_payload<'a>(
    reply: &'a [u8],
    cmd: u8,
    addr: usize,
    len: usize,
) -> Result<&'a [u8], String> {
    if reply.len() < 64 {
        return Err(format!("EG 回包长度不足：{} B", reply.len()));
    }
    if reply[0] != 0xaa {
        return Err(format!("设备拒绝 cmd=0x{cmd:02x}：flag=0x{:02x}", reply[0]));
    }
    if reply[1] != cmd {
        return Err(format!("回包命令号不符：期望 0x{cmd:02x}，收到 0x{:02x}", reply[1]));
    }
    let got_len = reply[4] as usize;
    let got_addr = reply[5] as usize | ((reply[6] as usize) << 8);
    if got_len != len || got_addr != addr {
        return Err(format!(
            "EG 回包头不符：期望 addr={addr} len={len}，收到 addr={got_addr} len={got_len}"
        ));
    }
    let expected_cs = reply[4..64]
        .iter()
        .fold(0u8, |sum, b| sum.wrapping_add(*b));
    if expected_cs != reply[3] {
        return Err(format!(
            "EG 回包校验和不符：header=0x{:02x}，计算=0x{expected_cs:02x}",
            reply[3]
        ));
    }
    Ok(&reply[8..8 + len])
}

fn read_eg_payload(
    dev: &hidapi::HidDevice,
    cmd: u8,
    addr: usize,
    len: usize,
) -> Result<Vec<u8>, String> {
    let zeros = [0u8; 56];
    if len > zeros.len() {
        return Err(format!("EG 查询长度 {len} 超过单包上限"));
    }
    let request = frame_packet(cmd, addr, &zeros[..len]);
    let timeout = ack_timeout().max(Duration::from_millis(300));
    let started = Instant::now();
    drain_input(dev);
    dev.write(&request)
        .map_err(|e| format!("发送 EG 查询 cmd=0x{cmd:02x} addr={addr} 失败：{e}"))?;
    let mut reply = [0u8; 65];
    loop {
        match dev.read_timeout(&mut reply, 1) {
            Ok(n) if n >= 8 && reply[0] == 0xaa && reply[1] == cmd => {
                return parse_eg_payload(&reply[..n], cmd, addr, len).map(|p| p.to_vec());
            }
            Ok(_) => {}
            Err(e) => return Err(format!("读取 EG 查询回包失败：{e}")),
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "等待 EG 查询回包超时（cmd=0x{cmd:02x} addr={addr}）"
            ));
        }
    }
}

/// 读 `GetBase (0x04)` 的当前工作模式（0..2）。V2 的 baseInfoOffset=0，即载荷首字节。
pub fn read_active_light_mode(dev: &hidapi::HidDevice) -> Result<u8, String> {
    let payload = read_eg_payload(dev, EG_GET_BASE, 0, 16)?;
    let mode = *payload
        .first()
        .ok_or_else(|| "GetBase 回包为空".to_string())?;
    if mode >= EG_MODE_COUNT {
        return Err(format!("GetBase 返回未知灯光模式：{mode}"));
    }
    Ok(mode)
}

/// 读官方 `GetFunc (0x05)` 在主灯状态中的亮度字节（mode × 64 + 9）。
/// 只读取主灯三元组中的 brightness；返回 0..100。
pub fn read_hardware_brightness(dev: &hidapi::HidDevice, mode: u8) -> Result<u8, String> {
    if mode >= EG_MODE_COUNT {
        return Err(format!("无效灯光模式：{mode}"));
    }
    let addr = mode as usize * EG_FUNC_MODE_STRIDE;
    let payload = read_eg_payload(dev, EG_GET_FUNC, addr, 54)?;
    let brightness = *payload
        .get(EG_MAIN_BRIGHTNESS_INDEX)
        .ok_or_else(|| "GetFunc 回包不含主灯亮度字段".to_string())?;
    if brightness > 100 {
        return Err(format!("GetFunc 返回异常亮度：{brightness}"));
    }
    Ok(brightness)
}

/// 只写官方主灯状态的 brightness 字节（`SetFunc 0x06`，mode × 64 + 9）。
/// 不修改同块里的模式 / 速度 / 方向 / 颜色 / RGB 等其它字节。
pub fn write_hardware_brightness(
    dev: &hidapi::HidDevice,
    mode: u8,
    brightness: u8,
) -> Result<(), String> {
    if mode >= EG_MODE_COUNT {
        return Err(format!("无效灯光模式：{mode}"));
    }
    let level = brightness.min(100);
    let addr = mode as usize * EG_FUNC_MODE_STRIDE + EG_MAIN_BRIGHTNESS_INDEX;
    let packet = frame_packet(EG_SET_FUNC, addr, &[level]);
    let timeout = ack_timeout().max(Duration::from_millis(300));
    let mut last_err = String::new();
    for _attempt in 0..2 {
        drain_input(dev);
        if let Err(e) = dev.write(&packet) {
            last_err = format!("发送官方亮度设置失败：{e}");
            continue;
        }
        match wait_ack(dev, EG_SET_FUNC, timeout) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = format!("官方亮度设置未确认：{e}"),
        }
    }
    Err(last_err)
}

/// EG `LedSyncUpload (0xDE)`：读回键盘当前的输出颜色。
///
/// 官方 SDK 的 `getKeysLight` 按「91 个逻辑灯位 × RGB」回读，共 273 字节，仍按
/// 56 字节一块读。它与应用写实时帧的 `0xDD` 是相反方向；回读中的应用帧前 264 字节
/// 对应 88 个槽位，最后 9 字节是应用不管理的 3 个逻辑位。
///
/// 注意：2026-12-26 在 V112 真机测得回读的是**机内处理后的显示输出**，不是 `0xDD`
/// 的输入原值。逐通道精确为 `floor(输入 × G(全局亮度) / 256)`：初始实际亮度约40档时
/// G=86，官方亮度100时 G=256（回读可达255）；所以不要用 `回读 == 发送` 判故障
/// （`0xDD` 仍按写入 ACK 判断送达）。`G` 的实测表见上方 `HARDWARE_BRIGHTNESS_ANCHORS`。
const LED_SYNC_UPLOAD: u8 = 0xde;
const COLOR_READBACK_LAMPS: usize = 91;
const COLOR_READBACK_LEN: usize = COLOR_READBACK_LAMPS * 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorReadback {
    /// `0xDE` 的原始 273 字节（小端性无意义，顺序就是灯 RGB、灯 RGB…）。
    pub raw: [u8; COLOR_READBACK_LEN],
}

impl ColorReadback {
    /// 应用 `0xDD` 帧的 88 个槽位所见颜色（包含空槽 / 无灯键占用的槽）。
    pub fn frame_colors(&self) -> [[u8; 3]; 88] {
        let mut out = [[0u8; 3]; 88];
        for (i, rgb) in out.iter_mut().enumerate() {
            rgb.copy_from_slice(&self.raw[i * 3..i * 3 + 3]);
        }
        out
    }

    /// 官方回读长度中多出应用 0xDD 帧的 3 个逻辑位（当前机实测为全零）。
    pub fn tail_colors(&self) -> [[u8; 3]; 3] {
        let mut out = [[0u8; 3]; 3];
        for (i, rgb) in out.iter_mut().enumerate() {
            let at = (88 + i) * 3;
            rgb.copy_from_slice(&self.raw[at..at + 3]);
        }
        out
    }

    pub fn hex(&self) -> String {
        self.raw.iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn parse_color_readback_reply(
    reply: &[u8],
    addr: usize,
    len: usize,
) -> Result<[u8; 56], String> {
    if reply.len() < 64 {
        return Err(format!("回包长度不足：{} B", reply.len()));
    }
    if reply[0] != 0xaa {
        return Err(format!("设备未接受颜色回读：flag=0x{:02x}", reply[0]));
    }
    if reply[1] != LED_SYNC_UPLOAD {
        return Err(format!("回包命令号不符：0x{:02x}", reply[1]));
    }
    let got_len = reply[4] as usize;
    let got_addr = reply[5] as usize | ((reply[6] as usize) << 8);
    if got_len != len || got_addr != addr {
        return Err(format!(
            "回包头不符：期望 addr={addr} len={len}，收到 addr={got_addr} len={got_len}"
        ));
    }
    let expected_cs = reply[4..64]
        .iter()
        .fold(0u8, |sum, b| sum.wrapping_add(*b));
    if expected_cs != reply[3] {
        return Err(format!(
            "回包校验和不符：header=0x{:02x}，计算=0x{expected_cs:02x}",
            reply[3]
        ));
    }
    let mut data = [0u8; 56];
    data[..len].copy_from_slice(&reply[8..8 + len]);
    Ok(data)
}

fn read_color_reply(
    dev: &hidapi::HidDevice,
    addr: usize,
    len: usize,
) -> Result<Vec<u8>, String> {
    let zeros = [0u8; 56];
    let request = frame_packet(LED_SYNC_UPLOAD, addr, &zeros[..len]);
    // 空闲时一页通常 1–10 ms；忙/省电时可能到几十 ms。回读比写入的单块 ACK 更需要耐心。
    let timeout = ack_timeout().max(Duration::from_millis(300));
    let started = Instant::now();
    let mut reply = [0u8; 65];
    dev.write(&request)
        .map_err(|e| format!("发送颜色回读请求（addr={addr}）失败：{e}"))?;
    loop {
        match dev.read_timeout(&mut reply, 1) {
            Ok(n) if n >= 8 && reply[0] == 0xaa && reply[1] == LED_SYNC_UPLOAD => {
                // 只接受地址 / 长度都与本请求吻合的回包，避免把上一块的迟到包当本块。
                let got_len = reply[4] as usize;
                let got_addr = reply[5] as usize | ((reply[6] as usize) << 8);
                if got_len == len && got_addr == addr {
                    return parse_color_readback_reply(&reply[..n], addr, len).map(|b| b[..len].to_vec());
                }
            }
            Ok(_) => {}
            Err(e) => return Err(format!("读取颜色回包失败（addr={addr}）：{e}")),
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "等待颜色回包超时（addr={addr}，{} ms）",
                timeout.as_millis()
            ));
        }
    }
}

/// 读一次完整的 `0xDE` 颜色快照（273 B，只发五个回读请求）。
///
/// `0xDE` 是机内另一路输出缓冲，不是 `0xDD` 的 ACK。刚发完 `0xDD` 时缓存可能还没
/// 完全更新；需要一致快照时用 [`read_color_frame_stable`]。
pub fn read_color_frame(dev: &hidapi::HidDevice) -> Result<ColorReadback, String> {
    let mut raw = [0u8; COLOR_READBACK_LEN];
    for off in (0..COLOR_READBACK_LEN).step_by(56) {
        let len = 56.min(COLOR_READBACK_LEN - off);
        let mut last_err = String::new();
        let mut done = false;
        for _attempt in 0..2 {
            drain_input(dev);
            match read_color_reply(dev, off, len) {
                Ok(chunk) => {
                    raw[off..off + len].copy_from_slice(&chunk);
                    done = true;
                    break;
                }
                Err(e) => last_err = e,
            }
        }
        if !done {
            return Err(last_err);
        }
    }
    Ok(ColorReadback { raw })
}

/// 连续两次整帧读取相同才算稳定；适合静态帧 / `0xDD` 测试帧的验收。
/// 动画输出每帧都变时不会判定稳定，调用方超时后可拿最后一次快照（可能跨块不是同一时刻）。
pub fn read_color_frame_stable(
    dev: &hidapi::HidDevice,
    max_wait: Duration,
) -> Result<(ColorReadback, usize, bool), String> {
    let started = Instant::now();
    let mut prev = read_color_frame(dev)?;
    let mut passes = 1usize;
    loop {
        let next = read_color_frame(dev)?;
        passes += 1;
        if next.raw == prev.raw {
            return Ok((next, passes, true));
        }
        prev = next;
        if started.elapsed() >= max_wait {
            return Ok((prev, passes, false));
        }
        thread::sleep(Duration::from_millis(6));
    }
}

/// 在固定 0xDD 测试帧上推断实测线性系数 `floor(输入 * numerator / 256)`。
/// 仅用于诊断；真实系数随键盘当前亮度档可能变化，不是跨固件常量。
fn infer_readback_gain(
    sent: &[[u8; 3]; 88],
    got: &[[u8; 3]; 88],
) -> (u16, usize) {
    let mut best = (0u16, usize::MAX);
    for numerator in 0..=256u16 {
        let mismatches = sent
            .iter()
            .zip(got)
            .flat_map(|(s, g)| (0..3).map(move |c| (s[c], g[c])))
            .filter(|(s, g)| ((*s as u16 * numerator) / 256) as u8 != *g)
            .count();
        if mismatches < best.1 {
            best = (numerator, mismatches);
        }
    }
    best
}

fn readback_test_pattern() -> [[u8; 3]; 88] {
    let mut out = [[0u8; 3]; 88];
    for (i, rgb) in out.iter_mut().enumerate() {
        rgb[0] = ((i * 7 + 11) & 0xff) as u8;
        rgb[1] = ((i * 13 + 37) & 0xff) as u8;
        rgb[2] = ((i * 29 + 71) & 0xff) as u8;
    }
    out
}

/// `FIELD75_HID_READBACK=1` 或 `test`：真机颜色回读诊断。
///
/// - `1` / `live`：只发 0xDE 回读，不写灯（当前显示可能是固件动画，快照随时刻变化）；
/// - `test`：`FIELD75_HID_READBACK=test` 或设置 `FIELD75_HID_READBACK_TEST=1` 时，
///   先发一帧临时 0xDD RAM 测试图案，再回读对照并推断实测线性系数。
pub fn probe_readback(test: bool) -> Result<(), String> {
    let dev = open_device()?;
    if test {
        let sent = readback_test_pattern();
        let t0 = Instant::now();
        write_frame(&dev, &sent)?;
        let write_ms = t0.elapsed().as_millis();
        // 等机内输出缓存追上最后一块 0xDD；再以「连续两次相同」验收。
        thread::sleep(Duration::from_millis(30));
        let (back, passes, stable) =
            read_color_frame_stable(&dev, Duration::from_millis(700))?;
        let got = back.frame_colors();
        let (numerator, mismatches) = infer_readback_gain(&sent, &got);
        let same = sent == got;
        println!(
            "readback[test]: 已写一帧 0xDD RAM 测试帧（264 B，{write_ms} ms），未写 Flash"
        );
        println!(
            "readback[test]: 稳定={stable} · 连续比对 {passes} 次；回读 {} B；帧外 3 槽={:02x?}",
            back.raw.len(),
            back.tail_colors()
        );
        println!(
            "readback[test]: 与发送原值相同={same}；实测线性模型 floor(发送 × {numerator}/256)，264 个通道不匹配 {mismatches} 个"
        );
        println!("readback[test]: 槽位对照（发送 -> 回读）");
        for i in 0..8 {
            println!("  #{i:02} {:?} -> {:?}", sent[i], got[i]);
        }
        println!("  #83 {:?} -> {:?}", sent[83], got[83]);
        println!("  #84 {:?} -> {:?}（应用帧 84–87 为最后四槽）", sent[84], got[84]);
        println!("readback[test]: raw={}", back.hex());
        if !stable {
            return Err("回读在 700 ms 内未稳定（静态测试帧本应两次一致）".into());
        }
        if mismatches != 0 {
            println!("readback[test]: 注意：实测增益模型未完全吻合；原始值仍如实返回，可能亮度档 / 固件行为已变");
        }
    } else {
        let t0 = Instant::now();
        let back = read_color_frame(&dev)?;
        let colors = back.frame_colors();
        let nonzero = colors.iter().filter(|c| **c != [0, 0, 0]).count();
        let max = colors.iter().flatten().copied().max().unwrap_or(0);
        println!(
            "readback[live]: 只发 0xDE 回读（{} ms），未写灯；{} B = {} 个逻辑灯位",
            t0.elapsed().as_millis(),
            back.raw.len(),
            COLOR_READBACK_LAMPS
        );
        println!(
            "readback[live]: 88 槽非黑 {nonzero}/88，单通道最大 {max}；帧外 3 槽={:02x?}",
            back.tail_colors()
        );
        println!("readback[live]: 前 16 槽 {:?}", &colors[..16]);
        println!("readback[live]: raw={}", back.hex());
    }
    Ok(())
}

/// `FIELD75_HID_BRIGHTNESS=read`：只读当前工作模式与官方全局亮度字节，不写任何东西。
pub fn probe_brightness_state() -> Result<(), String> {
    let dev = open_device()?;
    let mode = read_active_light_mode(&dev)?;
    let brightness = read_hardware_brightness(&dev, mode)?;
    println!(
        "brightness[read]: 当前工作模式={mode}，官方全局亮度={brightness}（0–100，GetBase 0x04 + GetFunc 0x05）"
    );
    Ok(())
}

/// 硬件亮度 × 实时帧 × 真机回读联动验收。
///
/// 对每个取样亮度：只写 SetFunc 的 brightness 字节 → 读回确认 → 发全强度 0xDD 测试帧
/// → 0xDE 回读 → 与 `simulate_hardware_brightness` 的结果逐通道比对。最后无论成功失败
/// 都尝试恢复进入前的官方亮度并再次 GetFunc 验证。只改 brightness 字节，不写其它配置。
pub fn probe_hardware_brightness(one_level: Option<u8>) -> Result<(), String> {
    let dev = open_device()?;
    let mode = read_active_light_mode(&dev)?;
    let original = read_hardware_brightness(&dev, mode)?;
    let levels: Vec<u8> = match one_level {
        Some(v) if v <= 100 => vec![v],
        Some(v) => return Err(format!("亮度必须为 0–100，收到 {v}")),
        None => vec![0, 10, 25, 40, 50, 70, 100],
    };
    println!(
        "brightness[probe]: mode={mode} 进入前官方亮度={original}；将验证 {levels:?}，结束后恢复"
    );
    let sent = readback_test_pattern();
    let result = (|| -> Result<(), String> {
        for &level in &levels {
            write_hardware_brightness(&dev, mode, level)?;
            thread::sleep(Duration::from_millis(40));
            let stored = read_hardware_brightness(&dev, mode)?;
            if stored != level {
                return Err(format!(
                    "SetFunc 后 GetFunc 亮度不符：写 {level} 读 {stored}"
                ));
            }
            // 写全强度基准帧（不预先把 level 乘进 RGB）；硬件负责全局亮度。
            write_frame(&dev, &sent)?;
            thread::sleep(Duration::from_millis(35));
            let (back, passes, stable) =
                read_color_frame_stable(&dev, Duration::from_millis(700))?;
            let got = back.frame_colors();
            let expected = simulate_hardware_brightness(&sent, level);
            let mismatches = got
                .iter()
                .zip(expected.iter())
                .flat_map(|(g, e)| g.iter().zip(e.iter()))
                .filter(|(g, e)| g != e)
                .count();
            let max = got.iter().flatten().copied().max().unwrap_or(0);
            println!(
                "brightness[probe]: SetFunc={level:>3} → GetFunc={stored:>3} · 预测增益={:>3}/256 · 回读最大={max:>3} · 264 通道不匹配={mismatches} · 稳定={stable}({passes} 次)",
                hardware_brightness_gain(level)
            );
            if !stable {
                return Err(format!("亮度 {level} 的回读未在 700 ms 内稳定"));
            }
            if mismatches != 0 {
                return Err(format!(
                    "亮度 {level} 下回读与硬件亮度预览模型有 {mismatches} 个通道不符"
                ));
            }
        }
        Ok(())
    })();

    // 关键收尾：无论测试中哪一步失败都尝试还原进入前的亮度。
    let restored = write_hardware_brightness(&dev, mode, original)
        .and_then(|_| {
            thread::sleep(Duration::from_millis(40));
            read_hardware_brightness(&dev, mode)
        })
        .and_then(|got| {
            if got == original {
                Ok(got)
            } else {
                Err(format!("恢复后亮度读回 {got}，原值 {original}"))
            }
        });
    match restored {
        Ok(v) => println!("brightness[probe]: 已恢复并确认官方亮度={v}（mode {mode}）"),
        Err(e) => {
            eprintln!("brightness[probe]: 恢复失败：{e}");
            if result.is_ok() {
                return Err(format!("亮度恢复失败：{e}"));
            }
        }
    }
    result
}

/// 无界面运行时联调：启动与 GUI 相同的渲染 / 调度 / HID writer 线程，自动开始输出，
/// 先以默认 70% 输出，再改到 33%，最后交还；外部 GetFunc 核对硬件亮度确实跟着变、
/// 并在交还后恢复进入前值。仅由 `FIELD75_HID_RUNTIME_PROBE=1` 显式触发。
pub fn probe_runtime_brightness_integration() -> Result<(), String> {
    let (before_mode, before_brightness) = {
        let dev = open_device()?;
        let mode = read_active_light_mode(&dev)?;
        let level = read_hardware_brightness(&dev, mode)?;
        (mode, level)
    };
    println!(
        "runtime[brightness]: 进入前 mode={before_mode} brightness={before_brightness}"
    );
    let hub = Hub::new(true); // 合成音频，不打开麦克风 / 系统声音
    {
        let mut st = hub.state.lock().unwrap();
        st.effect = EffectKind::Solid;
        st.color = [0x3a, 0x7b, 0xd5];
        st.brightness = 70;
    }
    spawn_engine(hub.clone(), Model::load());
    hub.set_output_running(true);
    let wait_for_frames = |at_least: u64, max_ms: u64| -> bool {
        let end = Instant::now() + Duration::from_millis(max_ms);
        while Instant::now() < end {
            if *hub.frames.lock().unwrap() >= at_least {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    };
    let started = wait_for_frames(3, 5000);
    if !started {
        hub.set_output_running(false);
        return Err(format!(
            "writer 未在 5 秒内开始实时输出：{:?}",
            *hub.error.lock().unwrap()
        ));
    }
    thread::sleep(Duration::from_millis(180));
    hub.state.lock().unwrap().brightness = 33;
    let frames_before = *hub.frames.lock().unwrap();
    let _ = wait_for_frames(frames_before + 4, 2000);
    thread::sleep(Duration::from_millis(120));
    println!(
        "runtime[brightness]: 70% → 33% 状态已提交，frames={}，正在交还…",
        *hub.frames.lock().unwrap()
    );
    hub.set_output_running(false);
    // writer 交还会先写回原亮度再关设备；留时间走完整个状态机。
    thread::sleep(Duration::from_millis(350));
    let (after_mode, after_brightness) = {
        let dev = open_device()?;
        let mode = read_active_light_mode(&dev)?;
        let level = read_hardware_brightness(&dev, mode)?;
        (mode, level)
    };
    println!(
        "runtime[brightness]: 交还后 mode={after_mode} brightness={after_brightness}（进入前 {before_mode}/{before_brightness}）"
    );
    if after_mode != before_mode || after_brightness != before_brightness {
        return Err(format!(
            "运行时交还未恢复原亮度：前 {before_mode}/{before_brightness}，后 {after_mode}/{after_brightness}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_packet_matches_node_checksum() {
        // 网页版 checksum(buf, len) = len + buf[5] + buf[6] + buf[7] + sum(buf[8..8+len])
        let zero = [0u8; 56];
        let p = frame_packet(0xdd, 0, &zero);
        assert_eq!(p[1], 0x55);
        assert_eq!(p[2], 0xdd);
        assert_eq!(p[4], 56);
        assert_eq!(p[5], 56);
        assert_eq!(p[6], 0);
        assert_eq!(p[7], 0);

        // 第二包 addr = 224 (0xE0)，payload 40 个 0x11：40 + 224 + 40*17 = 40 + 224 + 680 = 944 = 0x3B0 → 0xB0
        let payload = [0x11u8; 40];
        let q = frame_packet(0xdd, 224, &payload);
        assert_eq!(q[5], 40);
        assert_eq!(q[6], 0xe0);
        assert_eq!(q[7], 0x00);
        assert_eq!(q[4], ((40u32 + 224 + 40 * 17) & 0xff) as u8);
        assert_eq!(&q[9..49], &payload[..]);
    }

    #[test]
    fn led_bytes_are_packed_rgb() {
        // 帧载荷每灯三字节保持 R,G,B（与 HID 纯色实测一致）。
        let mut leds = [[0u8; 3]; 88];
        leds[0] = [255, 210, 60]; // #FFD23C 金
        leds[1] = [255, 60, 60]; // #FF3C3C 红
        let b = pack_led_bytes(&leds);
        assert_eq!(&b[0..6], &[255, 210, 60, 255, 60, 60]);
    }

    #[test]
    fn readback_reply_validates_header_and_checksum() {
        let mut reply = [0u8; 65];
        reply[0] = 0xaa;
        reply[1] = 0xde;
        reply[4] = 56;
        reply[5] = 56; // addr = 56，第二块
        for (i, b) in reply[8..64].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(3).wrapping_add(7);
        }
        let cs = reply[4..64].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        reply[3] = cs;
        let payload = parse_color_readback_reply(&reply, 56, 56).unwrap();
        assert_eq!(&payload[..], &reply[8..64]);

        let mut bad_cs = reply;
        bad_cs[3] = bad_cs[3].wrapping_add(1);
        assert!(parse_color_readback_reply(&bad_cs, 56, 56).is_err());
        assert!(parse_color_readback_reply(&reply, 0, 56).is_err());
        assert!(parse_color_readback_reply(&reply, 56, 49).is_err());
        assert!(parse_color_readback_reply(&reply[..63], 56, 56).is_err());
    }

    #[test]
    fn readback_splits_88_app_slots_and_three_logical_tail_slots() {
        let mut raw = [0u8; COLOR_READBACK_LEN];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = (i * 5 + 3) as u8;
        }
        let back = ColorReadback { raw };
        let frame = back.frame_colors();
        let tail = back.tail_colors();
        assert_eq!(frame.len(), 88);
        assert_eq!(frame[0], [3, 8, 13]);
        assert_eq!(frame[87], [raw[261], raw[262], raw[263]]);
        assert_eq!(tail[0], [raw[264], raw[265], raw[266]]);
        assert_eq!(tail[2], [raw[270], raw[271], raw[272]]);
        assert_eq!(back.hex().len(), COLOR_READBACK_LEN * 2);
    }

    #[test]
    fn readback_upload_request_is_bounded_and_zero_payload() {
        let zeros = [0u8; 56];
        for (off, len) in [(0, 56), (56, 56), (112, 56), (168, 56), (224, 49)] {
            let p = frame_packet(LED_SYNC_UPLOAD, off, &zeros[..len]);
            assert_eq!(p[1], 0x55);
            assert_eq!(p[2], 0xde);
            assert_eq!(p[5] as usize, len);
            assert_eq!(p[6], (off & 0xff) as u8);
            assert_eq!(p[7], ((off >> 8) & 0xff) as u8);
            assert!(p[9..].iter().all(|&b| b == 0));
            let cs = p[5..].iter().fold(0u8, |s, b| s.wrapping_add(*b));
            assert_eq!(p[4], cs);
        }
    }

    #[test]
    fn readback_gain_recovers_measured_v112_floor_transfer() {
        // 2026-12-26 V112 真机扫完三通道各 0..255：回读 = floor(输入 × 86 / 256)。
        let sent = readback_test_pattern();
        let mut got = [[0u8; 3]; 88];
        for (i, c) in sent.iter().enumerate() {
            for k in 0..3 {
                got[i][k] = ((c[k] as u16 * 86) / 256) as u8;
            }
        }
        assert_eq!(infer_readback_gain(&sent, &got), (86, 0));
        // 回读是硬件处理后的输出，不能期望与发送原值逐字节相等。
        assert_ne!(sent, got);
        assert_eq!(got[0], [3, 12, 23]);
        assert_eq!(got[83], [26, 30, 58]);
        assert_eq!(255u16 * 86 / 256, 85);
        got[83][1] ^= 1;
        assert!(infer_readback_gain(&sent, &got).1 > 0);
    }

    #[test]
    fn official_hardware_brightness_gain_uses_measured_anchors() {
        // 2026-12-26 V112 实测：SetFunc brightness → 0xDD 输出的线性分子（/256）。
        for (level, gain) in [
            (0, 0),
            (1, 23),
            (10, 32),
            (25, 56),
            (40, 86),
            (50, 110),
            (70, 165),
            (100, 256),
        ] {
            assert_eq!(hardware_brightness_gain(level), gain, "brightness {level}");
        }
        // 未实测点仅用于预览，取相邻实测点的线性插值；超过 100 不放大。
        assert_eq!(hardware_brightness_gain(4), 26);
        assert_eq!(hardware_brightness_gain(99), 254);
        assert_eq!(hardware_brightness_gain(255), 256);

        let mut full = [[0u8; 3]; 88];
        full[0] = [255, 128, 11];
        full[83] = [200, 92, 174];
        assert_eq!(simulate_hardware_brightness(&full, 100), full);
        assert_eq!(simulate_hardware_brightness(&full, 0), [[0; 3]; 88]);
        let at40 = simulate_hardware_brightness(&full, 40);
        assert_eq!(at40[0], [85, 43, 3]);
        assert_eq!(at40[83], [67, 30, 58]);
    }

    #[test]
    fn hardware_brightness_mode_is_separate_from_software_rendering() {
        let model = Model::load();
        let positions = model.led_positions();
        let mut st = LightState::default();
        st.effect = EffectKind::Solid;
        st.color = [200, 128, 64];
        st.brightness = 100;
        let mut fx_full = AudioFxState::default();
        let full = render_frame_state_full(
            &st,
            &AudioFrame::default(),
            0.0,
            &positions,
            None,
            &mut fx_full,
        );
        // 全强度基准帧不随 state.brightness 变；硬件亮度由 SetFunc 控制。
        st.brightness = 30;
        let mut fx_again = AudioFxState::default();
        let full_again = render_frame_state_full(
            &st,
            &AudioFrame::default(),
            0.0,
            &positions,
            None,
            &mut fx_again,
        );
        assert_eq!(full, full_again);
        let mut fx_legacy = AudioFxState::default();
        let legacy =
            render_frame_state(&st, &AudioFrame::default(), 0.0, &positions, None, &mut fx_legacy);
        assert_ne!(full, legacy, "旧软件调光函数保留给历史探针 / 测试，不再用于正常输出");
    }

    #[test]
    fn getfunc_payload_brightness_field_is_ninth_byte() {
        let mut reply = [0u8; 64];
        reply[0] = 0xaa;
        reply[1] = EG_GET_FUNC;
        reply[4] = 54;
        reply[5] = 64; // addr = mode 1 × 64
        reply[8 + 8] = 6; // 主灯状态起点：mode 6
        reply[8 + 9] = 73; // brightness
        let cs = reply[4..64].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        reply[3] = cs;
        let payload = parse_eg_payload(&reply, EG_GET_FUNC, 64, 54).unwrap();
        assert_eq!(payload[EG_MAIN_BRIGHTNESS_INDEX], 73);
        let mut bad = reply;
        bad[8 + 9] = 74;
        assert!(parse_eg_payload(&bad, EG_GET_FUNC, 64, 54).is_err());
    }

    #[test]
    fn setfunc_brightness_request_touches_only_mode1_brightness_byte() {
        let addr = 1usize * EG_FUNC_MODE_STRIDE + EG_MAIN_BRIGHTNESS_INDEX;
        assert_eq!(addr, 73);
        let p = frame_packet(EG_SET_FUNC, addr, &[50]);
        assert_eq!(p[1], 0x55);
        assert_eq!(p[2], 0x06);
        assert_eq!(p[5], 1);
        assert_eq!(p[6], 73);
        assert_eq!(p[7], 0);
        assert_eq!(p[9], 50);
        assert!(p[10..].iter().all(|b| *b == 0));
        let cs = p[5..].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        assert_eq!(p[4], cs);
    }

    #[test]
    fn dump_default_gradient_frame() {
        let model = Model::load();
        let positions = model.led_positions();
        let missing: Vec<usize> = positions
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_none())
            .map(|(i, _)| i)
            .collect();
        println!("missing leds: {missing:?}");
        let state = LightState::default();
        let frame = render_frame(&state, &AudioFrame::default(), 0.0, &positions);
        for i in [41usize, 13, 35, 61, 62, 40, 34, 86, 26, 70, 72, 23] {
            println!("{i}: pos={:?} rgb={:?}", positions[i], frame[i]);
        }
        // 第一包（addr 0，56 字节）的十六进制，与网页版 frame(0xdd,...) 逐字节对照
        let mut rgb = Vec::new();
        for c in &frame {
            rgb.extend_from_slice(c);
        }
        let p = frame_packet(0xdd, 0, &rgb[..56]);
        let hex: String = p.iter().map(|b| format!("{b:02x}")).collect();
        println!("packet0 {hex}");
    }

    #[test]
    fn overlay_replaces_with_event_color_then_fades_back() {
        // 灯位 0 = 屏幕中心，灯位 1 = 左边角（离中心远）；基础灯效给青色。
        let positions = vec![Some((0.5f32, 0.5f32)), Some((0.0f32, 0.0f32))];
        let base = [0u8, 180, 200];
        // t=0：整把先变成纯事件色（红），不再混入青底。
        let mut leds = [base; 88];
        apply_overlay(&mut leds, &positions, [255, 0, 0], 0.0);
        assert!(leds[0][0] > 200, "center red={:?}", leds[0]);
        assert_eq!(leds[0][1], 0, "center should be pure red");
        assert!(leds[1][0] > 150, "outer red={:?}", leds[1]);
        assert_eq!(leds[1][1], 0, "outer LED is pure event color too");
        // t=0.5：事件色变暗，但仍不混基础灯效的绿/蓝。
        let mut leds2 = [base; 88];
        apply_overlay(&mut leds2, &positions, [255, 0, 0], 0.5);
        assert!(leds2[0][0] > 60 && leds2[0][0] < 255, "mid red={:?}", leds2[0]);
        assert_eq!(leds2[0][1], 0);
        assert_eq!(leds2[1][1], 0);
        // t=1：完全回到基础灯效。
        let mut leds3 = [base; 88];
        apply_overlay(&mut leds3, &positions, [255, 0, 0], 1.0);
        assert_eq!(leds3[0], base);
        assert_eq!(leds3[1], base);
    }

    #[test]
    fn new_audio_effects_render_nonzero_with_audio() {
        let model = Model::load();
        let positions = model.led_positions();
        let audio = demo_audio_frame(1.2);
        for meta in EFFECTS.iter().filter(|m| is_audio(m.kind)) {
            let kind = meta.kind;
            let mut st = LightState::default();
            st.effect = kind;
            let f = render_frame(&st, &audio, 1.2, &positions);
            assert!(f.iter().any(|c| c[0] > 0 || c[1] > 0 || c[2] > 0), "{kind:?} all black");
        }
    }

    /// 音频效果不能「不明显的暗」：用 demo 音频跑 2 秒，峰值和平均亮灯值都要够高
    /// （Hive 式 pow(0.82) + gamma 2.2 之后，中高能量段应接近满亮）。
    #[test]
    fn audio_effects_are_bright_with_demo_audio() {
        let model = Model::load();
        let positions = model.led_positions();
        for meta in EFFECTS.iter().filter(|m| is_audio(m.kind)) {
            let kind = meta.kind;
            let mut st = LightState::default();
            st.effect = kind;
            if let Some((from, to)) = crate::audio_default_colors(kind) {
                st.from = from;
                st.to = to;
            }
            let mut fx = AudioFxState::default();
            let mut peak = 0u8;
            let mut sum = 0u64;
            let mut n = 0u64;
            for i in 0..90 {
                let sec = i as f32 / 30.0;
                let audio = demo_audio_frame(sec);
                let leds = render_frame_state(&st, &audio, sec, &positions, None, &mut fx);
                for c in leds {
                    let mx = c[0].max(c[1]).max(c[2]);
                    peak = peak.max(mx);
                    if mx > 0 {
                        sum += mx as u64;
                        n += 1;
                    }
                }
            }
            let avg = sum / n.max(1);
            eprintln!("{kind:?}: peak={peak} avg_lit={avg}");
            assert!(peak >= 180, "{kind:?} peak too dim: {peak}");
            assert!(avg >= 70, "{kind:?} average lit too dim: {avg}");
        }
    }

    /// 旧版「频谱柱 / 频谱环 / 脉动」已并入 Hive 四种律动；旧 scenes.json 的名字仍能读进来。
    #[test]
    fn legacy_music_effect_names_deserialize_to_hive_four() {
        let bars: EffectKind = serde_json::from_str("\"bars\"").unwrap();
        let spectrum: EffectKind = serde_json::from_str("\"spectrum\"").unwrap();
        let pulse: EffectKind = serde_json::from_str("\"pulse\"").unwrap();
        assert_eq!(bars, EffectKind::RhythmSpectrum);
        assert_eq!(spectrum, EffectKind::RadialSpread);
        assert_eq!(pulse, EffectKind::StarlightPulse);
    }

    /// 回归锁：音乐律动配色保持 12 月 18 日版本（第十轮 Hive 原色）——
    /// 律动频谱沿 x 左红右蓝、星芒花瓣蓝红相间、中心扩散红/紫/黄/绿四色；
    /// 整把键盘不再被单一色相（蓝绿）或慢速整体转色相取代。
    #[test]
    fn audio_effects_keep_dec18_hive_colors() {
        use crate::audio_default_colors;
        let model = Model::load();
        let positions = model.led_positions();
        let audio = AudioFrame {
            bands: [0.8; BAND_COUNT],
            level: 0.5,
            bass: 0.8,
            beat: 0.0,
            energy: 0.8,
            activity_energy: 0.8,
            expansion_level: 0.68,
            beat_strength: 0.0,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };

        // 律动频谱：同一帧里最左的灯偏红、最右的灯偏蓝（红→蓝横向渐变）。
        let mut st = LightState::default();
        st.effect = EffectKind::RhythmSpectrum;
        let (from, to) = audio_default_colors(st.effect).unwrap();
        st.from = from;
        st.to = to;
        let mut fx = AudioFxState::default();
        let leds = render_frame_state(&st, &audio, 1.0, &positions, None, &mut fx);
        let mut lit: Vec<(f32, [u8; 3])> = positions
            .iter()
            .enumerate()
            .filter_map(|(led, p)| p.map(|(u, _)| (u, leds[led])))
            .filter(|(_, c)| c[0].max(c[1]).max(c[2]) > 60)
            .collect();
        lit.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let left = lit.first().expect("left side lit").1;
        let right = lit.last().expect("right side lit").1;
        assert!(
            left[0] > left[2] * 2 && left[0] > 120,
            "律动频谱左侧应为红色：{left:?}"
        );
        assert!(
            right[2] > right[0] * 2 && right[2] > 120,
            "律动频谱右侧应为蓝色：{right:?}"
        );
        // 同一颗灯在不同时刻颜色不变（Hive 原色：颜色跟位置/频段走，不是整把一起转色相）。
        let mut fx2 = AudioFxState::default();
        let leds_later = render_frame_state(&st, &audio, 4.0, &positions, None, &mut fx2);
        assert_eq!(leds, leds_later, "律动频谱的 Hive 配色不应随时间整体漂移");

        // 星芒：花瓣随 star_phase 旋转时，同一颗灯的色相跟着在蓝↔红之间扫（亮花瓣的色相覆盖多个扇区）。
        fn hue_deg(c: [u8; 3]) -> f32 {
            let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let d = mx - mn;
            if d < 1e-5 {
                return 0.0;
            }
            if mx == r {
                ((g - b) / d).rem_euclid(6.0) * 60.0
            } else if mx == g {
                ((b - r) / d + 2.0) * 60.0
            } else {
                ((r - g) / d + 4.0) * 60.0
            }
        }
        let mut st = LightState::default();
        st.effect = EffectKind::StarlightPulse;
        let (from, to) = audio_default_colors(st.effect).unwrap();
        st.from = from;
        st.to = to;
        let mut fx = AudioFxState::default();
        let mut buckets = [false; 12];
        let mut first_frame: Option<[[u8; 3]; 88]> = None;
        let mut changed = 0usize;
        for step in 0..150 {
            let leds = render_frame_state(&st, &audio, step as f32 / 30.0, &positions, None, &mut fx);
            for c in leds.iter() {
                if c[0].max(c[1]).max(c[2]) > 100 {
                    buckets[((hue_deg(*c) / 30.0).floor() as usize) % 12] = true;
                }
            }
            if step == 0 {
                first_frame = Some(leds);
            }
            if step == 60 {
                let f0 = first_frame.unwrap();
                changed = (0..88).filter(|&i| f0[i] != leds[i]).count();
            }
        }
        let hue_sectors = buckets.iter().filter(|b| **b).count();
        assert!(
            hue_sectors >= 2,
            "星芒亮花瓣的色相应随时间在蓝↔红之间扫：只覆盖 {hue_sectors} 个色相扇区"
        );
        assert!(
            changed >= 10,
            "星芒旋转时同一颗灯的颜色应变化：只有 {changed} 盏变了"
        );

        // 中心扩散：默认 4 色板红/紫/黄/绿，向外推进的波环走过各色（5 秒内红、绿等都要亮过）。
        let mut st = LightState::default();
        st.effect = EffectKind::RadialSpread;
        let mut fx = AudioFxState::default();
        let mut spread_buckets = [false; 12];
        for step in 0..150 {
            let leds = render_frame_state(&st, &audio, step as f32 / 30.0, &positions, None, &mut fx);
            for c in leds.iter() {
                if c[0].max(c[1]).max(c[2]) > 100 {
                    spread_buckets[((hue_deg(*c) / 30.0).floor() as usize) % 12] = true;
                }
            }
        }
        let reds = spread_buckets[0] || spread_buckets[11];
        let greens = spread_buckets.iter().skip(2).take(4).any(|b| *b);
        let purples = spread_buckets.iter().skip(8).take(2).any(|b| *b);
        assert!(
            reds && greens && purples,
            "中心扩散的 4 色板应走过红/紫/黄/绿：{:?}",
            spread_buckets
        );
    }

    /// 渐变在 0° 必须左端=起点纯色、右端=终点纯色；90° 时上端=起点、下端=终点。
    #[test]
    fn gradient_uses_full_from_to_range_on_axes() {
        let mut st = LightState::default();
        st.effect = EffectKind::Gradient;
        st.from = [255, 0, 0];
        st.to = [0, 0, 255];
        st.brightness = 100;
        let audio = AudioFrame::default();
        let horizontal = vec![Some((0.0f32, 0.5f32)), Some((1.0f32, 0.5f32))];
        st.angle = 0.0;
        let f = render_frame(&st, &audio, 0.0, &horizontal);
        assert_eq!(f[0], [255, 0, 0], "0° 最左灯应为起点色");
        assert_eq!(f[1], [0, 0, 255], "0° 最右灯应为终点色");
        let vertical = vec![Some((0.5f32, 0.0f32)), Some((0.5f32, 1.0f32))];
        st.angle = 90.0;
        let f = render_frame(&st, &audio, 0.0, &vertical);
        assert_eq!(f[0], [255, 0, 0], "90° 最上灯应为起点色");
        assert_eq!(f[1], [0, 0, 255], "90° 最下灯应为终点色");
        // 180° 反转方向：左蓝右红。
        st.angle = 180.0;
        let f = render_frame(&st, &audio, 0.0, &horizontal);
        assert_eq!(f[0], [0, 0, 255]);
        assert_eq!(f[1], [255, 0, 0]);
    }

    /// 星光的速度滑块必须真的改变输出；默认 speed=1 时保持确定性。
    #[test]
    fn sparkle_speed_scales_animation() {
        let positions: Vec<Option<(f32, f32)>> = (0..88)
            .map(|i| Some(((i % 16) as f32 / 15.0, (i / 16) as f32 / 5.0)))
            .collect();
        let audio = AudioFrame::default();
        let render = |speed: f32, sec: f32| {
            let mut st = LightState::default();
            st.effect = EffectKind::Sparkle;
            st.speed = speed;
            render_frame(&st, &audio, sec, &positions)
        };
        assert_eq!(render(1.0, 0.7), render(1.0, 0.7), "同参数同时间应确定性");
        let mut differs = false;
        for sec in [0.35f32, 0.8, 1.45, 2.3] {
            if render(0.5, sec) != render(1.0, sec) || render(2.0, sec) != render(1.0, sec) {
                differs = true;
            }
        }
        assert!(differs, "星光 speed=0.5 / 2.0 应与 speed=1.0 的画面不同");
    }

    /// 控件能力表：彩虹/星光的颜色不归拾色器管，渐变/手绘/星光之外的速度才有时间轴。
    #[test]
    fn control_capability_table_matches_renderers() {
        for kind in [EffectKind::Rainbow, EffectKind::Sparkle, EffectKind::Image, EffectKind::Screen] {
            assert!(!uses_single_color(kind), "{kind:?} 不应显示单色拾取");
            assert!(!uses_gradient(kind), "{kind:?} 不读取 from/to");
        }
        assert!(uses_single_color(EffectKind::Solid));
        assert!(uses_single_color(EffectKind::Paint));
        assert!(uses_single_color(EffectKind::Wave));
        assert!(uses_single_color(EffectKind::Breath));
        assert!(uses_single_color(EffectKind::Ripple));
        for kind in [EffectKind::Gradient, EffectKind::Paint, EffectKind::Solid] {
            assert!(!uses_speed(kind), "{kind:?} 不应显示/依赖速度");
        }
        for kind in [
            EffectKind::Wave,
            EffectKind::Breath,
            EffectKind::Rainbow,
            EffectKind::Ripple,
            EffectKind::Sparkle,
            EffectKind::StarlightPulse,
            EffectKind::BassTiles,
            EffectKind::Spotlights,
            EffectKind::NeonMatrix,
            EffectKind::HeartPulse,
            EffectKind::ConcentricRipple,
            EffectKind::SoundWings,
            EffectKind::LightningBolt,
            EffectKind::LaserBeams,
            EffectKind::NeonCity,
            EffectKind::RhythmRunway,
            EffectKind::LiquidMetal,
        ] {
            assert!(uses_speed(kind), "{kind:?} 的速度应生效");
        }
        let mut st = LightState::default();
        st.effect = EffectKind::Gradient;
        assert!(!effect_is_animated(&st));
        st.effect = EffectKind::Sparkle;
        assert!(effect_is_animated(&st));
        st.effect = EffectKind::Image;
        assert!(!effect_is_animated(&st), "静态图片 / 无素材不需要逐帧重绘");
    }

    #[test]
    fn ownership_generation_rejects_stale_events_and_tracks_phases() {
        let hub = Hub::new(false);
        assert_eq!(hub.ownership().phase, LightingPhase::Local);
        let g0 = hub.generation();

        hub.set_game_enabled(true);
        assert!(hub.generation() > g0, "游戏开关变化应推进 generation");
        assert_eq!(hub.set_output_running(true), true);
        let g1 = hub.generation();
        assert_eq!(hub.ownership().phase, LightingPhase::Acquiring);
        hub.mark_ownership_synced(g1);
        assert_eq!(hub.ownership().phase, LightingPhase::Sync);

        hub.push_game_event_for(g1, "headshot", "击杀", [255, 0, 0], 1.0);
        assert!(hub.overlay.lock().unwrap().is_some());
        *hub.overlay.lock().unwrap() = None;
        hub.push_game_event_for(g1.wrapping_sub(1), "headshot", "旧事件", [255, 0, 0], 1.0);
        assert!(hub.overlay.lock().unwrap().is_none(), "旧 generation 的事件必须丢弃");

        hub.set_game_enabled(false);
        let g2 = hub.generation();
        assert!(g2 > g1);
        hub.push_game_event_for(g1, "headshot", "关闭前的迟到事件", [255, 0, 0], 1.0);
        assert!(hub.overlay.lock().unwrap().is_none(), "关闭游戏后旧事件不能重新点亮");

        hub.set_output_running(false);
        let g3 = hub.generation();
        assert!(g3 > g2);
        assert_eq!(hub.ownership().phase, LightingPhase::Releasing);
        hub.mark_ownership_local(g3);
        assert_eq!(hub.ownership().phase, LightingPhase::Local);
        assert_eq!(hub.ownership().owner, "本地固件");

        // 重复设置同一个状态不推进代次，避免引擎误以为有切换。
        hub.set_output_running(false);
        assert_eq!(hub.generation(), g3);
        hub.select_game_source(crate::games::GameSource::Dota2);
        let g4 = hub.generation();
        assert!(g4 > g3);
        hub.select_game_source(crate::games::GameSource::Dota2);
        assert_eq!(hub.generation(), g4);
    }

    #[test]
    fn music_motion_consumes_semantic_audio_signals() {
        let mut st = LightState::default();
        st.speed = 2.0;
        let audio = AudioFrame {
            bands: [0.5; BAND_COUNT],
            level: 0.5,
            bass: 0.4,
            beat: 0.10,
            energy: 0.70,
            activity_energy: 0.45,
            expansion_level: 0.80,
            beat_strength: 0.60,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let m = MusicMotion::from_audio(&st, &audio, 0.30);
        assert_eq!(m.speed_factor, 2.0);
        assert!((m.energy - 0.70).abs() < 1e-6);
        assert!((m.response - 0.80).abs() < 1e-6);
        // 旧脉冲 0.10 与连续节拍强度 0.60 取大，再乘节拍灵敏度 1。
        assert!((m.beat - 0.60).abs() < 1e-6);
        assert!((m.impact - (0.60f32 * 1.55).max(0.80f32.powf(1.8))).abs() < 1e-5);
        assert!(m.flow_travel > 0.0 && m.flow_travel < 1.0);

        // 780 是弧度时间常数：ms/780 = π/2 时慢呼吸到峰值，expansion_scale 0.92→1.0。
        st.speed = 1.0;
        let quarter = std::f32::consts::FRAC_PI_2 * 780.0 / 1000.0;
        let peak = MusicMotion::from_audio(&st, &audio, quarter);
        assert!(peak.pulse > 0.995, "pulse={}", peak.pulse);
        assert!((peak.expansion_scale - 1.0).abs() < 0.002);

        // 调低节拍灵敏度只影响显示/驱动强度，不改变源信号本身的连续节拍值。
        st.beat_sens = 0.5;
        let soft = MusicMotion::from_audio(&st, &audio, 0.30);
        assert!((soft.beat - 0.30).abs() < 1e-6);

        // 高能量比低能量流动更快（同一时刻相位不相等）。
        let mut quiet = audio;
        quiet.energy = 0.05;
        quiet.beat_strength = 0.0;
        quiet.beat = 0.0;
        st.beat_sens = 1.0;
        st.speed = 1.0;
        let high = MusicMotion::from_audio(&st, &audio, 0.15);
        let low = MusicMotion::from_audio(&st, &quiet, 0.15);
        assert!(high.flow_travel > low.flow_travel);
        assert!(high.star_rotation > low.star_rotation);
    }

    #[test]
    fn radial_spread_radius_follows_relative_volume_response() {
        let model = Model::load();
        let positions = model.led_positions();
        let mut st = LightState::default();
        st.effect = EffectKind::RadialSpread;
        let make_audio = |response: f32| AudioFrame {
            bands: [0.55; BAND_COUNT],
            level: 0.5,
            bass: 0.55,
            beat: 0.0,
            energy: 0.55,
            activity_energy: 0.55,
            expansion_level: response,
            beat_strength: 0.0,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let low = render_frame(&st, &make_audio(0.08), 0.4, &positions);
        let high = render_frame(&st, &make_audio(0.95), 0.4, &positions);
        let lit = |f: &[[u8; 3]; 88]| {
            positions
                .iter()
                .enumerate()
                .filter(|(led, p)| p.is_some() && f[*led].iter().max().copied().unwrap_or(0) > 35)
                .count()
        };
        let sum = |f: &[[u8; 3]; 88]| f.iter().map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>();
        assert!(
            lit(&high) > lit(&low) + 12,
            "response 高应覆盖更多灯位：high={} low={}",
            lit(&high),
            lit(&low)
        );
        assert!(sum(&high) > sum(&low) * 3 / 2, "high response should be brighter");
    }

    #[test]
    fn bass_tiles_reads_low_mid_high_into_three_rows() {
        let mut pos = [None; 88];
        // 同一列（col 0）的顶行（v<1/3，读低频）和底行（v>2/3，读高频）。
        pos[0] = Some((0.06, 0.08));
        pos[1] = Some((0.06, 0.84));
        let mut st = LightState::default();
        st.effect = EffectKind::BassTiles;
        st.from = [0xff, 0x4d, 0x1f];
        st.to = [0x18, 0xc8, 0xff];
        let mut low_bands = [0.02; BAND_COUNT];
        low_bands[..8].fill(0.92);
        let mut high_bands = [0.02; BAND_COUNT];
        high_bands[20..].fill(0.92);
        let audio = |bands| AudioFrame {
            bands,
            level: 0.5,
            bass: 0.5,
            beat: 0.2,
            energy: 0.55,
            activity_energy: 0.5,
            expansion_level: 0.6,
            beat_strength: 0.3,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let low = render_frame_state(
            &st,
            &audio(low_bands),
            0.05,
            &pos,
            None,
            &mut AudioFxState::default(),
        );
        let high = render_frame_state(
            &st,
            &audio(high_bands),
            0.05,
            &pos,
            None,
            &mut AudioFxState::default(),
        );
        let brightness = |c: [u8; 3]| c[0] as u32 + c[1] as u32 + c[2] as u32;
        assert!(brightness(low[0]) > brightness(low[1]), "低频应点亮顶行");
        assert!(brightness(high[1]) > brightness(high[0]), "高频应点亮底行");
    }

    #[test]
    fn spotlights_and_neon_react_to_beat_and_time() {
        let model = Model::load();
        let positions = model.led_positions();
        let make_audio = |strength: f32| AudioFrame {
            bands: [0.5; BAND_COUNT],
            level: 0.5,
            bass: 0.55,
            beat: 0.0,
            energy: 0.55,
            activity_energy: 0.55,
            expansion_level: 0.5,
            beat_strength: strength,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let sum = |f: &[[u8; 3]; 88]| f.iter().map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>();
        for kind in [EffectKind::Spotlights, EffectKind::NeonMatrix] {
            let mut st = LightState::default();
            st.effect = kind;
            let low = render_frame(&st, &make_audio(0.0), 0.35, &positions);
            let high = render_frame(&st, &make_audio(0.85), 0.35, &positions);
            assert!(sum(&high) > sum(&low), "{kind:?} 应随节拍变亮");
        }
        // 霓虹像素的格子和流动相位随时间变化，不是静态图。
        let mut st = LightState::default();
        st.effect = EffectKind::NeonMatrix;
        let a = render_frame(&st, &make_audio(0.2), 0.35, &positions);
        let b = render_frame(&st, &make_audio(0.2), 0.62, &positions);
        let changed = (0..88).filter(|&i| positions[i].is_some() && a[i] != b[i]).count();
        assert!(changed >= 10, "霓虹像素应随时间流动：only {changed} changed");
    }

    #[test]
    fn heart_grows_with_response_and_ripple_moves_with_impact() {
        let model = Model::load();
        let positions = model.led_positions();
        let make_audio = |response: f32, strength: f32| AudioFrame {
            bands: [0.55; BAND_COUNT],
            level: 0.5,
            bass: 0.55,
            beat: 0.0,
            energy: 0.55,
            activity_energy: 0.55,
            expansion_level: response,
            beat_strength: strength,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let lit_count = |f: &[[u8; 3]; 88]| {
            positions
                .iter()
                .enumerate()
                .filter(|(led, p)| p.is_some() && f[*led].iter().max().copied().unwrap_or(0) > 20)
                .count()
        };
        let sum = |f: &[[u8; 3]; 88]| {
            f.iter().map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>()
        };

        let mut st = LightState::default();
        st.effect = EffectKind::HeartPulse;
        st.from = [0xff, 0x24, 0x59];
        st.to = [0xff, 0x9a, 0xd2];
        let small = render_frame(&st, &make_audio(0.06, 0.0), 0.25, &positions);
        let big = render_frame(&st, &make_audio(0.96, 0.0), 0.25, &positions);
        assert!(
            lit_count(&small) > 3,
            "心形在低响应时仍应可见：small={} big={}",
            lit_count(&small),
            lit_count(&big)
        );
        assert!(
            lit_count(&big) > lit_count(&small) + 10,
            "response 高时心形应明显放大：small={} big={}",
            lit_count(&small),
            lit_count(&big)
        );
        assert!(sum(&big) > sum(&small), "大心形的总亮度应更高");

        let mut st = LightState::default();
        st.effect = EffectKind::ConcentricRipple;
        st.from = [0x18, 0xd9, 0xff];
        st.to = [0x7c, 0x5c, 0xff];
        let calm = render_frame(&st, &make_audio(0.6, 0.0), 0.25, &positions);
        let hit = render_frame(&st, &make_audio(0.6, 0.90), 0.25, &positions);
        assert!(sum(&hit) > sum(&calm), "同心声波应随冲击增亮/加宽");
        let later = render_frame(&st, &make_audio(0.6, 0.30), 0.60, &positions);
        let before = render_frame(&st, &make_audio(0.6, 0.30), 0.25, &positions);
        let changed = (0..88)
            .filter(|&i| positions[i].is_some() && before[i] != later[i])
            .count();
        assert!(changed >= 10, "同心环应向外推进：only {changed} changed");
    }

    #[test]
    fn wings_lightning_lasers_city_runway_and_metal_are_dynamic_and_reactive() {
        let model = Model::load();
        let positions = model.led_positions();
        let make_audio = |strength: f32| AudioFrame {
            bands: [0.55; BAND_COUNT],
            level: 0.5,
            bass: 0.55,
            beat: 0.0,
            energy: 0.55,
            activity_energy: 0.55,
            expansion_level: 0.6,
            beat_strength: strength,
            active: true,
            music_active: true,
            source: AudioSource::Demo,
            brightness: 0.0,
            flatness: 0.0,
        };
        let sum = |f: &[[u8; 3]; 88]| {
            f.iter().map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>()
        };
        for kind in [
            EffectKind::SoundWings,
            EffectKind::LightningBolt,
            EffectKind::LaserBeams,
            EffectKind::NeonCity,
            EffectKind::RhythmRunway,
            EffectKind::LiquidMetal,
        ] {
            let mut st = LightState::default();
            st.effect = kind;
            if let Some((from, to)) = crate::audio_default_colors(kind) {
                st.from = from;
                st.to = to;
            }
            let calm = render_frame(&st, &make_audio(0.0), 0.28, &positions);
            let hit = render_frame(&st, &make_audio(0.85), 0.28, &positions);
            assert!(sum(&hit) > sum(&calm), "{kind:?} 应随节拍增强亮度");
            let later = render_frame(&st, &make_audio(0.25), 0.57, &positions);
            let before = render_frame(&st, &make_audio(0.25), 0.28, &positions);
            let changed = (0..88)
                .filter(|&i| positions[i].is_some() && before[i] != later[i])
                .count();
            assert!(changed >= 8, "{kind:?} 应随时间流动：only {changed} changed");
        }
        // Wings 关于 x 轴对称：同一列、关于 v=.5 对称的两个灯位应得到相同颜色。
        let mut pos = [None; 88];
        pos[0] = Some((0.41, 0.26));
        pos[1] = Some((0.41, 0.74));
        let mut st = LightState::default();
        st.effect = EffectKind::SoundWings;
        st.from = [0x19, 0xe3, 0xd1];
        st.to = [0x2d, 0x7b, 0xff];
        let frame = render_frame_state(
            &st,
            &make_audio(0.4),
            0.31,
            &pos,
            None,
            &mut AudioFxState::default(),
        );
        assert_eq!(frame[0], frame[1], "声浪双翼应上下镜像对称");
    }



    fn sched_frame(value: u8) -> [[u8; 3]; 88] {
        [[value, value / 2, 0]; 88]
    }

    fn take_send(decision: SchedDecision) -> (ScheduledFrame, SendReason) {
        match decision {
            SchedDecision::Send { frame, reason } => (frame, reason),
            other => panic!("expected Send, got {other:?}"),
        }
    }

    #[test]
    fn output_scheduler_latest_wins_dedupes_keepalive_and_drops_stale() {
        let scheduler = OutputScheduler::new(Duration::from_millis(500));
        scheduler.set_target_fps(60);
        let t0 = Instant::now();
        assert!(matches!(scheduler.poll(t0, false, 1), SchedDecision::Idle));

        // 三帧积压只保留最新一帧。
        scheduler.submit(1, sched_frame(1), t0);
        scheduler.submit(1, sched_frame(2), t0);
        let seq3 = scheduler.submit(1, sched_frame(3), t0);
        assert_eq!(seq3, 3);
        assert_eq!(scheduler.stats().submitted, 3);
        assert_eq!(scheduler.stats().replaced, 2);
        let (first, reason) = take_send(scheduler.poll(t0, true, 1));
        assert_eq!(first.leds[0][0], 3, "latest frame must win");
        assert_eq!(first.seq, 3);
        assert_eq!(reason, SendReason::Changed);
        assert_eq!(scheduler.stats().written, 0, "poll alone must not count as written");

        // 第一帧实际写失败（未调用 on_write_success）：同样的内容再来时仍必须发送，不能误判已发。
        scheduler.submit(1, sched_frame(3), t0 + Duration::from_millis(17));
        let (retry, reason) = take_send(scheduler.poll(t0 + Duration::from_millis(17), true, 1));
        assert_eq!(retry.leds[0][0], 3);
        assert_eq!(reason, SendReason::Changed, "failed frame must not enter dedupe cache");

        // 真正成功后才进入去重缓存；间隔内同帧被消费但不写。
        scheduler.on_write_success(&retry, reason, t0 + Duration::from_millis(17));
        assert_eq!(scheduler.stats().written, 1);
        scheduler.submit(1, sched_frame(3), t0 + Duration::from_millis(40));
        let deduped = scheduler.poll(t0 + Duration::from_millis(40), true, 1);
        assert!(matches!(deduped, SchedDecision::Wait(_)), "same frame within keepalive should be skipped");
        assert_eq!(scheduler.stats().deduped, 1);
        assert_eq!(scheduler.stats().written, 1);

        // 超过保活间隔：同内容重新发送一次并记为 KeepAlive。
        scheduler.submit(1, sched_frame(3), t0 + Duration::from_millis(600));
        let (keep, reason) = take_send(scheduler.poll(t0 + Duration::from_millis(600), true, 1));
        assert_eq!(keep.leds[0][0], 3);
        assert_eq!(reason, SendReason::KeepAlive);
        scheduler.on_write_success(&keep, reason, t0 + Duration::from_millis(600));
        assert_eq!(scheduler.stats().keepalive, 1);
        assert_eq!(scheduler.stats().written, 2);

        // 待发帧属于旧 generation：直接丢弃并计数，不写。
        scheduler.submit(1, sched_frame(4), t0 + Duration::from_millis(700));
        let stale = scheduler.poll(t0 + Duration::from_millis(700), true, 2);
        assert!(matches!(stale, SchedDecision::Wait(_)));
        assert_eq!(scheduler.stats().late_dropped, 1);
        assert_eq!(scheduler.stats().written, 2);
    }

    #[test]
    fn output_scheduler_throttles_while_keeping_only_newest_pending() {
        let scheduler = OutputScheduler::new(Duration::from_millis(500));
        scheduler.set_target_fps(20); // 50ms 一帧
        let t0 = Instant::now();
        scheduler.submit(7, sched_frame(10), t0);
        let (first, reason) = take_send(scheduler.poll(t0, true, 7));
        assert_eq!(first.leds[0][0], 10);
        scheduler.on_write_success(&first, reason, t0);

        // 距上一帧 10ms：未到节拍，必须等且不能消费 pending。
        scheduler.submit(7, sched_frame(11), t0 + Duration::from_millis(10));
        let wait = scheduler.poll(t0 + Duration::from_millis(10), true, 7);
        match wait {
            SchedDecision::Wait(d) => assert!(d <= Duration::from_millis(40) && d >= Duration::from_millis(30), "wait={d:?}"),
            other => panic!("expected Wait, got {other:?}"),
        }
        // 等待期间新帧覆盖旧帧，到点后发送的是最新帧。
        scheduler.submit(7, sched_frame(12), t0 + Duration::from_millis(25));
        assert!(matches!(scheduler.poll(t0 + Duration::from_millis(30), true, 7), SchedDecision::Wait(_)));
        let (latest, reason) = take_send(scheduler.poll(t0 + Duration::from_millis(50), true, 7));
        assert_eq!(latest.leds[0][0], 12);
        assert_eq!(reason, SendReason::Changed);
        assert_eq!(scheduler.stats().replaced, 1);

        // 链路重置（重连）后同内容也必须重发；空闲重置清掉待发和去重状态。
        scheduler.on_write_success(&latest, reason, t0 + Duration::from_millis(50));
        scheduler.reset_link();
        scheduler.submit(7, sched_frame(12), t0 + Duration::from_millis(51));
        let (again, reason) = take_send(scheduler.poll(t0 + Duration::from_millis(51), true, 7));
        assert_eq!(reason, SendReason::Changed, "reconnected link must resend same frame");
        assert_eq!(again.leds[0][0], 12);
        scheduler.reset_for_idle();
        scheduler.submit(7, sched_frame(12), t0 + Duration::from_millis(60));
        assert!(matches!(scheduler.poll(t0 + Duration::from_millis(60), false, 7), SchedDecision::Idle));
        assert_eq!(scheduler.stats().written, 2);
    }
}

fn demo_audio_frame(sec: f32) -> AudioFrame {
    let mut bands = [0f32; BAND_COUNT];
    for i in 0..BAND_COUNT {
        let env = 0.5 + 0.5 * (sec * 1.9 - i as f32 * 0.35).sin();
        let fast = 0.18 * (sec * 5.3 + i as f32 * 0.9).sin();
        let tilt = 1.0 - i as f32 / (BAND_COUNT as f32 * 1.7);
        bands[i] = ((0.18 + env * 0.62 + fast) * tilt).clamp(0.0, 1.0);
    }
    let level = bands.iter().sum::<f32>() / BAND_COUNT as f32;
    let beat = (sec * 3.8).sin().max(0.0);
    AudioFrame {
        bands,
        level,
        bass: bands[0],
        beat,
        energy: level,
        activity_energy: level,
        expansion_level: (0.55 + 0.45 * (sec * 0.85 - 0.7).sin()).clamp(0.0, 1.0),
        beat_strength: beat,
        active: true,
        music_active: true,
        source: AudioSource::Demo,
        brightness: 0.0,
        flatness: 0.0,
    }
}

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [(r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0]
}

pub fn hsl_u8(h: f32, s: f32, l: f32) -> [u8; 3] {
    let v = hsl(h, s, l);
    [v[0] as u8, v[1] as u8, v[2] as u8]
}

fn band_at(u: f32, bands: &[f32]) -> f32 {
    let n = bands.len();
    if n == 0 {
        return 0.0;
    }
    let x = u.clamp(0.0, 0.9999) * (n - 1) as f32;
    let i = x.floor() as usize;
    let f = x - i as f32;
    bands[i] * (1.0 - f) + bands[(i + 1).min(n - 1)] * f
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [f32; 3] {
    [
        a[0] as f32 + (b[0] as f32 - a[0] as f32) * t,
        a[1] as f32 + (b[1] as f32 - a[1] as f32) * t,
        a[2] as f32 + (b[2] as f32 - a[2] as f32) * t,
    ]
}

fn mix_f32(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 32 段原始幅度 → Hive 式预处理：`v = clamp(x·sens·1.4, 0, 1.4)`；
/// `v < 0.035` 记 0（噪声门）；否则 `pow(v, 1.05)` 并限到 1（软压缩）。
#[inline]
fn gate_band(x: f32, sens: f32) -> f32 {
    let v = (x * sens * 1.4).clamp(0.0, 1.4);
    if v < 0.035 {
        0.0
    } else {
        v.powf(1.05).min(1.0)
    }
}

/// 感知亮度曲线：Hive 的 `pow(v, 0.82) * 0.78~0.8`（输出端再做 gamma 2.2）。
#[inline]
fn audio_shape(v: f32) -> f32 {
    v.clamp(0.0, 1.6).powf(0.82) * 0.80
}

/// 音频效果的输出通道：线性光强 × 亮度 k → sRGB（gamma 2.2）。
#[inline]
fn audio_out_channel(c: f32, k: f32) -> u8 {
    let lin = (c / 255.0 * k).clamp(0.0, 1.0);
    (255.0 * lin.powf(1.0 / 2.2)).round().clamp(0.0, 255.0) as u8
}

/// 4 色调色板按 `t`（任意实数，0..1 循环）线性插值。
fn palette_at(p: &[[u8; 3]; 4], t: f32) -> [f32; 3] {
    let x = t.rem_euclid(1.0) * 4.0;
    let i = (x.floor() as usize) & 3;
    let f = x - x.floor();
    mix(p[i], p[(i + 1) & 3], f)
}

/// 平均指定频段区间 [a,b) 的幅度（带灵敏度门限后的 vb）。
fn band_slice_avg(bands: &[f32], a: usize, b: usize) -> f32 {
    if a >= b || a >= bands.len() {
        return 0.0;
    }
    let b = b.min(bands.len());
    bands[a..b].iter().sum::<f32>() / (b - a) as f32
}

fn heart_outline() -> &'static [(f32, f32)] {
    static OUTLINE: std::sync::OnceLock<Vec<(f32, f32)>> = std::sync::OnceLock::new();
    OUTLINE
        .get_or_init(|| {
            let segments = [
                [(0.0, 0.0), (-50.0, -60.0), (-100.0, 20.0), (0.0, 90.0)],
                [(0.0, 90.0), (100.0, 20.0), (50.0, -60.0), (0.0, 0.0)],
            ];
            let mut pts = Vec::with_capacity(130);
            for (seg_idx, seg) in segments.iter().enumerate() {
                for step in 0..=64usize {
                    let t = step as f32 / 64.0;
                    let u = 1.0 - t;
                    let x = u * u * u * seg[0].0
                        + 3.0 * u * u * t * seg[1].0
                        + 3.0 * u * t * t * seg[2].0
                        + t * t * t * seg[3].0;
                    let y = u * u * u * seg[0].1
                        + 3.0 * u * u * t * seg[1].1
                        + 3.0 * u * t * t * seg[2].1
                        + t * t * t * seg[3].1;
                    if seg_idx == 1 && step == 0 {
                        continue;
                    }
                    pts.push((x, y));
                }
            }
            pts
        })
        .as_slice()
}

fn point_in_polygon(x: f32, y: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// 音乐律动的共享运动时钟：所有音频风格都从这一套语义信号取时间/能量/节拍。
///
/// 数值灵感来自 M HUB 公开前端：音频给出 energy、2 秒窗口的 expansion_level（response）、
/// 连续节拍强度；这里用秒换算成毫秒再算脉冲/流动相位，速度默认 1.0，对应它 speed=3 的中档。
#[derive(Clone, Copy, Debug)]
pub struct MusicMotion {
    pub active: bool,
    pub energy: f32,
    /// 相对最近两秒音量的起伏（0..1），驱动扩散半径、光柱宽度等“响应型”参数。
    pub response: f32,
    /// 节拍强度（旧脉冲与连续通量取大，再乘节拍灵敏度）。
    pub beat: f32,
    /// 冲击值：节拍或相对响度的非线性合成，驱动线宽、火花、灯砖高亮。
    pub impact: f32,
    pub pulse: f32,
    pub speed_factor: f32,
    /// 已乘速度的毫秒时间：用于 780ms 呼吸、720ms 追光摇摆等慢相位。
    pub animation_time_ms: f32,
    /// 0..1 循环的流动量：空间纹理/色彩相位按它推进。
    pub flow_travel: f32,
    /// 已乘速度的扩散相位（约 1.5s 一圈的前进量）。
    pub ripple_travel: f32,
    /// 星芒/旋转类的角相位。
    pub star_rotation: f32,
    pub expansion_scale: f32,
}

impl MusicMotion {
    pub fn from_audio(state: &LightState, audio: &AudioFrame, sec: f32) -> Self {
        let active = audio.active && audio.music_active;
        let energy = (audio.energy as f32).clamp(0.0, 1.0);
        let response = if active {
            (audio.expansion_level as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let beat = ((audio.beat.max(audio.beat_strength)) * state.beat_sens.max(0.05))
            .clamp(0.0, 1.35);
        let impact = if active {
            (beat * 1.55).max(response.powf(1.8)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let speed_factor = state.speed.clamp(0.2, 4.0);
        let ms = sec.max(0.0) * 1000.0 * speed_factor;
        let pulse = (0.5 + 0.5 * (ms / 780.0).sin()).clamp(0.0, 1.0);
        let flow_travel = (ms / 6500.0
            * if active {
                0.70 + energy * 2.0 + beat * 1.2
            } else {
                0.55
            })
        .rem_euclid(1.0);
        let ripple_travel = ms / 1500.0;
        let star_rotation = ms / 2400.0
            * if active {
                1.0 + energy * 1.1 + beat * 0.8
            } else {
                1.0
            };
        Self {
            active,
            energy,
            response,
            beat,
            impact,
            pulse,
            speed_factor,
            animation_time_ms: ms,
            flow_travel,
            ripple_travel,
            star_rotation,
            expansion_scale: 0.92 + pulse * 0.08,
        }
    }
}

/// 音频律动渲染器的跨帧状态（爆发环 / 旋转等需要积分或边沿触发的状态；
/// 每帧只拿到语义信号 + dt，在内部推进动画，而不是纯函数按秒数算）。
#[derive(Clone, Debug)]
pub struct AudioFxState {
    last_sec: Option<f32>,
    /// 上一帧的原始节拍/连续强度，用来找「新节拍」上升沿（触发烟花）。
    prev_beat: f32,
    /// 烟花：当前扩散环半径（0=中心）、剩余能量（逐帧按 τ 衰减）。
    burst_r: f32,
    burst_e: f32,
    /// 星芒：旋转相位。
    star_phase: f32,
}

impl Default for AudioFxState {
    fn default() -> Self {
        Self {
            last_sec: None,
            prev_beat: 0.0,
            burst_r: 0.0,
            burst_e: 0.0,
            star_phase: 0.0,
        }
    }
}

pub fn render_frame(
    state: &LightState,
    audio: &AudioFrame,
    sec: f32,
    positions: &[Option<(f32, f32)>],
) -> [[u8; 3]; 88] {
    render_frame_ext(state, audio, sec, positions, None)
}

/// 渲染一帧：在原来的灯效公式之外，支持图片/GIF 素材（`state.media`）与屏幕采样结果 `screen`。
pub fn render_frame_ext(
    state: &LightState,
    audio: &AudioFrame,
    sec: f32,
    positions: &[Option<(f32, f32)>],
    screen: Option<&[[u8; 3]; 88]>,
) -> [[u8; 3]; 88] {
    let mut fx = AudioFxState::default();
    render_frame_state(state, audio, sec, positions, screen, &mut fx)
}

/// 带跨帧状态的一帧渲染（引擎线程用：`fx` 在循环外常驻）。
pub fn render_frame_state(
    state: &LightState,
    audio: &AudioFrame,
    sec: f32,
    positions: &[Option<(f32, f32)>],
    screen: Option<&[[u8; 3]; 88]>,
    fx: &mut AudioFxState,
) -> [[u8; 3]; 88] {
    let k = state.brightness as f32 / 100.0;
    render_frame_state_with_k(state, audio, sec, positions, screen, fx, k)
}

/// 硬件全局亮度模式的基准帧：不把用户亮度乘进 RGB；亮度由键盘的 `SetFunc` 全局状态处理。
/// 效果内部的动态明暗（频谱柱高、呼吸、事件淡出等）仍照常计算。
pub fn render_frame_state_full(
    state: &LightState,
    audio: &AudioFrame,
    sec: f32,
    positions: &[Option<(f32, f32)>],
    screen: Option<&[[u8; 3]; 88]>,
    fx: &mut AudioFxState,
) -> [[u8; 3]; 88] {
    render_frame_state_with_k(state, audio, sec, positions, screen, fx, 1.0)
}

fn render_frame_state_with_k(
    state: &LightState,
    audio: &AudioFrame,
    sec: f32,
    positions: &[Option<(f32, f32)>],
    screen: Option<&[[u8; 3]; 88]>,
    fx: &mut AudioFxState,
    k: f32,
) -> [[u8; 3]; 88] {
    // 没有音频输入时，音频类效果渲染成「待命白光缓慢呼吸」而不是全黑，
    // 否则切到这些模式键盘看上去就熄了（与网页版一致，不乘用户亮度）。
    if is_audio(state.effect) && !audio.music_active {
        let v = (196.0 + 59.0 * (0.5 + 0.5 * (sec * 1.4).sin())).clamp(0.0, 255.0) as u8;
        return [[v, v, v]; 88];
    }
    let audio_mode = is_audio(state.effect);
    let mut out = [[0u8; 3]; 88];
    let ang = state.angle * PI / 180.0;
    let sens = state.sensitivity.max(0.05);
    let motion = MusicMotion::from_audio(state, audio, sec);

    // 音频效果：先过灵敏度 / 噪声门 / pow（Hive 的预处理），并推进渲染器跨帧状态。
    let mut vb = [0f32; BAND_COUNT];
    let mut beat = 0f32;
    if audio_mode {
        for i in 0..BAND_COUNT {
            vb[i] = gate_band(audio.bands[i], sens);
        }
        // 节拍：旧脉冲与连续节拍强度取大，再乘用户节拍灵敏度；触发烟花看原始上升沿
        // （避免调低灵敏度后完全不再触发），新风格直接消费共享 motion。
        beat = motion.beat;
        let raw_beat = audio.beat.max(audio.beat_strength).clamp(0.0, 1.0);
        let dt = match fx.last_sec {
            Some(t) => (sec - t).clamp(0.0, 0.1),
            None => 0.0,
        };
        fx.last_sec = Some(sec);
        // 节拍上升沿 → 触发一次烟花爆发；连续强度回落比旧脉冲慢，所以只在跨过 0.45 时触发。
        if raw_beat > 0.45 && fx.prev_beat <= 0.45 {
            fx.burst_e = 1.0;
            fx.burst_r = 0.0;
        }
        fx.prev_beat = raw_beat;
        let spd = state.expansion_speed.max(0.05);
        let bass_e = audio.bass.clamp(0.0, 1.0);
        fx.burst_r = (fx.burst_r
            + dt
                * (0.50 + 0.65 * bass_e + 0.42 * motion.response + 0.30 * motion.impact)
                * spd
                * 1.35)
            .min(1.7);
        fx.burst_e *= (-dt / (0.34 + 0.08 * motion.impact)).exp();
        if fx.burst_e < 0.004 {
            fx.burst_e = 0.0;
        }
        fx.star_phase += dt * (motion.speed_factor * 1.1 + 0.35 * beat + 0.55 * motion.energy);
    }

    for (led, pos) in positions.iter().enumerate() {
        let Some((u, v)) = pos else { continue };
        let (u, v) = (*u, *v);
        let c: [f32; 3];
        match state.effect {
            EffectKind::Solid => c = state.color.map(|v| v as f32),
            EffectKind::Gradient => {
                // 起点 → 终点的投影：0° 时 t=u、90° 时 t=v，正好用满 0..1；
                // 旧公式多乘了一层 0.5，导致两端纯色永远到不了（只用到 25%–75% 附近）。
                let t = (0.5 + ang.cos() * (u - 0.5) + ang.sin() * (v - 0.5)).clamp(0.0, 1.0);
                c = mix(state.from, state.to, t);
            }
            EffectKind::Paint => {
                let col = state.custom.get(led).copied().unwrap_or([0, 0, 0]);
                c = col.map(|v| v as f32);
            }
            EffectKind::Wave => {
                let t = 0.5 + 0.5 * (u * PI * 4.0 - sec * state.speed * 2.2).sin();
                c = state.color.map(|v| v as f32 * t);
            }
            EffectKind::Breath => {
                let t = 0.06 + 0.94 * (0.5 + 0.5 * (sec * state.speed * 1.6 - PI / 2.0).sin());
                c = state.color.map(|v| v as f32 * t);
            }
            EffectKind::Rainbow => {
                let t = 0.75 + 0.25 * (sec * 2.0 + v * 3.0).sin();
                c = hsl(u * 300.0 + sec * state.speed * 70.0, 1.0, 0.5).map(|n| n * t);
            }
            EffectKind::Ripple => {
                let d = ((u - 0.5).powi(2) + ((v - 0.5) * 0.6).powi(2)).sqrt();
                let t = (d * 9.0 - sec * state.speed * 3.0).sin().max(0.0).powi(3);
                c = state.color.map(|v| v as f32 * t);
            }
            EffectKind::Sparkle => {
                // 速度缩放整条时间轴：speed=1 时与旧观感逐字节一致。
                let ts = sec * state.speed;
                let n = ((led as f32 * 12.9898 + ts * 3.7).sin() * 43758.5453).fract().abs();
                let t = ((n * 17.0 + ts * 2.0).sin() * 0.5 + 0.5).powf(7.0);
                c = hsl((led as f32 * 37.0) % 360.0, 1.0, 0.55).map(|n| n * t);
            }
            EffectKind::RhythmSpectrum => {
                let e = band_at(u, &vb);
                let bar = match state.direction {
                    1 => ((e - v) / 0.10 + 0.18).clamp(0.0, 1.0),
                    2 => ((e - (v - 0.5).abs() * 2.0) / 0.10 + 0.18).clamp(0.0, 1.0),
                    _ => ((v - (1.0 - e)) / 0.10 + 0.18).clamp(0.0, 1.0),
                };
                // 柱顶亮帽：让柱高边界更清楚（Hive 的频谱柱是硬边 + 亮顶）。
                let cap_y = match state.direction {
                    1 => e,
                    2 => -1.0,
                    _ => 1.0 - e,
                };
                let cap = if cap_y >= 0.0 && e > 0.02 {
                    (-((v - cap_y) / 0.035).powi(2)).exp()
                } else {
                    0.0
                };
                let inten =
                    (bar * (0.82 + 0.48 * beat + 0.10 * motion.energy) + 0.06 * e + 0.55 * cap)
                        .min(1.38);
                // 配色（Hive 原色）：沿 x 由起点→终点渐变 —— 低频段（左）是一种颜色、高频段（右）是另一种；
                // 随音乐起伏的是各频段的柱高，哪段响哪段的颜色就亮起来。
                let col = mix(state.from, state.to, u);
                c = col.map(|n| n * audio_shape(inten));
            }
            EffectKind::RadialSpread => {
                let dx = u - 0.5;
                let dy = (v - 0.5) * 0.48;
                let dist = (dx * dx + dy * dy).sqrt();
                let range = state.expansion_range.clamp(0.2, 2.0);
                // 归一化半径 k：键盘中心 0，最远灯位约 1。
                let k = (dist / 0.556).clamp(0.0, 1.25);
                // 响应半径由 2 秒相对音量（response）与瞬时冲击决定；范围滑块扩大覆盖。
                let reach = ((0.10 + motion.response * 0.90 + motion.impact * 0.08) * range)
                    .clamp(0.08, 1.18)
                    * motion.expansion_scale;
                let r = (k / reach).clamp(0.0, 1.0);
                let inside = (1.0 - k / reach).clamp(0.0, 1.0);
                // M HUB 的 ring 相位：半径每 3.4 个单位一圈，ripple_travel 让波纹从中心向外走；
                // expansion_speed 仍由本客户端的「扩散速度」滑块控制。
                let travel = motion.ripple_travel * state.expansion_speed.clamp(0.2, 3.0);
                let phase = (k * 3.4 - travel).rem_euclid(1.0);
                let edge_d = phase.min(1.0 - phase);
                let ring_width = 0.060 + motion.response * 0.115 + motion.impact * 0.060;
                let ring = (1.0 - edge_d / ring_width).clamp(0.0, 1.0).powf(1.8);
                // 外沿高光：扩散到达最远处时勾一圈前缘，让鼓点“推出去”更明确。
                let front = (-((k - reach) / 0.055).powi(2)).exp() * (0.25 + 0.75 * motion.impact);
                let e = band_at((k * 0.9).clamp(0.0, 0.999), &vb);
                let body = inside * inside * (0.15 + 0.24 * motion.energy + 0.10 * motion.response);
                let wave = ring * inside * (0.62 + 0.80 * e) * (0.52 + 0.72 * motion.impact);
                let inten = (body * (0.55 + 0.65 * e)
                    + wave
                    + front * (0.42 + 0.42 * e))
                    .clamp(0.0, 1.46);
                // 4 色调色板按归一化半径铺设（默认红→紫→黄→绿），流动时相位缓移，
                // 但每个半径位置始终有稳定的色区，亮环走过时像能量波。
                let col = palette_at(&state.palette, r * 1.55 + travel * 0.04);
                c = col.map(|n| n * audio_shape(inten));
            }
            EffectKind::FireworkBurst => {
                let dx = u - 0.5;
                let dy = (v - 0.5) * 0.48;
                let d = ((dx * dx + dy * dy).sqrt() / 0.56).clamp(0.0, 1.2);
                let r = (fx.burst_r * state.radius_scale.clamp(0.05, 2.0)).clamp(0.0, 1.7);
                // 窄高斯主环 + 内圈副环 + 中心白色高光（Hive 的 BeatCircle）。
                let ring = (-((d - r) / 0.11).powi(2)).exp() * fx.burst_e;
                let ring2 = (-((d - r * 0.62) / 0.16).powi(2)).exp() * fx.burst_e * 0.45;
                let spot = (-(d / 0.12).powi(2)).exp() * fx.burst_e;
                let e = band_at(d.min(0.999), &vb);
                let base = e * 0.22 * (0.48 + 0.42 * beat + 0.22 * motion.energy);
                let inten = (ring * (1.12 + 0.32 * motion.impact)
                    + ring2 * (0.75 + 0.30 * motion.response)
                    + spot * (1.05 + 0.22 * motion.energy)
                    + base)
                    .clamp(0.0, 1.48);
                // 配色（Hive 原色）：主环沿方位角在起点色↔终点色间过渡（默认 橙→白），
                // 扩散半径变大时颜色相位跟着转；中心白热高光保持纯白。
                let ang = dy.atan2(dx);
                let t = (0.5 + 0.5 * (ang + fx.burst_r * 2.4).cos()).clamp(0.0, 1.0);
                let ring_col = mix(state.from, state.to, t);
                let w = ((spot * 1.1) / (inten + 1e-4)).clamp(0.0, 1.0) * 0.92;
                let col = mix_f32(ring_col, [255.0, 255.0, 255.0], w);
                c = col.map(|n| n * audio_shape(inten));
            }
            EffectKind::StarlightPulse => {
                let dx = u - 0.5;
                let dy = (v - 0.5) * 0.48;
                let d = ((dx * dx + dy * dy).sqrt() / 0.56).clamp(0.0, 1.0);
                let ang = dy.atan2(dx);
                let k = state.petal_count.round().clamp(2.0, 16.0);
                let wave = (ang * k + fx.star_phase).cos();
                // 八瓣主星芒之外叠一个旋转的次星芒，能量高时内层副瓣更明显；
                // response 决定星芒伸出的长度，beat 驱动旋转与亮度。
                let reach = (0.64 + 0.36 * motion.response).clamp(0.58, 1.0);
                let radial = (1.0 - (d / reach).powf(2.0)).clamp(0.0, 1.0);
                let petals = wave.max(0.0).powf(1.16).sqrt() * radial.sqrt();
                let counter = (-(ang * (k * 0.5) - fx.star_phase * 0.72)).cos().max(0.0).powf(6.0)
                    * radial
                    * (0.16 + 0.34 * motion.energy + 0.28 * motion.impact);
                let halo = ((ang * (k + 1.0) + fx.star_phase * 0.55 - motion.star_rotation)
                    .cos()
                    .max(0.0))
                .powf(8.0)
                    * radial
                    * (0.08 + 0.16 * motion.pulse + 0.20 * motion.impact);
                let e = band_at((d * 0.99).clamp(0.0, 0.999), &vb);
                let inten = (petals
                    * (0.58 + 0.86 * e)
                    * (1.05 + 0.28 * motion.response)
                    * (0.68 + 0.44 * beat + 0.16 * motion.energy)
                    + counter * (0.52 + 0.60 * e)
                    + halo * (0.45 + 0.45 * e)
                    + 0.10 * e * radial
                    + 0.20 * motion.impact * petals)
                    .clamp(0.0, 1.48);
                // 配色（Hive 原色）：花瓣在起点色↔终点色间交替（默认 蓝↔红）；花瓣随 `star_phase` 旋转，
                // 每颗键的颜色也就跟着从蓝到红来回扫。
                let col = mix(state.from, state.to, (0.5 + 0.5 * wave).clamp(0.0, 1.0));
                c = col.map(|n| n * audio_shape(inten));
            }
            EffectKind::BassTiles => {
                // 8 列 × 3 行：上排读低频、中排读中频、下排读高频（32 段按 24% / 38% / 38% 归一）。
                // 每列像一块独立灯砖，能量从当前频段读出；一个扫过 8 列的头带来追逐高亮。
                let uc = u.clamp(0.0, 0.99999);
                let vc = v.clamp(0.0, 0.99999);
                let colf = uc * 8.0;
                let col = (colf.floor() as usize).min(7);
                let rowf = vc * 3.0;
                let row = (rowf.floor() as usize).min(2);
                let fx = colf - col as f32;
                let fy = rowf - row as f32;
                let bass = band_slice_avg(&vb, 0, 8);
                let mid = band_slice_avg(&vb, 8, 20);
                let treble = band_slice_avg(&vb, 20, BAND_COUNT);
                let levels = [bass, mid, treble];
                let lv = levels[row];
                // 灯砖之间留出硬边暗缝；内部做很轻的斜角浮雕，避免整行糊成一片。
                let edge_x = (fx - 0.5).abs() * 2.0;
                let edge_y = (fy - 0.5).abs() * 2.0;
                let gap = edge_x > 0.88 || edge_y > 0.82;
                let bevel = (1.0 - 0.22 * edge_y.powi(4)) * (1.0 - 0.12 * edge_x.powi(4));
                // 扫描头按 260ms 一列的速度跑过；速度滑块直接缩放。
                let sweep_pos = (motion.animation_time_ms / 260.0).rem_euclid(8.0);
                let raw_d = (col as f32 - sweep_pos).rem_euclid(8.0);
                let col_dist = raw_d.min(8.0 - raw_d);
                let sweep = (-(col_dist / 1.10).powi(2)).exp();
                let tile = 0.22 + lv * 0.92 + motion.energy * 0.14 + motion.response * 0.12;
                let row_beat = (0.38 - row as f32 * 0.045) * (0.52 + 0.48 * lv);
                let scan = sweep * (0.20 + 0.32 * lv + 0.10 * motion.energy);
                let inten = ((tile + motion.beat * row_beat + scan + motion.impact * lv * 0.14)
                    * bevel
                    * if gap { 0.055 } else { 1.0 })
                    .clamp(0.0, 1.48);
                let t = (col as f32 / 7.0 * 0.68 + row as f32 * 0.14 + motion.flow_travel * 0.16)
                    .rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::Spotlights => {
                // 舞台编排：两束从顶部落下的追光按慢相位左右摇，bass 推宽、拍点提亮；
                // 底部椭圆是地面铺光。重叠区域自然相加，再从 sRGB 输出端统一压缩。
                let bass = band_slice_avg(&vb, 0, 8);
                let treble = band_slice_avg(&vb, 20, BAND_COUNT);
                let y = ((v - 0.02) / 0.86).clamp(0.0, 1.12);
                let fade_y = (1.13 - y).clamp(0.0, 1.0);
                let sway = (motion.animation_time_ms / 720.0).sin() * 0.12
                    + bass * 0.06 * motion.response;
                let center_l = 0.15 + y * 0.35 + sway * (0.25 + 0.75 * y);
                let center_r = 1.0 - center_l;
                let spread = 0.055 + y * 0.265 + motion.impact * 0.040;
                let left = (1.0 - (u - center_l).abs() / spread).clamp(0.0, 1.0);
                let right = (1.0 - (u - center_r).abs() / spread).clamp(0.0, 1.0);
                let beam_gain = (0.68
                    + motion.response * 0.46
                    + motion.beat * 0.48
                    + motion.energy * 0.22)
                    * if motion.active { 1.0 } else { 0.55 };
                let beam_fade = fade_y * (1.0 - 0.12 * y);
                let left_i = left.powf(1.28)
                    * beam_gain
                    * (0.84 + bass * 0.26)
                    * beam_fade
                    * (0.90 + 0.24 * motion.impact);
                let right_i = right.powf(1.28)
                    * beam_gain
                    * (0.84 + treble * 0.32)
                    * beam_fade
                    * (0.90 + 0.24 * motion.impact);
                // 地面椭圆光斑：位置/半径随响应略扩张，拍点闪白。
                let floor_x = (u - 0.5) / (0.22 + 0.04 * motion.impact);
                let floor_y = (v - 0.86) / (0.055 + 0.018 * motion.response);
                let floor = (-(floor_x * floor_x + floor_y * floor_y)).exp()
                    * (0.36 + 0.55 * motion.beat + 0.22 * motion.response);
                let ambient = 0.032
                    + 0.022 * motion.energy
                    + 0.014 * motion.response
                    + 0.012 * motion.pulse;
                // 两束光各用起点/终点色，沿高度只向白色提亮，不互相插值成中性灰：
                // 蓝→暖金这类互补渐变的中点会变灰，但两盏独立追光应始终保留各自色相。
                let from_f = state.from.map(|n| n as f32);
                let to_f = state.to.map(|n| n as f32);
                let lift = (0.04 + 0.15 * y).clamp(0.0, 0.22);
                let left_col = mix_f32(from_f, [255.0, 255.0, 255.0], lift);
                let right_col = mix_f32(to_f, [255.0, 255.0, 255.0], lift);
                let floor_col = mix_f32(to_f, [255.0, 255.0, 255.0], 0.20 + 0.08 * motion.impact);
                // 两束光不是把 RGB 直接相加（蓝+暖金会叠成灰白）：先按强度合成一个标量，
                // 颜色取更强的那束光；两束同时覆盖时只额外叠很轻的亮度，保留主光束色相。
                let beam_sum = left_i.max(right_i) + left_i.min(right_i) * 0.30;
                let side_col = if u < 0.5 { left_col } else { right_col };
                let beam_col = if left_i.max(right_i) > 0.006 {
                    if left_i >= right_i { left_col } else { right_col }
                } else {
                    side_col
                };
                let total = beam_sum + floor * 0.90;
                let floor_mix = (floor * 0.90 / (total + 0.18)).clamp(0.0, 0.72);
                let col_rgb = mix_f32(beam_col, floor_col, floor_mix);
                let shade = audio_shape((ambient + total).clamp(0.0, 1.55));
                c = col_rgb.map(|n| n * shade);
            }
            EffectKind::NeonMatrix => {
                // 18×12 像素灯格：格子沿流相位纵向滚动，每个格子用确定性的时间相位闪烁；
                // 亮格按列读取频谱，暗格留一点余辉。与音频信号联动的是整体能量/冲击，不是随机噪声。
                let cols = 18usize;
                let rows = 12i32;
                let ucp = u.clamp(0.0, 0.99999) * cols as f32;
                let cu = (ucp.floor() as usize).min(cols - 1);
                let cf = ucp - cu as f32;
                let rp = v.clamp(0.0, 0.99999) * rows as f32
                    + motion.flow_travel * rows as f32 * 1.55;
                let cr_floor = rp.floor() as i32;
                let cr = cr_floor.rem_euclid(rows) as usize;
                let rf = rp - rp.floor();
                let margin = (0.085..=0.915).contains(&cf) && (0.14..=0.86).contains(&rf);
                let cell_hash =
                    (cu as f32 * 0.370 + cr as f32 * 0.230 + 0.17).rem_euclid(1.0);
                let phase =
                    (cell_hash + motion.animation_time_ms / 2400.0).rem_euclid(1.0);
                let lit = phase > 0.24;
                let e = band_at(cu as f32 / (cols - 1) as f32, &vb);
                let level = if lit {
                    0.31 + e * 0.50 + motion.energy * 0.20 + motion.response * 0.18
                        + motion.impact * (0.22 + 0.20 * cell_hash)
                        + motion.beat * 0.14
                } else {
                    0.085 + e * 0.11
                };
                let ex = (cf - 0.5).abs() * 2.0;
                let ey = (rf - 0.5).abs() * 2.0;
                let bevel = (1.0 - 0.20 * ey.powi(4)) * (1.0 - 0.10 * ex.powi(4));
                let inten = (if margin { level * bevel } else { 0.035 }).clamp(0.0, 1.48);
                let t = (cu as f32 / (cols - 1) as f32 * 0.72
                    + cr as f32 / rows as f32 * 0.20
                    + motion.flow_travel * 0.16)
                    .rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::HeartPulse => {
                // 心形不是像素图标：用两段三次 Bézier 拼出 129 点轮廓，灯位落在外形内部才点亮。
                // 映射沿用 M HUB 的比例：minDim 的 72% 作 150 单位参考尺寸，垂直上移 8%。
                let f = motion.response.max(motion.beat * 0.95);
                let heart_scale = if motion.active {
                    0.50
                        + (f - f * (1.0 - f) * 0.4 * (1.0 - motion.pulse)).clamp(0.0, 1.0) * 0.82
                } else {
                    0.96 + motion.pulse * 0.08
                };
                let min_dim = 0.48f32;
                let scale = min_dim * 0.72 / 150.0 * heart_scale;
                let lx = (u - 0.5) / scale;
                let ly = ((v - 0.5) * min_dim + min_dim * 0.08) / scale;
                if point_in_polygon(lx, ly, heart_outline()) {
                    let grad = (((lx - 0.0).powi(2) + (ly - 30.0).powi(2)).sqrt() / 48.0)
                        .clamp(0.0, 1.0);
                    let hot = (1.0 - grad).powf(0.6);
                    let inten = (0.66 + 0.32 * hot + 0.20 * motion.impact + 0.07 * motion.energy)
                        .clamp(0.0, 1.38);
                    let col_rgb = mix(state.from, state.to, grad);
                    c = col_rgb.map(|n| n * audio_shape(inten));
                } else {
                    c = [0.0, 0.0, 0.0];
                }
            }
            EffectKind::ConcentricRipple => {
                // 同心声波：3.4 圈/半径单位的细环随 ripple_travel 向外推进；response 决定线宽，
                // impact 决定环与中心亮斑的强度。键盘用 0.48 的纵向比例把压扁的坐标还原成近圆。
                let dx = u - 0.5;
                let dy = (v - 0.5) * 0.48;
                let k = ((dx * dx + dy * dy).sqrt() / 0.556).clamp(0.0, 1.30);
                let travel = motion.ripple_travel;
                let phase = (k * 3.4 - travel).rem_euclid(1.0);
                let edge_d = phase.min(1.0 - phase);
                let width = 0.042 + motion.response * 0.046 + motion.impact * 0.034;
                let ring = (1.0 - edge_d / width).clamp(0.0, 1.0).powf(1.8);
                let centre = (1.0 - k / (0.10 + motion.response * 0.22)).clamp(0.0, 1.0)
                    * (0.34 + 0.66 * motion.impact);
                let inten = (ring * (0.58 + 0.62 * motion.impact) + centre).clamp(0.0, 1.38);
                let t = (k + travel * 0.125).rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::SoundWings => {
                // 两条关于 x 轴对称的翼形曲线 y=±sin(x·2.2π-T)·amp；response/impact 决定
                // 振幅与线宽，flow_travel 决定沿翼展方向的色彩相位。
                let x = (u - 0.5) * 2.0;
                let y = (v - 0.5) * 2.0;
                let phase = motion.animation_time_ms / 900.0 + motion.impact * 0.8;
                let amp = 0.28 + motion.response * 0.25 + motion.impact * 0.22;
                let line = (x * PI * 2.2 - phase).sin() * amp;
                let dist = (y - line).abs().min((y + line).abs());
                let thickness = 0.105 + motion.response * 0.085 + motion.impact * 0.060;
                let core = (1.0 - dist / thickness).clamp(0.0, 1.0).powf(1.25);
                let edge = (1.08 - x.abs() * 0.28).clamp(0.0, 1.0);
                let haze = (1.0 - dist / (thickness * 3.0)).clamp(0.0, 1.0).powf(2.0) * edge
                    * (0.080 + 0.060 * motion.energy);
                let inten = (core * edge * (0.64 + 0.84 * motion.impact) + haze).clamp(0.0, 1.46);
                let t = ((x + 1.0) * 0.5 - motion.flow_travel).rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::LightningBolt => {
                // 主闪线由 19/47/91 三层正弦叠加成锯齿，副闪线向右下再分叉；
                // M HUB 的线宽是像素级 0.006~0.018，88 灯位离散采样时加宽到约 0.035~0.085。
                let time = motion.animation_time_ms / 260.0;
                let mainline = 0.5
                    + (u * 19.0 + time * 1.73).sin() * 0.085
                    + (u * 47.0 - time * 0.91).sin() * 0.045
                    + (u * 91.0 + time * 2.17).sin() * 0.018;
                let secondary = mainline + (u * 13.0 + time).sin() * 0.11 + 0.12;
                let strength = (0.08 + motion.impact * 0.92).clamp(0.08, 1.0);
                let half_w = 0.044 + strength * 0.072;
                let core = (1.0 - (v - mainline).abs() / half_w)
                    .clamp(0.0, 1.0)
                    .powf(1.2);
                let halo = (1.0 - (v - mainline).abs() / (half_w * 2.8)).clamp(0.0, 1.0) * 0.32;
                let branch = if (0.36..0.82).contains(&u) {
                    (1.0 - (v - secondary).abs() / (half_w * 0.72))
                        .clamp(0.0, 1.0)
                        .powf(1.35)
                } else {
                    0.0
                };
                let base = 0.030 + 0.020 * motion.energy;
                let inten = ((core + halo + branch * 0.82) * strength + base).clamp(0.0, 1.48);
                let t = (u + time * 0.035).rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                let col_rgb = mix_f32(
                    col_rgb,
                    [255.0, 255.0, 255.0],
                    (core * strength * 0.35).clamp(0.0, 0.42),
                );
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::LaserBeams => {
                // 四个基准角 [0.42,-0.58,1.04,-1.16] rad，分别按 sin(T·0.45+i·1.7)*0.22 摆动、
                // 法向偏移 sin(T+i·1.43)*0.23；灯位到四线的距离取最强的一束并选出其索引决定颜色。
                const ANGLES: [f32; 4] = [0.42, -0.58, 1.04, -1.16];
                let phase = motion.animation_time_ms / 820.0;
                let dx = u - 0.5;
                let dy = (v - 0.5) * 0.48;
                let half_w = 0.023 + motion.response * 0.031 + motion.impact * 0.024;
                let mut best = 0.0f32;
                let mut best_idx = 0usize;
                for (idx, base_angle) in ANGLES.iter().enumerate() {
                    let idx_f = idx as f32;
                    let angle = base_angle + (phase * 0.45 + idx_f * 1.7).sin() * 0.22;
                    let offset = (phase + idx_f * 1.43).sin() * 0.205;
                    let dist = (-angle.sin() * dx + angle.cos() * dy - offset).abs();
                    let core = (1.0 - dist / half_w).clamp(0.0, 1.0).powf(1.35);
                    let glow = (1.0 - dist / (half_w * 3.2)).clamp(0.0, 1.0).powf(1.8) * 0.25;
                    let beam = core + glow;
                    if beam > best {
                        best = beam;
                        best_idx = idx;
                    }
                }
                let gain = 0.58 + motion.response * 0.58 + motion.impact * 0.42;
                let base = 0.055 + 0.035 * motion.energy;
                let inten = (best * gain + base).clamp(0.0, 1.46);
                let t = (best_idx as f32 / ANGLES.len() as f32 + motion.flow_travel)
                    .rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                c = col_rgb.map(|n| n * audio_shape(inten));
            }
            EffectKind::NeonCity => {
                // 18 列楼群：每列高度由对应频段 + impact + 固定错落决定；楼体为底光，
                // 细长窗格随 flow_travel 向上滚动并受 impact 提亮。
                let cols = 18.0f32;
                let col_pos = u.clamp(0.0, 0.99999) * cols;
                let col = (col_pos.floor() as usize).min(17);
                let uf = col_pos - col as f32;
                let e = band_at(col as f32 / 17.0, &vb);
                let height = (0.16
                    + e * 0.56
                    + motion.impact * 0.16
                    + (col * 7 % 5) as f32 * 0.018)
                    .clamp(0.12, 0.94);
                let body = v >= 1.0 - height && (0.08..=0.92).contains(&uf);
                let window = body && (0.24..=0.76).contains(&uf) && {
                    let inside = ((1.0 - v) / height).clamp(0.0, 1.0);
                    let phase = (inside * 8.0 + motion.flow_travel * 1.6).rem_euclid(1.0);
                    (0.20..=0.62).contains(&phase)
                };
                if !body {
                    c = [0.0, 0.0, 0.0];
                } else {
                    let inten = if window {
                        0.98 + motion.impact * 0.20
                    } else {
                        0.30 + e * 0.20 + motion.impact * 0.22 + motion.energy * 0.08
                    };
                let t = (col as f32 / cols + (1.0 - v) * 0.35).rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                let col_rgb = if window {
                        mix_f32(col_rgb, [255.0, 255.0, 255.0], 0.30)
                } else {
                    col_rgb
                };
                    c = col_rgb.map(|n| n * audio_shape(inten.clamp(0.0, 1.44)));
                }
            }
            EffectKind::RhythmRunway => {
                // 消失点在键盘中线上方：v=.22 以下是远景，向上/下（视坐标）由 13 条透视射线
                // 与 7 道向观察者滚动的光条构成跑道；光条与射线取较亮者再叠地面余辉。
                if v <= 0.22 {
                    let glow = (1.0 - (u - 0.5).abs() * 1.8).clamp(0.0, 1.0);
                    let inten = 0.050 + 0.035 * motion.energy + glow * (0.08 + 0.10 * motion.impact);
                    let t = (motion.flow_travel + u * 0.25).rem_euclid(1.0);
                    let col_rgb = mix(state.from, state.to, t);
                    c = col_rgb.map(|n| n * audio_shape(inten.clamp(0.0, 1.2)));
                } else {
                    let depth = ((v - 0.22) / 0.78).clamp(0.0, 1.0);
                    let mut line = 0.0f32;
                    for ray in -6..=6 {
                        let ray_u = 0.5 + ray as f32 * 0.13 * depth;
                        let width = 0.018 + motion.impact * 0.014;
                        line = line.max((1.0 - (u - ray_u).abs() / width).clamp(0.0, 1.0));
                    }
                    let phase =
                        (depth * 7.0 - motion.flow_travel * 4.2 - motion.impact * 0.16).rem_euclid(1.0);
                    let stripe_d = phase.min(1.0 - phase);
                    let stripe = (1.0 - stripe_d / (0.095 + motion.impact * 0.062))
                        .clamp(0.0, 1.0);
                    let line_gain = line * (0.58 + motion.impact * 0.42);
                    let stripe_gain = stripe * (0.66 + motion.impact * 0.34);
                    let beam = line_gain.max(stripe_gain);
                    if beam > 0.012 {
                        let inten = (beam + 0.022 + 0.014 * motion.energy).clamp(0.0, 1.44);
                        let t = (depth + u * 0.25 - motion.flow_travel * 0.5).rem_euclid(1.0);
                        let col_rgb = mix(state.from, state.to, t);
                        c = col_rgb.map(|n| n * audio_shape(inten));
                    } else {
                        c = [0.0, 0.0, 0.0];
                    }
                }
            }
            EffectKind::LiquidMetal => {
                // 七颗光球各自用不同周期的 sin/cos 游走，bass/mid 扩大轨迹，
                // 每颗的半径读该位置的频段电平；取覆盖该灯位的最强场强，形成会融合的液面。
                let bass = band_slice_avg(&vb, 0, 8);
                let mid = band_slice_avg(&vb, 8, 20);
                let mut best = 0.0f32;
                let mut best_idx = 0usize;
                for idx in 0..7usize {
                    let fi = idx as f32;
                    let cx = 0.5
                        + (motion.animation_time_ms / (780.0 + fi * 37.0) + fi * 1.27).sin()
                            * (0.25 + bass * 0.10 + motion.impact * 0.08);
                    let cy = 0.5
                        + (motion.animation_time_ms / (920.0 + fi * 29.0) + fi * 1.73).cos()
                            * (0.42 + mid * 0.10 + motion.impact * 0.08);
                    let radius = (0.058 + band_at(fi / 6.0, &vb) * 0.090 + motion.impact * 0.060)
                        * (0.92 + 0.08 * motion.response);
                    let dx = u - cx;
                    let dy = (v - cy) * 0.48;
                    let field = (1.0 - (dx * dx + dy * dy).sqrt() / radius.max(0.02))
                        .clamp(0.0, 1.0);
                    if field > best {
                        best = field;
                        best_idx = idx;
                    }
                }
                if best <= 0.002 {
                    c = [0.0, 0.0, 0.0];
                } else {
                let core = best.powf(1.15) * (0.72 + 0.48 * motion.impact);
                let sheen = best.powi(4) * (0.22 + 0.28 * motion.energy + 0.18 * motion.response);
                let inten = (core + sheen).clamp(0.0, 1.46);
                let t = (best_idx as f32 / 7.0 + motion.flow_travel * 0.24).rem_euclid(1.0);
                let col_rgb = mix(state.from, state.to, t);
                let highlight = (sheen * 1.1 / (inten + 0.05)).clamp(0.0, 0.55);
                let col_rgb = mix_f32(col_rgb, [255.0, 255.0, 255.0], highlight);
                c = col_rgb.map(|n| n * audio_shape(inten));
                }
            }
            EffectKind::Image => {
                if let Some(media) = state.media.as_ref() {
                    let frame = media.frame_at(sec * state.speed);
                    let s = sample_frame(frame, u, v, state.scale);
                    let s = apply_saturation(s, state.saturation);
                    c = [s[0] as f32, s[1] as f32, s[2] as f32];
                } else {
                    let v0 = 20.0 + 12.0 * (0.5 + 0.5 * (sec * 1.4).sin());
                    c = [v0, v0, v0];
                }
            }
            EffectKind::Screen => {
                if let Some(cols) = screen {
                    let s = apply_saturation(cols[led], state.saturation);
                    c = [s[0] as f32, s[1] as f32, s[2] as f32];
                } else {
                    let v0 = 20.0 + 12.0 * (0.5 + 0.5 * (sec * 1.4).sin());
                    c = [v0, v0, v0];
                }
            }
        }
        out[led] = if audio_mode {
            // 音频效果输出端做 gamma 2.2（Hive 的 0.454545=1/2.2）：线性亮度转 sRGB，
            // 中间亮度被显著抬高，叠加上面的 pow(0.82) 曲线后不再整体发暗。
            [
                audio_out_channel(c[0], k),
                audio_out_channel(c[1], k),
                audio_out_channel(c[2], k),
            ]
        } else {
            [
                (c[0] * k).clamp(0.0, 255.0) as u8,
                (c[1] * k).clamp(0.0, 255.0) as u8,
                (c[2] * k).clamp(0.0, 255.0) as u8,
            ]
        };
    }
    out
}

/// 游戏事件叠层：整把键盘先亮成**纯事件色**（中心扩散环处再提亮到 100%、其余 80%），
/// 随进度 `t` 0→1 变暗，最后 30% 交叉淡回基础灯效。
///
/// 旧实现是 `base*(1-amt) + event*amt`（环外固定 30% 混合、衰减 `(1-t)^1.6`）：默认青→粉渐变
/// 底上红色事件会被混成灰蓝（左半 `#4C7A8F`）、半程就衰减到 ~10%，实测叠层颜色严重偏色；
/// 改为「先覆盖为事件原色再淡出」，叠层期间色相就是事件色本身（与界面图例一致）。
pub fn apply_overlay(
    leds: &mut [[u8; 3]; 88],
    positions: &[Option<(f32, f32)>],
    color: [u8; 3],
    t: f32,
) {
    let t = t.clamp(0.0, 1.0);
    let fade = 1.0 - t; // 事件色亮度包络：1 → 0
    let back = ((t - 0.70) / 0.30).clamp(0.0, 1.0); // 末段 30% 交叉淡回基础灯效
    for (led, pos) in positions.iter().enumerate() {
        let Some((u, v)) = pos else { continue };
        let dx = u - 0.5;
        let dy = (v - 0.5) * 0.5;
        let d = ((dx * dx + dy * dy).sqrt() / 0.56).clamp(0.0, 1.5);
        let ring = (-((d - t * 0.95) / 0.20).powi(2)).exp();
        let level = (0.80 + 0.20 * ring) * fade; // 环处 100%，其余 80%，都只是亮度变化、不改色相
        let ev = level * (1.0 - back); // 事件色占比（末段淡回基础灯效）
        let base = leds[led];
        leds[led] = [
            (base[0] as f32 * back + color[0] as f32 * ev).clamp(0.0, 255.0) as u8,
            (base[1] as f32 * back + color[1] as f32 * ev).clamp(0.0, 255.0) as u8,
            (base[2] as f32 * back + color[2] as f32 * ev).clamp(0.0, 255.0) as u8,
        ];
    }
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}
