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
    /// 载入内置 Field75 HE V2 模型。
    ///
    /// 左侧 G1–G4 在原始 NuPhyIO 数据里边界略有漂移（G1/G2 x=-1.94，G3/G4 x=-1.90）。
    /// `assets/layout-model.json` 把这四个实体宏键统一到同一列 x=-1.92（宽 1.02 不变），
    /// 免得主键盘的逐键命中和云端缩略图出现参差的左列；其余坐标 / LED 映射保持原始数据。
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g1_to_g4_macro_keys_share_one_aligned_column() {
        let model = Model::load();
        let col: Vec<_> = model
            .visible_keys()
            .filter(|key| matches!(key.label.as_str(), "G1" | "G2" | "G3" | "G4"))
            .collect();
        assert_eq!(col.len(), 4, "应有四个可见的 G1–G4 物理宏键");
        for key in &col {
            assert_eq!(key.x, -1.92, "{} 应落在同一左边界", key.label);
            assert_eq!(key.w, 1.02, "{} 宽度应一致", key.label);
            assert_eq!(key.led, None, "{} 无独立可编程 RGB", key.label);
        }
        let mut ys: Vec<f32> = col.iter().map(|key| key.y).collect();
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(ys.len(), 4);
        for pair in ys.windows(2) {
            assert!(pair[1] > pair[0], "G1 → G4 应自上而下顺序排列");
        }
    }
}
