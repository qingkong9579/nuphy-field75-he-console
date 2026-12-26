use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use rustfft::num_complex::Complex32;
use rustfft::{FftPlanner, Fft};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioMode {
    Mic,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSource {
    None,
    Mic,
    System,
    Demo,
}

impl AudioSource {
    pub fn label(self) -> &'static str {
        match self {
            AudioSource::None => "待命",
            AudioSource::Mic => "麦克风",
            AudioSource::System => "系统声音",
            AudioSource::Demo => "演示信号",
        }
    }
}

/// 一个可选音频设备；`is_default` 表示它当前就是系统默认设备。
#[derive(Clone, Debug)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// 列出输入（`input = true`，给麦克风用）或输出（`input = false`，给系统声音 loopback 用）设备。
/// 默认设备排在最前面；枚举失败时返回空列表（界面会退回到「跟随系统默认」）。
pub fn list_devices(input: bool) -> Vec<AudioDevice> {
    let host = cpal::default_host();
    let default_id = if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
    .and_then(|d| d.id().ok())
    .map(|id| id.to_string());
    let iter = if input {
        host.input_devices().map(|d| d.collect::<Vec<_>>())
    } else {
        host.output_devices().map(|d| d.collect::<Vec<_>>())
    };
    let mut devices = Vec::new();
    if let Ok(list) = iter {
        for d in list {
            let Ok(id) = d.id() else { continue };
            let id = id.to_string();
            let name = d
                .description()
                .map(|desc| desc.name().to_string())
                .unwrap_or_else(|_| "音频设备".to_string());
            let is_default = default_id.as_deref() == Some(id.as_str());
            devices.push(AudioDevice { id, name, is_default });
        }
    }
    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.cmp(&b.name))
    });
    devices
}

/// 对数频段数量（40 Hz–16 kHz）。对照 Hive：频谱是逐灯插值 + 灵敏度/门限/pow 压缩，
/// 16 段对低中频太粗、柱状图也太宽，这里取 32 段。
pub const BAND_COUNT: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct AudioFrame {
    /// 32 个对数频段的平滑幅度（AGC 归一化后的 0..1）：
    /// 渲染层再乘灵敏度做 `clamp(x·sens·1.4, 0, 1.4) → 门限 0.035 → pow(1.05)`（同 Hive）。
    pub bands: [f32; BAND_COUNT],
    pub level: f32,
    pub bass: f32,
    pub beat: f32,
    /// AGC 后的频谱平均能量（0..1），驱动整体亮度与调色板流动。
    pub energy: f32,
    /// AGC 前的活动能量（0..1）：用于检测活跃与计算上升通量，不被 AGC 慢衰减拖住。
    pub activity_energy: f32,
    /// 最近 2 秒内相对 Time-domain RMS 的起伏（0..1）：0=当前处于窗口低位，1=当前是窗口峰值。
    pub expansion_level: f32,
    /// 连续节拍强度（0..1）：活动能量的正向通量，快升慢落，不依赖固定阈值。
    pub beat_strength: f32,
    /// 音色代理：对数频带上的频谱质心（0 最暖暗、1 最明亮），约 1.2 秒平滑。
    pub brightness: f32,
    /// 音色代理：频带谱平坦度（0 强音调、接近 1 噪声/宽带质感），约 1.2 秒平滑。
    pub flatness: f32,
    /// 采集流仍在持续产出分析帧（打开麦克风/系统声音即 true；静音不会变 false）。
    pub active: bool,
    /// 最近 5 秒内活动能量曾超过门限（M HUB 的 isMusicActive）：决定待命动画与待命状态。
    pub music_active: bool,
    pub source: AudioSource,
}

impl Default for AudioFrame {
    fn default() -> Self {
        Self {
            bands: [0.0; BAND_COUNT],
            level: 0.0,
            bass: 0.0,
            beat: 0.0,
            energy: 0.0,
            activity_energy: 0.0,
            expansion_level: 0.0,
            beat_strength: 0.0,
            brightness: 0.0,
            flatness: 0.0,
            active: false,
            music_active: false,
            source: AudioSource::None,
        }
    }
}

pub struct AudioController {
    frame: Arc<Mutex<AudioFrame>>,
    /// 最近一次打开 / 使用音频流的错误；供界面显示，不再只写 stderr。
    last_error: Arc<Mutex<Option<String>>>,
    /// 实际在用的设备 id（可能在所选设备失效后回落到系统默认，和界面选择不同）。
    actual_device: Arc<Mutex<Option<String>>>,
    current: Mutex<Option<(Arc<AtomicBool>, JoinHandle<()>)>>,
}

impl AudioController {
    pub fn new() -> Self {
        Self {
            frame: Arc::new(Mutex::new(AudioFrame::default())),
            last_error: Arc::new(Mutex::new(None)),
            actual_device: Arc::new(Mutex::new(None)),
            current: Mutex::new(None),
        }
    }

    pub fn snapshot(&self) -> AudioFrame {
        *self.frame.lock().unwrap()
    }

    /// 最近一次音频流错误（打不开设备 / 流启动失败）；正常采集时为 None。
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }

    /// 当前音频流真正打开的 cpal 设备 id（用于发现“选中的设备已失效，回落到系统默认”）。
    pub fn active_device_id(&self) -> Option<String> {
        self.actual_device.lock().unwrap().clone()
    }

    /// `device_id` 为 `None` 时跟随系统默认设备；字符串是 `list_devices` 给出来的 id。
    pub fn start(&self, mode: AudioMode, device_id: Option<String>) {
        self.stop();
        *self.last_error.lock().unwrap() = None;
        *self.actual_device.lock().unwrap() = None;
        let stop = Arc::new(AtomicBool::new(false));
        let frame = self.frame.clone();
        let thread_stop = stop.clone();
        let last_error = self.last_error.clone();
        let actual_device = self.actual_device.clone();
        let handle = thread::spawn(move || {
            if let Err(e) = run_stream(
                mode,
                device_id,
                frame.clone(),
                thread_stop,
                last_error.clone(),
                actual_device,
            ) {
                eprintln!("audio stream error: {e}");
                *frame.lock().unwrap() = AudioFrame::default();
                *last_error.lock().unwrap() = Some(e);
            }
        });
        *self.current.lock().unwrap() = Some((stop, handle));
    }

    pub fn stop(&self) {
        // 等线程真正退出（最多一个 80ms 轮询周期），再清帧；
        // 否则旧流的回调可能在清帧之后又写回 active=true，界面会假装还在采集。
        let current = self.current.lock().unwrap().take();
        if let Some((stop, handle)) = current {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
        *self.frame.lock().unwrap() = AudioFrame::default();
        *self.last_error.lock().unwrap() = None;
        *self.actual_device.lock().unwrap() = None;
    }
}

struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    samples: VecDeque<f32>,
    last_analyze: Instant,
    sample_rate: f32,
    channels: usize,
    /// 频谱 AGC：全局峰值（每帧 ×0.994 缓慢回落）。
    peak: f32,
    /// 每频段 attack/release 指数平滑后的值（0..1）。
    bands_s: [f32; BAND_COUNT],
    /// 低频能量的慢均值（节拍自适应阈值用）。
    bass_avg: f32,
    last_bass: f32,
    last_beat: Instant,
    /// AGC 前的活动能量平滑 / 上一帧值：只用于连续节拍强度。
    activity_avg: f32,
    activity_prev: f32,
    beat_strength: f32,
    brightness_s: f32,
    flatness_s: f32,
    /// 最近一次活动能量超过最低门限（0.001）的时刻；5 秒静默后 active 自动退出。
    last_activity: Option<Instant>,
    /// 最近 2 秒内每帧时域 RMS，用于计算相对响度起伏（expansion_level）。
    expansion_window: VecDeque<(Instant, f32)>,
}

impl Analyzer {
    fn new(sample_rate: f32, channels: usize) -> Self {
        let size = 2048;
        let window = (0..size)
            .map(|i| 0.5 - 0.5 * ((2.0 * std::f32::consts::PI * i as f32) / (size - 1) as f32).cos())
            .collect();
        Self {
            fft: FftPlanner::<f32>::new().plan_fft_forward(size),
            window,
            samples: VecDeque::with_capacity(8192),
            last_analyze: Instant::now(),
            sample_rate,
            channels: channels.max(1),
            peak: 0.01,
            bands_s: [0.0; BAND_COUNT],
            bass_avg: 0.05,
            last_bass: 0.0,
            last_beat: Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now),
            activity_avg: 0.0,
            activity_prev: 0.0,
            beat_strength: 0.0,
            brightness_s: 0.0,
            flatness_s: 0.0,
            last_activity: None,
            expansion_window: VecDeque::with_capacity(80),
        }
    }

    fn push(&mut self, data: &[f32], frame: &Arc<Mutex<AudioFrame>>) {
        for chunk in data.chunks(self.channels) {
            let avg = chunk.iter().sum::<f32>() / chunk.len() as f32;
            self.samples.push_back(avg);
            if self.samples.len() > 8192 {
                self.samples.pop_front();
            }
        }
        if self.samples.len() < 2048 {
            return;
        }
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last_analyze).as_secs_f32();
        // 33 ms（约 30 Hz）一次，2048 点窗（44.1k 下 ~46 ms）有重叠，不会漏掉瞬态。
        if dt < 0.033 {
            return;
        }
        self.last_analyze = now;
        self.analyze(frame, dt.clamp(0.005, 0.2));
    }

    fn analyze(&mut self, frame: &Arc<Mutex<AudioFrame>>, dt: f32) {
        let size = 2048;
        let start = self.samples.len() - size;
        let mut buf: Vec<Complex32> = self
            .samples
            .iter()
            .skip(start)
            .zip(self.window.iter())
            .map(|(s, w)| Complex32::new(s * w, 0.0))
            .collect();
        let rms = (buf.iter().map(|c| c.re.abs().powi(2)).sum::<f32>() / size as f32).sqrt();
        self.fft.process(&mut buf);

        let bin_hz = self.sample_rate / size as f32;
        let mut raw = [0f32; BAND_COUNT];
        let min_f = 40.0f32;
        let max_f = 16000.0f32;
        let ratio = max_f / min_f;
        for i in 0..BAND_COUNT {
            let f0 = min_f * ratio.powf(i as f32 / BAND_COUNT as f32);
            let f1 = min_f * ratio.powf((i + 1) as f32 / BAND_COUNT as f32);
            let b0 = ((f0 / bin_hz).floor() as usize).clamp(1, size / 2 - 1);
            let b1 = ((f1 / bin_hz).ceil() as usize).clamp(b0 + 1, size / 2);
            let mut sum = 0.0;
            for b in b0..b1 {
                sum += buf[b].norm();
            }
            let avg = sum / (b1 - b0) as f32 / (size as f32 * 0.5);
            // 频谱倾斜补偿：同样宽度的对数带在高频能量本来就低，略抬一点。
            raw[i] = avg * (1.0 + 0.045 * i as f32);
        }

        // AGC：按全局峰值归一化（峰值每帧 ×0.994 缓慢回落）——安静的歌自动推大，
        // 大音量不削顶；Hive 的 `×灵敏度 → clamp 1.4 → pow 1.05` 在渲染层做。
        let peak_now = raw.iter().copied().fold(0f32, f32::max);
        self.peak = (self.peak * 0.994).max(peak_now).max(0.004);
        let mut norm = [0f32; BAND_COUNT];
        for i in 0..BAND_COUNT {
            // 相对峰值后再开平方：把 5%~20% 的弱频段抬到 0.2~0.45（Hive 输入不会这么暗）。
            norm[i] = (raw[i] / self.peak).clamp(0.0, 1.0).sqrt();
        }
        // 活动能量在 AGC 前计算：取相邻三段平滑后的原始幅度，不跟随后级 AGC 的 1.8s 衰减。
        // raw 的满幅基准与旧峰值归一化的输入一致，×8 让单音/稀疏频段在 32 段平均后
        // 仍能跨过活动阈值（阈值 0.001，数字静音/极低底噪仍保持 inactive）。
        let mut act_bins = [0f32; BAND_COUNT];
        for i in 0..BAND_COUNT {
            let left = raw[i.saturating_sub(1)];
            let right = raw[(i + 1).min(BAND_COUNT - 1)];
            act_bins[i] = ((raw[i] * 0.72 + left * 0.14 + right * 0.14) * 8.0).clamp(0.0, 1.0);
        }
        let activity_energy = act_bins.iter().sum::<f32>() / BAND_COUNT as f32;

        // 可解释的声音质感代理：只用现有 32 段 FFT，不额外占 GPU，也不冒充乐器识别。
        // 质心在 log-band 序号上做能量加权；平坦度是 raw 的几何均值 / 算术均值。
        // 静音时保持上一有效音色：否则 1e-9 下限会让 0 输入算出 1.0，被误报为满宽带噪声。
        if activity_energy > 0.001 {
            let raw_sum = raw.iter().sum::<f32>();
            if raw_sum > 1e-12 {
                let centroid = raw
                    .iter()
                    .enumerate()
                    .map(|(i, v)| i as f32 * *v)
                    .sum::<f32>()
                    / raw_sum;
                let brightness_now = (centroid / (BAND_COUNT - 1) as f32).clamp(0.0, 1.0);
                let arithmetic = raw_sum / BAND_COUNT as f32;
                let geometric = (raw
                    .iter()
                    .map(|v| v.max(1e-9).ln())
                    .sum::<f32>()
                    / BAND_COUNT as f32)
                    .exp();
                let flatness_now = (geometric / arithmetic.max(1e-12)).clamp(0.0, 1.0);
                let tone_k = 1.0 - (-dt / 1.2).exp();
                self.brightness_s += (brightness_now - self.brightness_s) * tone_k;
                self.flatness_s += (flatness_now - self.flatness_s) * tone_k;
            }
        }
        // 攻击 40 ms / 释放 220 ms 的帧率无关指数平滑（Hive 用 expm1 的同一思路）。
        for i in 0..BAND_COUNT {
            let target = norm[i];
            let tau = if target > self.bands_s[i] { 0.040 } else { 0.220 };
            let k = 1.0 - (-dt / tau).exp();
            self.bands_s[i] += (target - self.bands_s[i]) * k;
        }

        // 连续节拍强度：把原 60fps 下的帧系数换算成按 dt：平均 .82、回落 .58。
        let now = Instant::now();
        let frames = (dt * 60.0).clamp(0.25, 6.0);
        let avg_k = 1.0 - 0.82f32.powf(frames);
        let flux = (activity_energy - self.activity_prev.max(self.activity_avg)).max(0.0);
        self.activity_avg += (activity_energy - self.activity_avg) * avg_k;
        self.activity_prev = activity_energy;
        let strength_decay = 0.58f32.powf(frames);
        self.beat_strength = (flux * 6.4)
            .max(self.beat_strength * strength_decay)
            .clamp(0.0, 1.0);
        if activity_energy > 0.001 {
            self.last_activity = Some(now);
        }
        let music_active = self
            .last_activity
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5));

        // 2 秒窗口内的相对 RMS：恒定音量最终回到 0，底鼓/换段时会从 0 冲到 1。
        self.expansion_window.push_back((now, rms));
        while self
            .expansion_window
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_millis(2000))
        {
            self.expansion_window.pop_front();
        }
        let min_volume = self
            .expansion_window
            .iter()
            .map(|(_, v)| *v)
            .fold(f32::INFINITY, f32::min);
        let max_volume = self
            .expansion_window
            .iter()
            .map(|(_, v)| *v)
            .fold(f32::NEG_INFINITY, f32::max);
        let expansion_level = if max_volume - min_volume > 1e-5 {
            ((rms - min_volume) / (max_volume - min_volume)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let energy = (self.bands_s.iter().sum::<f32>() / BAND_COUNT as f32).clamp(0.0, 1.0);

        let level = (rms * 6.0).clamp(0.0, 1.0);
        let bass = (self.bands_s[..6].iter().sum::<f32>() / 6.0).clamp(0.0, 1.0);

        // 节拍：低频（40–123 Hz 六段）最大值的上升通量 + 自适应阈值（高过慢均值 18%），
        // 150 ms 不应期；命中后指数包络 τ=0.11 s。
        let bass_n = norm[..6].iter().copied().fold(0f32, f32::max);
        let flux = (bass_n - self.last_bass).max(0.0);
        self.last_bass = bass_n;
        self.bass_avg = self.bass_avg * 0.93 + bass_n * 0.07;
        if bass_n > self.bass_avg * 1.18
            && flux > 0.03
            && bass_n > 0.35
            && now.saturating_duration_since(self.last_beat) >= Duration::from_millis(150)
        {
            self.last_beat = now;
        }
        let since = now.saturating_duration_since(self.last_beat).as_secs_f32();
        let beat = if since < 0.30 { (-since / 0.11).exp() } else { 0.0 };

        let mut f = frame.lock().unwrap();
        f.bands = self.bands_s;
        f.level = level;
        f.bass = bass;
        f.beat = beat;
        f.energy = energy;
        f.activity_energy = activity_energy;
        f.expansion_level = expansion_level;
        f.beat_strength = self.beat_strength;
        f.brightness = self.brightness_s;
        f.flatness = self.flatness_s;
        f.active = true;
        f.music_active = music_active;
    }
}

/// 建一条流；同时返回 `rebuild` 标志：默认设备切换 / 设备被拔掉时回调会把它置 true，
/// 由 run_stream 的等待循环负责重建（重新取当前系统默认设备）。
fn build_stream(
    host: &cpal::Host,
    mode: AudioMode,
    device_id: Option<&str>,
    frame: &Arc<Mutex<AudioFrame>>,
    actual_device: &Arc<Mutex<Option<String>>>,
) -> Result<(cpal::Stream, Arc<AtomicBool>), String> {
    // 指定了设备就用它；设备被拔掉 / id 失效时回退到系统默认。
    let picked = device_id
        .and_then(|s| s.parse::<cpal::DeviceId>().ok())
        .and_then(|id| host.device_by_id(&id));
    if device_id.is_some() && picked.is_none() {
        eprintln!("[audio] 选中的设备已不可用，回退到系统默认设备");
    }
    let device = picked.or_else(|| match mode {
        AudioMode::Mic => host.default_input_device(),
        AudioMode::System => host.default_output_device(),
    });
    let device = device.ok_or_else(|| "没有可用的音频设备".to_string())?;
    let actual_id = device.id().ok().map(|id| id.to_string());

    let supported = match mode {
        AudioMode::Mic => device.default_input_config(),
        // WASAPI 会在输出设备上自动开启 loopback
        AudioMode::System => device.default_output_config(),
    }
    .map_err(|e| format!("读取音频格式失败：{e}"))?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let analyzer = Arc::new(Mutex::new(Analyzer::new(
        config.sample_rate as f32,
        config.channels as usize,
    )));

    // 先标记来源，界面立即显示「麦克风 / 系统声音」
    {
        let mut f = frame.lock().unwrap();
        f.active = true;
        f.source = match mode {
            AudioMode::Mic => AudioSource::Mic,
            AudioMode::System => AudioSource::System,
        };
    }

    let rebuild = Arc::new(AtomicBool::new(false));
    let err_fn = {
        let frame = frame.clone();
        let rebuild = rebuild.clone();
        move |e: cpal::Error| {
            // DeviceChanged：流已被后台自动改道，不需要重建，别把状态清掉。
            if e.kind() == cpal::ErrorKind::DeviceChanged {
                eprintln!("[audio] 路由已切换：{e}");
                return;
            }
            eprintln!("[audio] 流错误：{e}");
            // 默认设备切换（WASAPI 报 StreamInvalidated）或设备被拔掉：
            // 置位让等待循环重建，重建时重新解析默认设备 → 「跟随系统默认」。
            if matches!(
                e.kind(),
                cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable
            ) {
                *frame.lock().unwrap() = AudioFrame::default();
                rebuild.store(true, Ordering::Relaxed);
            }
        }
    };
    let stream = match sample_format {
        SampleFormat::F32 => {
            let a = analyzer.clone();
            let f = frame.clone();
            device.build_input_stream(
                config.clone(),
                move |data: &[f32], _| a.lock().unwrap().push(data, &f),
                err_fn,
                None,
            )
        }
        SampleFormat::I16 => {
            let a = analyzer.clone();
            let f = frame.clone();
            device.build_input_stream(
                config.clone(),
                move |data: &[i16], _| {
                    let v: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                    a.lock().unwrap().push(&v, &f);
                },
                err_fn,
                None,
            )
        }
        SampleFormat::U16 => {
            let a = analyzer.clone();
            let f = frame.clone();
            device.build_input_stream(
                config.clone(),
                move |data: &[u16], _| {
                    let v: Vec<f32> = data.iter().map(|s| (*s as f32 - 32768.0) / 32768.0).collect();
                    a.lock().unwrap().push(&v, &f);
                },
                err_fn,
                None,
            )
        }
        other => return Err(format!("不支持的采样格式：{other:?}")),
    }
    .map_err(|e| format!("创建音频流失败：{e}"))?;
    *actual_device.lock().unwrap() = actual_id;
    Ok((stream, rebuild))
}

fn run_stream(
    mode: AudioMode,
    device_id: Option<String>,
    frame: Arc<Mutex<AudioFrame>>,
    stop: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    actual_device: Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    let host = cpal::default_host();
    let mut failures = 0u32;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match build_stream(&host, mode, device_id.as_deref(), &frame, &actual_device) {
            Ok((stream, rebuild)) => {
                if let Err(e) = stream.play() {
                    drop(stream);
                    *actual_device.lock().unwrap() = None;
                    return Err(format!("启动音频流失败：{e}"));
                }
                *last_error.lock().unwrap() = None;
                failures = 0;
                while !stop.load(Ordering::Relaxed) && !rebuild.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(80));
                }
                drop(stream);
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                // 设备切换 / 拔出：停一小会儿再重建，避免设备枚举还没稳定时连撞。
                *frame.lock().unwrap() = AudioFrame::default();
                *actual_device.lock().unwrap() = None;
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                failures += 1;
                if failures == 1 {
                    eprintln!("audio stream error: {e}");
                }
                *last_error.lock().unwrap() = Some(e.clone());
                *actual_device.lock().unwrap() = None;
                *frame.lock().unwrap() = AudioFrame::default();
                if failures >= 40 {
                    return Err(e);
                }
                thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用合成波形替换采样窗口并直接跑一次 analyze（跳过真实时间里的 33 ms 节流）。
    fn run_window(
        an: &mut Analyzer,
        frame: &Arc<Mutex<AudioFrame>>,
        signal: &mut dyn FnMut(f32) -> f32,
        t0: f32,
        dt: f32,
    ) {
        let sr = an.sample_rate;
        let mut window = VecDeque::with_capacity(2048);
        for i in 0..2048 {
            window.push_back(signal(t0 + i as f32 / sr));
        }
        an.samples = window;
        an.analyze(frame, dt);
    }

    #[test]
    fn analyzer_bands_peak_near_sine_frequency() {
        let frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut an = Analyzer::new(48000.0, 1);
        let two_pi = std::f32::consts::TAU;
        // 500 Hz 正弦（振幅 0.4）跑 ~1.3 秒（40 帧 × 33 ms）让平滑收敛
        let mut t = 0f32;
        for _ in 0..40 {
            let mut signal = |time: f32| 0.4 * (two_pi * 500.0 * time).sin();
            run_window(&mut an, &frame, &mut signal, t, 0.033);
            t += 0.033;
        }
        let f = *frame.lock().unwrap();
        assert!(f.active);
        let expected =
            ((500.0f32 / 40.0).ln() / (16000.0f32 / 40.0).ln() * BAND_COUNT as f32) as usize;
        let (maxi, maxv) = f
            .bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        eprintln!(
            "sine 500Hz -> max band {maxi} = {maxv:.3} (expected ~{expected}); bands={:?}",
            &f.bands[..16]
        );
        assert!(maxi.abs_diff(expected) <= 1, "max band {maxi}, expected {expected}");
        assert!(f.bands[maxi] > 0.5, "band value {}", f.bands[maxi]);
        assert!(f.level > 0.05, "level {}", f.level);
    }

    #[test]
    fn timbre_proxies_distinguish_low_tone_from_broadband_noise() {
        let tone_frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut tone = Analyzer::new(48000.0, 1);
        let tau = std::f32::consts::TAU;
        let mut t = 0f32;
        for _ in 0..70 {
            let mut sig = |time: f32| 0.5 * (tau * 180.0 * time).sin();
            run_window(&mut tone, &tone_frame, &mut sig, t, 0.033);
            t += 0.033;
        }
        let a = *tone_frame.lock().unwrap();
        assert!(a.brightness > 0.05 && a.brightness < 0.45, "tone centroid {}", a.brightness);
        assert!(a.flatness < 0.12, "pure low tone should not look like broadband noise: {}", a.flatness);

        let noise_frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut noise = Analyzer::new(48000.0, 1);
        let mut t = 0f32;
        for _ in 0..70 {
            let mut sig = |time: f32| {
                let mut x = ((time * 48000.0) as u64).wrapping_mul(0x9e3779b97f4a7c15);
                x ^= x >> 29;
                x = x.wrapping_mul(0xbf58476d1ce4e5b9);
                ((x >> 40) as f32 / 16777216.0 * 2.0 - 1.0) * 0.35
            };
            run_window(&mut noise, &noise_frame, &mut sig, t, 0.033);
            t += 0.033;
        }
        let b = *noise_frame.lock().unwrap();
        assert!(b.brightness > a.brightness + 0.12, "noise centroid {} vs tone {}", b.brightness, a.brightness);
        assert!(b.flatness > a.flatness + 0.12, "noise flatness {} vs tone {}", b.flatness, a.flatness);
        assert!(b.flatness.is_finite() && b.brightness.is_finite());
    }

    #[test]
    fn timbre_proxies_hold_during_silence_instead_of_claiming_broadband_noise() {
        let frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut an = Analyzer::new(48000.0, 1);
        let tau = std::f32::consts::TAU;
        let mut t = 0f32;
        for _ in 0..70 {
            let mut signal = |time: f32| 0.5 * (tau * 180.0 * time).sin();
            run_window(&mut an, &frame, &mut signal, t, 0.033);
            t += 0.033;
        }
        let voiced = *frame.lock().unwrap();
        assert!(voiced.music_active, "有声音时应处于活动期");
        assert!(voiced.flatness < 0.12, "持续低音不应被判成宽带噪声: {}", voiced.flatness);

        for _ in 0..45 {
            let mut silence = |_time: f32| 0.0;
            run_window(&mut an, &frame, &mut silence, t, 0.033);
            t += 0.033;
        }
        let quiet = *frame.lock().unwrap();
        assert!(quiet.active, "采集流仍在产出帧");
        assert!(quiet.music_active, "1.5 秒静音尚未到 5 秒待命阈值");
        assert!(
            (quiet.flatness - voiced.flatness).abs() < 0.02,
            "静音应保持上一有效平坦度: before={}, after={}",
            voiced.flatness,
            quiet.flatness
        );
        assert!(
            (quiet.brightness - voiced.brightness).abs() < 0.02,
            "静音应保持上一有效亮度: before={}, after={}",
            voiced.brightness,
            quiet.brightness
        );
        assert!(quiet.flatness < 0.2, "静音不能被误报成宽带质感: {}", quiet.flatness);
    }

    #[test]
    fn analyzer_detects_bass_beats() {
        let frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut an = Analyzer::new(48000.0, 1);
        let two_pi = std::f32::consts::TAU;
        // 60 Hz 底鼓：每 0.5 s 一个 80 ms 脉冲（振幅 0.5），其余是弱底噪。
        let mut peak_beat = 0f32;
        let mut t = 0f32;
        for _ in 0..90 {
            let mut signal = |time: f32| {
                let phase = time.rem_euclid(0.5);
                let kick = if phase < 0.08 {
                    0.5 * (two_pi * 60.0 * time).sin()
                } else {
                    0.0
                };
                kick + 0.02 * (two_pi * 2000.0 * time).sin()
            };
            run_window(&mut an, &frame, &mut signal, t, 0.033);
            let f = *frame.lock().unwrap();
            peak_beat = peak_beat.max(f.beat);
            t += 0.033;
        }
        eprintln!("peak beat {peak_beat:.3}");
        assert!(peak_beat > 0.5, "no beat detected; peak={peak_beat}");
    }

    /// 近似真实音乐的合成信号（120 BPM 底鼓 + 和弦 + 沙锤噪声），
    /// 检查 AGC / 平滑后 32 段幅度的量级：多数频段应在 0.2~0.8，而不是被压成 0.1 以下。
    #[test]
    fn analyzer_music_like_signal_has_usable_levels() {
        let frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut an = Analyzer::new(48000.0, 1);
        let two_pi = std::f32::consts::TAU;
        let mut t = 0f32;
        let mut saw_beat = false;
        let mut mean_bands = 0f32;
        let mut samples = 0u32;
        let mut seed = 12345u32;
        for _ in 0..150 {
            let mut signal = |time: f32| {
                let kick_phase = time.rem_euclid(0.5);
                let kick = if kick_phase < 0.12 {
                    let mut k = 0.9 * (-kick_phase * 16.0).exp();
                    if kick_phase > 0.04 {
                        k *= 0.4;
                    }
                    k * (two_pi * (58.0 + 60.0 * (-kick_phase * 18.0).exp()) * time).sin()
                } else {
                    0.0
                };
                let chord = 0.10
                    * (two_pi * 220.0 * time).sin()
                    + 0.08 * (two_pi * 330.0 * time).sin()
                    + 0.07 * (two_pi * 440.0 * time).sin()
                    + 0.05 * (two_pi * 660.0 * time).sin();
                let hat_phase = time.rem_euclid(0.25);
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = ((seed >> 8) as f32 / 16777216.0) * 2.0 - 1.0;
                let hat = if hat_phase < 0.02 { 0.18 * noise } else { 0.0 };
                kick + chord + hat
            };
            run_window(&mut an, &frame, &mut signal, t, 0.033);
            let f = *frame.lock().unwrap();
            mean_bands += f.bands.iter().sum::<f32>() / BAND_COUNT as f32;
            samples += 1;
            if f.beat > 0.9 {
                saw_beat = true;
            }
            t += 0.033;
        }
        let mean = mean_bands / samples as f32;
        eprintln!("music-like: mean band={mean:.3}, beat={saw_beat} in {t:.1}s");
        assert!(mean > 0.15, "bands too dim: {mean}");
        assert!(saw_beat, "no beat detected on music-like signal");
    }

    #[test]
    fn semantic_signals_track_relative_volume_beat_strength_and_silence() {
        let frame = Arc::new(Mutex::new(AudioFrame::default()));
        let mut an = Analyzer::new(48000.0, 1);
        let two_pi = std::f32::consts::TAU;
        let mut t = 0f32;

        // 先建立 1 秒低音量稳态：频谱平滑收敛，2 秒窗口内还没有起伏。
        for _ in 0..30 {
            let mut quiet = |time: f32| 0.018 * (two_pi * 330.0 * time).sin();
            run_window(&mut an, &frame, &mut quiet, t, 0.033);
            t += 0.033;
        }
        let steady = *frame.lock().unwrap();
        assert!(steady.active && steady.music_active, "低音量稳态也应处于活动期");
        assert!(steady.expansion_level < 0.25, "恒定音量 response 应接近 0");
        assert!(steady.energy > 0.0 && steady.activity_energy > 0.0);

        // 突然加入低频鼓点：时域 RMS 相对 2 秒窗口冲到高位，连续节拍强度出现峰值。
        let mut peak_expansion = 0f32;
        let mut peak_strength = 0f32;
        let mut peak_energy = 0f32;
        for _ in 0..4 {
            let mut kick = |time: f32| {
                0.58 * (two_pi * 62.0 * time).sin() + 0.08 * (two_pi * 440.0 * time).sin()
            };
            run_window(&mut an, &frame, &mut kick, t, 0.033);
            t += 0.033;
            let f = *frame.lock().unwrap();
            peak_expansion = peak_expansion.max(f.expansion_level);
            peak_strength = peak_strength.max(f.beat_strength);
            peak_energy = peak_energy.max(f.energy);
        }
        assert!(peak_expansion > 0.55, "鼓点应推高 expansion_level: {peak_expansion}");
        assert!(peak_strength > 0.25, "鼓点应推高连续 beat_strength: {peak_strength}");
        assert!(peak_energy > steady.energy, "鼓点应提高 AGC 后的 energy");

        // 回到安静：连续强度不是硬阈值开关，会随帧衰减；相对 RMS 也回落到窗口低位。
        let mut last_strength = peak_strength;
        for _ in 0..14 {
            let mut quiet = |time: f32| 0.018 * (two_pi * 330.0 * time).sin();
            run_window(&mut an, &frame, &mut quiet, t, 0.033);
            t += 0.033;
            last_strength = frame.lock().unwrap().beat_strength;
        }
        assert!(last_strength < peak_strength * 0.55, "节拍强度应回落: {last_strength}");
        assert!(frame.lock().unwrap().expansion_level < 0.35);

        // 5 秒静默后自动退出活动期；再来信号会重新进入。
        an.last_activity = Some(Instant::now() - Duration::from_secs(6));
        let mut silence = |_time: f32| 0.0;
        run_window(&mut an, &frame, &mut silence, t, 0.033);
        let silent = *frame.lock().unwrap();
        assert!(silent.active, "采集流仍在产出帧");
        assert!(!silent.music_active, "静默超时应退出 music_active 待命");
        t += 0.033;
        let mut again = |time: f32| 0.30 * (two_pi * 440.0 * time).sin();
        run_window(&mut an, &frame, &mut again, t, 0.033);
        assert!(frame.lock().unwrap().music_active, "新信号应恢复 music_active");
    }
}
