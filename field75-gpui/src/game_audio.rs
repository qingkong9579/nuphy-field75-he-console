//! 游戏模式用的常驻系统音频采集（WASAPI loopback），给三角洲行动的 `rare_loot.onnx` 用。
//!
//! 和音乐律动页的音频采集互相独立：另开一条 loopback 流（WASAPI shared 模式允许多客户端），
//! 把输出设备采样混成单声道后保留最近约 2.4 秒，按需线性重采样到 16 kHz 取 2 秒窗口（32000 点）。
//! 混音按 Hive `rare_loot.json` 的 `stereo_mix = (L+R)/sqrt(2)`。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};

const TARGET_RATE: f32 = 16000.0;
const WINDOW_SECONDS: f32 = 2.0;

struct Ring {
    samples: VecDeque<f32>,
    rate: f32,
    capacity: usize,
}

impl Ring {
    fn push(&mut self, v: &[f32]) {
        self.samples.extend(v.iter().copied());
        while self.samples.len() > self.capacity {
            self.samples.pop_front();
        }
    }
}

/// 常驻的 16 kHz 单声道音频源。丢掉对象即关闭流。
pub struct GameAudioTap {
    ring: Arc<Mutex<Ring>>,
    dead: Arc<AtomicBool>,
    _stream: cpal::Stream,
}

fn mix_to_mono_interleaved(input: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return input.to_vec();
    }
    input
        .chunks_exact(channels)
        .map(|c| (c[0] + c[1]) * std::f32::consts::FRAC_1_SQRT_2)
        .collect()
}

impl GameAudioTap {
    /// 在默认输出设备上开一条 WASAPI loopback 抓音流。
    pub fn start() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "没有可用的输出音频设备".to_string())?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("读取系统音频格式失败：{e}"))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let rate = config.sample_rate as f32;
        let channels = config.channels;
        let cap = (rate * (WINDOW_SECONDS + 0.4)) as usize + 4096;
        let ring = Arc::new(Mutex::new(Ring {
            samples: VecDeque::with_capacity(cap),
            rate,
            capacity: cap,
        }));
        let dead = Arc::new(AtomicBool::new(false));
        let err_fn = {
            let dead = dead.clone();
            move |e: cpal::Error| {
                match e.kind() {
                    cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable => {
                        eprintln!("[vision-audio] 系统音频设备失效：{e}");
                        dead.store(true, Ordering::Relaxed);
                    }
                    cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::Xrun => {}
                    _ => {
                        static ONCE: AtomicBool = AtomicBool::new(false);
                        if !ONCE.swap(true, Ordering::Relaxed) {
                            eprintln!("[vision-audio] 系统音频流错误：{e}");
                        }
                    }
                }
            }
        };
        let ch = channels as usize;
        let stream = match sample_format {
            SampleFormat::F32 => {
                let ring = ring.clone();
                device.build_input_stream(
                    config,
                    move |data: &[f32], _| {
                        let mono = mix_to_mono_interleaved(data, ch);
                        ring.lock().unwrap().push(&mono);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => {
                let ring = ring.clone();
                device.build_input_stream(
                    config,
                    move |data: &[i16], _| {
                        let v: Vec<f32> = data.iter().map(|s| *s as f32 / 32768.0).collect();
                        let mono = mix_to_mono_interleaved(&v, ch);
                        ring.lock().unwrap().push(&mono);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let ring = ring.clone();
                device.build_input_stream(
                    config,
                    move |data: &[u16], _| {
                        let v: Vec<f32> = data.iter().map(|s| (*s as f32 - 32768.0) / 32768.0).collect();
                        let mono = mix_to_mono_interleaved(&v, ch);
                        ring.lock().unwrap().push(&mono);
                    },
                    err_fn,
                    None,
                )
            }
            other => return Err(format!("音频采样格式不支持：{other:?}")),
        }
        .map_err(|e| format!("创建系统音频流失败：{e}"))?;
        stream.play().map_err(|e| format!("启动系统音频流失败：{e}"))?;
        Ok(Self { ring, dead, _stream: stream })
    }

    pub fn is_dead(&self) -> bool {
        self.dead.load(Ordering::Relaxed)
    }

    /// 当前原生采样率环形缓冲里的样本数（诊断用）。
    #[allow(dead_code)]
    pub fn buffered(&self) -> usize {
        self.ring.lock().unwrap().samples.len()
    }

    /// 取最近 2 秒，线性重采样成 16 kHz / 32000 点；缓冲不足时返回 None。
    pub fn window_16k(&self) -> Option<Vec<f32>> {
        let ring = self.ring.lock().unwrap();
        let need = (ring.rate * WINDOW_SECONDS).ceil() as usize + 4;
        let n = ring.samples.len();
        if n < need {
            return None;
        }
        let take = (ring.rate * WINDOW_SECONDS).floor() as usize;
        let start = n - take;
        let span = (n - 1 - start).max(1) as f64;
        let out_len = 32000usize;
        let step = span / (out_len - 1) as f64;
        let mut out = Vec::with_capacity(out_len);
        for i in 0..out_len {
            let pos = i as f64 * step;
            let i0 = pos.floor() as usize;
            let frac = (pos - i0 as f64) as f32;
            let a = *ring.samples.get(start + i0).unwrap_or(&0.0);
            let b = *ring.samples.get(start + i0 + 1).unwrap_or(&a);
            out.push(a + (b - a) * frac);
        }
        let _ = TARGET_RATE;
        Some(out)
    }
}
