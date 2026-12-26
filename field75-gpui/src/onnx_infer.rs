//! ONNX Runtime 封装：直接加载从 MelGeek Hive 2.1.12 里解出来的模型（`assets/vision/models/`）。
//!
//! - `kill_detector.onnx`：VALORANT 击杀徽章 CNN（输入 `[batch,1,128,128]`，输出 `[batch,1]` 分数）。
//! - `valorant_hp_e2e.onnx`：VALORANT 血量三位数字端到端模型（输入 `[1,1,32,64]`，输出 d1/d2/d3 各 `[1,11]`）。
//! - `ch_PP-OCRv3_rec_infer.onnx` + `ppocr_keys_v1.txt`：PP-OCRv3 文字识别（输入 `[N,3,48,W]`，
//!   输出 `[N,T,6625]` 的 CTC logits），用于 VALORANT 回合横幅 VICTORY / DEFEAT 等文字。
//!
//! 运行时库用 Hive 自带的 `onnxruntime.dll`（1.22，API 22）：以 `include_bytes!` 内嵌，首次使用时释放到
//! `%TEMP%\field75-onnxruntime-1.22\` 再交给 `ort` 的 `load-dynamic` 加载；也支持 `ORT_DYLIB_PATH` 覆盖。

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

const ORT_DLL: &[u8] = include_bytes!("../assets/onnx/onnxruntime.dll");
const KILL_MODEL: &[u8] = include_bytes!("../assets/vision/models/kill_detector.onnx");
const HP_MODEL: &[u8] = include_bytes!("../assets/vision/models/valorant_hp_e2e.onnx");
const OCR_MODEL: &[u8] = include_bytes!("../assets/vision/models/ch_PP-OCRv3_rec_infer.onnx");
const OCR_KEYS: &str = include_str!("../assets/vision/models/ppocr_keys_v1.txt");
const RARE_LOOT_MODEL: &[u8] = include_bytes!("../assets/vision/deltaforce/rare_loot.onnx");

struct Models {
    kill: Mutex<Session>,
    hp: Mutex<Session>,
    ocr: Mutex<Session>,
    rare_loot: Mutex<Session>,
}

static MODELS: OnceLock<Result<Models, String>> = OnceLock::new();
static OCR_DICT: OnceLock<Vec<String>> = OnceLock::new();

fn models() -> Result<&'static Models, String> {
    MODELS
        .get_or_init(init_models)
        .as_ref()
        .map_err(|e| e.clone())
}

fn init_models() -> Result<Models, String> {
    let dll = ensure_ort_dll()?;
    let env = ort::init_from(&dll)
        .map_err(|e| format!("onnxruntime.dll 加载失败：{e}"))?
        .build()
        .map_err(|e| format!("ONNX Runtime 环境初始化失败：{e}"))?;
    let build = |bytes: &'static [u8]| -> Result<Session, String> {
        let mut b = Session::builder(&env).map_err(|e| format!("session builder: {e}"))?;
        b = b.with_intra_threads(1).map_err(|e| format!("session threads: {e}"))?;
        b.commit_from_memory(bytes).map_err(|e| format!("加载 ONNX 模型失败：{e}"))
    };
    let build_file = |path: &str| -> Result<Session, String> {
        let mut b = Session::builder(&env).map_err(|e| format!("session builder: {e}"))?;
        b = b.with_intra_threads(1).map_err(|e| format!("session threads: {e}"))?;
        b.commit_from_file(path).map_err(|e| format!("加载 ONNX 模型文件失败（{path}）：{e}"))
    };
    // 基准测试用：允许用环境变量临时换 OCR 模型/词表（默认仍用内嵌 Hive PP-OCRv3）。
    let ocr = match std::env::var("FIELD75_OCR_MODEL") {
        Ok(p) if !p.trim().is_empty() => build_file(p.trim())?,
        _ => build(OCR_MODEL)?,
    };
    Ok(Models {
        kill: Mutex::new(build(KILL_MODEL)?),
        hp: Mutex::new(build(HP_MODEL)?),
        ocr: Mutex::new(ocr),
        rare_loot: Mutex::new(build(RARE_LOOT_MODEL)?),
    })
}

fn ensure_ort_dll() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("ORT_DYLIB_PATH") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Ok(pb);
        }
    }
    // 1) exe 旁边若已有同尺寸的 onnxruntime.dll 就直接用
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("onnxruntime.dll");
            if std::fs::metadata(&p).map(|m| m.len() == ORT_DLL.len() as u64).unwrap_or(false) {
                return Ok(p);
            }
        }
    }
    // 2) 把内嵌的 Hive onnxruntime.dll 释放到 exe 同目录的 field75-onnx/（写不了再退到临时目录）
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.join("field75-onnx"));
        }
    }
    dirs.push(std::env::temp_dir().join("field75-onnxruntime-1.22"));
    let mut last_err = String::new();
    for dir in dirs {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            last_err = format!("{}: {e}", dir.display());
            continue;
        }
        let p = dir.join("onnxruntime.dll");
        let ok = std::fs::metadata(&p).map(|m| m.len() == ORT_DLL.len() as u64).unwrap_or(false);
        if ok {
            return Ok(p);
        }
        match std::fs::write(&p, ORT_DLL) {
            Ok(()) => return Ok(p),
            Err(e) => last_err = format!("{}: {e}", p.display()),
        }
    }
    Err(format!(
        "无法释放 onnxruntime.dll（{last_err}）；可设 ORT_DYLIB_PATH 指向现成的 onnxruntime.dll"
    ))
}

/// `kill_detector.onnx`：输入 128×128 灰度（0..1），输出 [1] 的 **logit**（Hive 阈值 0.5 是概率阈值），
/// 这里做 sigmoid 后返回 0..1 概率。
pub fn kill_score(gray: &[f32]) -> Result<f32, String> {
    if gray.len() != 128 * 128 {
        return Err(format!("kill 输入长度 {} != 16384", gray.len()));
    }
    let m = models()?;
    let mut sess = m.kill.lock().unwrap();
    let t = Tensor::from_array(([1i64, 1, 128, 128], gray.to_vec())).map_err(|e| format!("kill tensor: {e}"))?;
    let outs = sess.run(ort::inputs![t]).map_err(|e| format!("kill onnx run: {e}"))?;
    let (_shape, data) = outs[0].try_extract_tensor::<f32>().map_err(|e| format!("kill output: {e}"))?;
    let logit = data.first().copied().unwrap_or(0.0);
    Ok(1.0 / (1.0 + (-logit).exp()))
}

/// `valorant_hp_e2e.onnx`：输入 32×64 灰度（[1,1,32,64]），输出三个 11 类头的 (argmax, max_logit)。
pub fn hp_raw(gray: &[f32]) -> Result<[(usize, f32); 3], String> {
    if gray.len() != 32 * 64 {
        return Err(format!("hp 输入长度 {} != 2048", gray.len()));
    }
    let m = models()?;
    let mut sess = m.hp.lock().unwrap();
    let t = Tensor::from_array(([1i64, 1, 32, 64], gray.to_vec())).map_err(|e| format!("hp tensor: {e}"))?;
    let outs = sess.run(ort::inputs![t]).map_err(|e| format!("hp onnx run: {e}"))?;
    let mut res = [(0usize, 0f32); 3];
    for (i, slot) in res.iter_mut().enumerate() {
        let (_shape, data) = outs[i].try_extract_tensor::<f32>().map_err(|e| format!("hp output {i}: {e}"))?;
        let mut best = (0usize, f32::NEG_INFINITY);
        for (j, &v) in data.iter().enumerate() {
            if v > best.1 {
                best = (j, v);
            }
        }
        *slot = best;
    }
    Ok(res)
}

/// 把 `hp_raw` 的三个分类结果解成血量（0–100）。10 类通常表示「空位」，跳过。
pub fn hp_decode(raw: &[(usize, f32); 3]) -> Option<u32> {
    let mut s = String::new();
    for &(idx, _) in raw {
        if idx < 10 {
            s.push(char::from_digit(idx as u32, 10)?);
        }
    }
    if s.is_empty() {
        return None;
    }
    s.parse::<u32>().ok().filter(|v| *v <= 100)
}

fn ocr_dict() -> &'static [String] {
    OCR_DICT.get_or_init(|| {
        let text = match std::env::var("FIELD75_OCR_DICT") {
            Ok(p) if !p.trim().is_empty() => {
                std::fs::read_to_string(p.trim()).unwrap_or_else(|_| OCR_KEYS.to_string())
            }
            _ => OCR_KEYS.to_string(),
        };
        text.lines().map(|l| l.to_string()).collect()
    })
}

fn ocr_swap_rb() -> bool {
    static SWAP: OnceLock<bool> = OnceLock::new();
    *SWAP.get_or_init(|| {
        matches!(
            std::env::var("FIELD75_OCR_BGR").ok().as_deref(),
            Some("1") | Some("bgr") | Some("BGR")
        )
    })
}

/// `rare_loot.onnx`（三角洲行动稀有物资音频）：输入 `[1,32000]`（16 kHz × 2 秒波形，float32），
/// 输出 `[1,1]` 分数（0..1，阈值 0.8，rearm 0.4）。返回模型原始输出 tick（调用方判定是否已是概率）。
pub fn rare_loot_raw(wave: &[f32]) -> Result<f32, String> {
    if wave.len() != 32000 {
        return Err(format!("rare_loot 输入长度 {} != 32000", wave.len()));
    }
    let m = models()?;
    let mut sess = m.rare_loot.lock().unwrap();
    let t = Tensor::from_array(([1i64, 32000], wave.to_vec()))
        .map_err(|e| format!("rare_loot tensor: {e}"))?;
    let outs = sess.run(ort::inputs![t]).map_err(|e| format!("rare_loot onnx run: {e}"))?;
    let (shape, data) = outs[0].try_extract_tensor::<f32>().map_err(|e| format!("rare_loot output: {e}"))?;
    if data.len() != 1 {
        let dims: Vec<i64> = shape.iter().copied().collect();
        return Err(format!("Invalid rare loot score shape: {dims:?}"));
    }
    Ok(data[0])
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// 稀有物资概率：模型输出若已在 0..1 直接用，否则按 logit 做 sigmoid。
pub fn rare_loot_score(wave: &[f32]) -> Result<f32, String> {
    let raw = rare_loot_raw(wave)?;
    Ok(if (0.0..=1.0).contains(&raw) { raw } else { sigmoid(raw) })
}

/// PP-OCRv3 rec：输入 RGB 裁剪图（`w×h`），返回识别出的文本。
/// 预处理按 PaddleOCR 默认：等比缩到高 48、宽按比例（上限 640），`(v/255 - 0.5)/0.5`，NCHW；CTC 贪心解码。
pub fn ocr_text(rgb: &[u8], w: usize, h: usize) -> Result<String, String> {
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Ok(String::new());
    }
    let m = models()?;
    let mut sess = m.ocr.lock().unwrap();
    let tw = (((w as f32) * 48.0 / h as f32).round() as usize).clamp(32, 640);
    let mut data = vec![0f32; 3 * 48 * tw];
    let maxx = (w - 1) as f32;
    let maxy = (h - 1) as f32;
    let swap_rb = ocr_swap_rb();
    for ty in 0..48 {
        let fy = ((ty as f32 + 0.5) * h as f32 / 48.0 - 0.5).clamp(0.0, maxy);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let wy = fy - y0 as f32;
        for tx in 0..tw {
            let fx = ((tx as f32 + 0.5) * w as f32 / tw as f32 - 0.5).clamp(0.0, maxx);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let wx = fx - x0 as f32;
            for c in 0..3 {
                let src_c = if swap_rb { 2 - c } else { c };
                let p00 = rgb[(y0 * w + x0) * 3 + src_c] as f32;
                let p10 = rgb[(y0 * w + x1) * 3 + src_c] as f32;
                let p01 = rgb[(y1 * w + x0) * 3 + src_c] as f32;
                let p11 = rgb[(y1 * w + x1) * 3 + src_c] as f32;
                let top = p00 + (p10 - p00) * wx;
                let bot = p01 + (p11 - p01) * wx;
                let v = top + (bot - top) * wy;
                data[c * 48 * tw + ty * tw + tx] = (v / 255.0 - 0.5) / 0.5;
            }
        }
    }
    let t = Tensor::from_array(([1i64, 3, 48, tw as i64], data)).map_err(|e| format!("ocr tensor: {e}"))?;
    let outs = sess.run(ort::inputs![t]).map_err(|e| format!("ocr onnx run: {e}"))?;
    let (shape, logits) = outs[0].try_extract_tensor::<f32>().map_err(|e| format!("ocr output: {e}"))?;
    let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
    if dims.len() != 3 {
        return Err(format!("ocr 输出形状异常：{dims:?}"));
    }
    let (t_len, classes) = (dims[1], dims[2]);
    let dict = ocr_dict();
    let mut out = String::new();
    let mut prev = 0usize;
    for ti in 0..t_len {
        let row = &logits[ti * classes..(ti + 1) * classes];
        let (idx, _) = row
            .iter()
            .enumerate()
            .fold((0usize, f32::NEG_INFINITY), |(bi, bv), (i, &v)| {
                if v > bv {
                    (i, v)
                } else {
                    (bi, bv)
                }
            });
        if idx != 0 && idx != prev {
            if idx <= dict.len() {
                out.push_str(&dict[idx - 1]);
            } else {
                out.push(' ');
            }
        }
        prev = idx;
    }
    Ok(out.trim().to_string())
}
