use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct KeyDef {
    #[serde(rename = "i")]
    pub index: usize,
    #[serde(default)]
    #[allow(dead_code)]
    pub key_code: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub led: Option<usize>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoundsDef {
    #[serde(rename = "minX")]
    pub min_x: f32,
    #[serde(rename = "minY")]
    pub min_y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Model {
    pub bounds: BoundsDef,
    #[serde(rename = "canvasCount")]
    pub canvas_count: usize,
    pub keys: Vec<KeyDef>,
}

impl Model {
    pub fn load() -> Self {
        let raw = include_str!("../assets/layout-model.json");
        let model: Model = serde_json::from_str(raw).expect("model.json is valid");
        model
    }

    pub fn visible_keys(&self) -> impl Iterator<Item = &KeyDef> {
        self.keys.iter().filter(|k| !k.hidden)
    }

    /// LED 归一化位置（低频在左、高频在右），与网页预览使用同一算法。
    pub fn led_positions(&self) -> Vec<Option<(f32, f32)>> {
        let b = &self.bounds;
        let mut out = vec![None; self.canvas_count];
        for k in &self.keys {
            if let Some(led) = k.led {
                if led < out.len() {
                    let u = (k.x + k.w / 2.0 - b.min_x) / b.width;
                    let v = (k.y + k.h / 2.0 - b.min_y) / b.height;
                    out[led] = Some((u, v));
                }
            }
        }
        out
    }
}

pub fn is_white_key(label: &str) -> bool {
    matches!(
        label,
        "F1" | "F2"
            | "F3"
            | "F4"
            | "F5"
            | "F6"
            | "F7"
            | "F8"
            | "F9"
            | "F10"
            | "F11"
            | "F12"
            | "PrtSc"
            | "Del"
            | "Home"
            | "End"
            | "PgUp"
            | "PgDn"
            | "Tab"
            | "Caps"
            | "Shift"
            | "Ctrl"
            | "Win"
            | "Alt"
            | "Fn"
            | "Vol-"
    )
}

pub fn is_orange_key(label: &str) -> bool {
    matches!(label, "Esc" | "Enter" | "←" | "↑" | "↓" | "→")
}
