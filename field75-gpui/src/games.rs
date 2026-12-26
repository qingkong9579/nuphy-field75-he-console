//! 游戏联动：本地 GSI（CS2 / Dota2）、tosu（osu!）轮询，以及事件 → 键盘灯效叠层。
//!
//! - CS2 / Dota2：Valve 官方 Game State Integration，游戏主动把 JSON POST 到本机
//!   `127.0.0.1:39200`（可用 `FIELD75_GSI_PORT` 改），配置由 [`install_gsi_configs`]
//!   写进游戏目录（文件名 `gamestate_integration_field75.cfg`）。
//! - osu!：轮询 tosu 的 HTTP API（默认 `127.0.0.1:24050/json`，`FIELD75_TOSU_HOST` 可改）。
//! - 通用入口：`POST /event`，JSON `{ "game": "...", "event": "kill", "label": "...", "duration": 0.8 }`
//!   （没有内置游戏模块的游戏可以靠外部脚本/工具喂事件）。
//! - Muse Dash 这类没有数据接口的游戏不单独做识别，直接用工程里的「音频律动」效果即可。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::engine::Hub;

pub const GSI_PORT_DEFAULT: u16 = 39200;
const TOSU_DEFAULT: &str = "127.0.0.1:24050";

/// 游戏联动页“选择游戏”真正控制的接入来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameSource {
    Cs2,
    Dota2,
    Osu,
    DeltaForce,
    Custom,
}

impl GameSource {
    pub fn key(self) -> &'static str {
        match self {
            GameSource::Cs2 => "cs2",
            GameSource::Dota2 => "dota2",
            GameSource::Osu => "osu",
            GameSource::DeltaForce => "deltaforce",
            GameSource::Custom => "custom",
        }
    }
}

/// GSI HTTP 入口需要运行：CS2 / Dota2（收游戏推送）或 通用（只收 /event）。
pub fn gsi_needed(enabled: bool, source: GameSource) -> bool {
    enabled
        && matches!(
            source,
            GameSource::Cs2 | GameSource::Dota2 | GameSource::Custom
        )
}

/// tosu 轮询只在明确选了 osu! 且总开关开启时运行。
pub fn tosu_needed(enabled: bool, source: GameSource) -> bool {
    enabled && source == GameSource::Osu
}

/// 屏幕视觉（三角洲）+ rare_loot 音频只在选了三角洲行动且总开关开启时运行。
pub fn vision_needed(enabled: bool, source: GameSource) -> bool {
    enabled && source == GameSource::DeltaForce
}

pub fn color_for(kind: &str) -> [u8; 3] {
    let k = kind.rsplit(':').next().unwrap_or(kind);
    match k {
        "kill" | "cs2_kill" | "dota2_kill" | "deltaforce_kill" => [0xff, 0x78, 0x28],
        "headshot" | "cs2_headshot_kill" | "deltaforce_headshot_kill" => [0xff, 0xcd, 0x46],
        "death" | "cs2_player_death" => [0x46, 0x78, 0xff],
        // 危险红统一用纯红 #FF0000：之前的 #FF3C3C / #FF5050 是浅红（G=B=60/80），
        // 在键盘上偏粉、和橙色分不清（实测反馈「看不到红色」）。
        "bomb" | "cs2_c4_planted" => [0xff, 0x00, 0x00],
        "win" | "cs2_round_win" | "dota2_round_win" | "valorant_win" => [0x00, 0xdc, 0xaa],
        // 灰用中性灰（原 #6E6E8C 的 B 偏高，看起来偏蓝）；紫往品红方向偏一点（原 #AA5AFF 偏蓝紫）。
        "lose" | "round_lose" | "valorant_lose" => [0x8c, 0x8c, 0x8c],
        "skill" | "valorant_skill" | "dota2_skill" => [0xd0, 0x4d, 0xff],
        "combo" | "osu_combo" => [0x00, 0xc8, 0xff],
        "fc" | "osu_fc" | "osu_pb" => [0xff, 0xd2, 0x3c],
        // VALORANT 击杀用金色：原先橙色和「受击方向」红在键盘上几乎分不出来（实测反馈）。
        "valorant_kill" => [0xff, 0xd2, 0x3c],
        "valorant_spike_planted" => [0xff, 0x00, 0x00],
        "valorant_damage" => [0xff, 0x00, 0x00],
        // 血量变化（掉血/回复）用蓝色，和击杀金、受击红、技能紫、胜利绿都拉开色相。
        "valorant_hp" => [0x4c, 0x8d, 0xff],
        "deltaforce_safe_unlocked" | "deltaforce_extraction_succeeded" => [0x40, 0xdc, 0x80],
        "deltaforce_rare_loot" => [0xff, 0xd2, 0x3c],
        "deltaforce_footstep" => [0x6a, 0xa8, 0xff],
        "deltaforce_knockdown" => [0x6a, 0xa8, 0xff],
        "deltaforce_headshot_knockdown" => [0xff, 0xc0, 0x50],
        "deltaforce_assist" => [0x7f, 0xd0, 0xa8],
        "low_health" | "valorant_low_health" | "deltaforce_low_health" => [0xff, 0x00, 0x00],
        "heal" | "hp" => [0x40, 0xdc, 0x80],
        _ => [0xff, 0xff, 0xff],
    }
}

#[derive(Clone, Debug)]
pub struct EventSpec {
    pub kind: &'static str,
    pub label: String,
    pub duration: f32,
}

pub fn gsi_port() -> u16 {
    std::env::var("FIELD75_GSI_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(GSI_PORT_DEFAULT)
}

/// 启动 GSI HTTP 监听和 tosu 轮询线程（进程生命周期内常驻）。
pub fn spawn(hub: Arc<Hub>) {
    let port = gsi_port();
    {
        let hub = hub.clone();
        thread::spawn(move || gsi_server(hub, port));
    }
    thread::spawn(move || tosu_poll(hub));
}

fn gsi_server(hub: Arc<Hub>, port: u16) {
    let mut listener: Option<TcpListener> = None;
    let mut started_source: Option<GameSource> = None;
    let mut last_bind_error = String::new();
    let mut cs2 = Cs2Tracker::default();
    let mut dota = Dota2Tracker::default();
    loop {
        let (enabled, source) = (
            *hub.game_enabled.lock().unwrap(),
            *hub.game_source.lock().unwrap(),
        );
        let generation = hub.generation();
        if !gsi_needed(enabled, source) {
            if listener.take().is_some() {
                eprintln!("[game] GSI listener stopped");
            }
            {
                let mut st = hub.game_status.lock().unwrap();
                st.gsi_ok = false;
                st.gsi_port = port;
            }
            started_source = None;
            last_bind_error.clear();
            cs2 = Cs2Tracker::default();
            dota = Dota2Tracker::default();
            thread::sleep(Duration::from_millis(40));
            continue;
        }
        if started_source != Some(source) {
            // 换游戏 / 重新开启：丢弃上一次的帧差基线，别拿别的来源的旧状态算增减。
            cs2 = Cs2Tracker::default();
            dota = Dota2Tracker::default();
            started_source = Some(source);
            hub.game_status.lock().unwrap().last = None;
        }
        if listener.is_none() {
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(l) => {
                    let _ = l.set_nonblocking(true);
                    listener = Some(l);
                    let mut st = hub.game_status.lock().unwrap();
                    st.gsi_ok = true;
                    st.gsi_port = port;
                    drop(st);
                    last_bind_error.clear();
                    eprintln!("[game] GSI listening on 127.0.0.1:{port} ({})", source.key());
                }
                Err(e) => {
                    {
                        let mut st = hub.game_status.lock().unwrap();
                        st.gsi_ok = false;
                        st.gsi_port = port;
                    }
                    let msg = e.to_string();
                    if msg != last_bind_error {
                        eprintln!("[game] GSI bind 127.0.0.1:{port} 失败：{msg}");
                        last_bind_error = msg;
                    }
                    thread::sleep(Duration::from_millis(300));
                    continue;
                }
            }
        }
        let accepted = match listener.as_ref().unwrap().accept() {
            Ok((stream, _)) => Ok(stream),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Err(true),
            Err(e) => {
                eprintln!("[game] GSI accept 失败：{e}");
                Err(false)
            }
        };
        let mut stream = match accepted {
            Ok(stream) => stream,
            Err(true) => {
                thread::sleep(Duration::from_millis(15));
                continue;
            }
            Err(false) => {
                hub.game_status.lock().unwrap().gsi_ok = false;
                listener = None;
                thread::sleep(Duration::from_millis(150));
                continue;
            }
        };
        // 非阻塞 listener 在某些平台会让 accept 出的流也带非阻塞；读取前明确改回阻塞 + 超时。
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let Some((path, body)) = read_http_request(&mut stream) else { continue };
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
        let _ = stream.flush();
        let Ok(v) = serde_json::from_str::<Value>(&body) else { continue };
        if path.starts_with("/event") {
            if source != GameSource::Custom {
                continue;
            }
            if let Some(game) = v.get("game").and_then(|x| x.as_str()) {
                if let Some(event) = v.get("event").and_then(|x| x.as_str()) {
                    let label = v
                        .get("label")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("{game} · {event}"));
                    let dur = v.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.8) as f32;
                    let kind = format!("{game}:{event}");
                    let color = color_for(event);
                    hub.push_game_event_for(generation, &kind, &label, color, dur.clamp(0.15, 5.0));
                }
            }
            continue;
        }
        let provider = v
            .get("provider")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_dota = provider.contains("dota") || path.to_ascii_lowercase().contains("dota");
        let events = match source {
            GameSource::Cs2 if !is_dota => cs2.on_payload(&v),
            GameSource::Dota2 if is_dota => dota.on_payload(&v),
            _ => continue,
        };
        for ev in events {
            let color = color_for(ev.kind);
            hub.push_game_event_for(generation, ev.kind, &ev.label, color, ev.duration);
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    if let Some(pos) = find_bytes(&data, b"\r\n\r\n") {
                        header_end = Some(pos);
                        let head = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
                        for line in head.lines() {
                            if let Some(v) = line.strip_prefix("content-length:") {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
                if let Some(pos) = header_end {
                    let total = pos + 4 + content_len;
                    if data.len() >= total {
                        let head = String::from_utf8_lossy(&data[..pos]);
                        let path = head
                            .lines()
                            .next()
                            .unwrap_or("")
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("/")
                            .to_string();
                        let body = String::from_utf8_lossy(&data[pos + 4..total]).to_string();
                        return Some((path, body));
                    }
                }
                if data.len() > 512 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    None
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn value_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn get_i64(v: &Value, path: &[&str]) -> Option<i64> {
    let x = value_at(v, path)?;
    x.as_i64()
        .or_else(|| x.as_f64().map(|f| f as i64))
        .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
}

fn get_str(v: &Value, path: &[&str]) -> Option<String> {
    value_at(v, path).and_then(|x| x.as_str()).map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// CS2 / CS:GO
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Cs2Snap {
    kills: i64,
    headshots: i64,
    health: i64,
    team: String,
    ct: i64,
    t: i64,
    bomb: String,
    phase: String,
}

#[derive(Default)]
pub struct Cs2Tracker {
    prev: Option<Cs2Snap>,
}

impl Cs2Tracker {
    pub fn on_payload(&mut self, v: &Value) -> Vec<EventSpec> {
        let mut events = Vec::new();
        let has_state = value_at(v, &["player", "state"]).is_some();
        let kills = get_i64(v, &["player", "state", "round_kills"]);
        let headshots = get_i64(v, &["player", "state", "round_killhs"]);
        let health = get_i64(v, &["player", "state", "health"]);
        let ct = get_i64(v, &["map", "team_ct", "score"]).unwrap_or(0);
        let t = get_i64(v, &["map", "team_t", "score"]).unwrap_or(0);
        let bomb = get_str(v, &["round", "bomb"]).unwrap_or_default();
        let phase = get_str(v, &["round", "phase"]).unwrap_or_default();
        let team = get_str(v, &["player", "team"]).unwrap_or_default();
        let prev = self.prev.clone();
        let cur = Cs2Snap {
            kills: kills.or(prev.as_ref().map(|p| p.kills)).unwrap_or(0),
            headshots: headshots.or(prev.as_ref().map(|p| p.headshots)).unwrap_or(0),
            health: health.or(prev.as_ref().map(|p| p.health)).unwrap_or(100),
            team: if team.is_empty() {
                prev.as_ref().map(|p| p.team.clone()).unwrap_or_default()
            } else {
                team
            },
            ct,
            t,
            bomb,
            phase,
        };
        if let Some(prev) = &prev {
            if has_state {
                if let Some(k) = kills {
                    if k > prev.kills {
                        let headshot = headshots.map(|h| h > prev.headshots).unwrap_or(false);
                        events.push(if headshot {
                            EventSpec { kind: "headshot", label: "爆头击杀".into(), duration: 0.8 }
                        } else {
                            EventSpec { kind: "kill", label: format!("击杀 ×{}", k - prev.kills), duration: 0.6 }
                        });
                    }
                }
                if let Some(h) = health {
                    if h <= 0 && prev.health > 0 {
                        events.push(EventSpec { kind: "death", label: "玩家死亡".into(), duration: 1.0 });
                    }
                }
            }
            if cur.bomb == "planted" && prev.bomb != "planted" {
                events.push(EventSpec { kind: "bomb", label: "炸弹已安装".into(), duration: 1.2 });
            }
            if cur.phase == "over" && prev.phase != "over" && !cur.team.is_empty() {
                let (mine, before) = if cur.team.eq_ignore_ascii_case("CT") {
                    (cur.ct, prev.ct)
                } else {
                    (cur.t, prev.t)
                };
                if mine > before {
                    events.push(EventSpec { kind: "win", label: "回合胜利".into(), duration: 1.4 });
                } else {
                    events.push(EventSpec { kind: "lose", label: "回合失败".into(), duration: 1.0 });
                }
            }
        }
        self.prev = Some(cur);
        events
    }
}

// ---------------------------------------------------------------------------
// Dota 2
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct Dota2Tracker {
    prev_kills: Option<i64>,
    prev_state: Option<String>,
    prev_deaths: Option<i64>,
}

impl Dota2Tracker {
    pub fn on_payload(&mut self, v: &Value) -> Vec<EventSpec> {
        let mut events = Vec::new();
        let kills = get_i64(v, &["player", "kills"]);
        let deaths = get_i64(v, &["player", "deaths"]);
        let state = get_str(v, &["map", "game_state"]).unwrap_or_default();
        let win_team = get_str(v, &["map", "win_team"]).unwrap_or_default();
        let my_team = get_str(v, &["player", "team_name"])
            .or_else(|| get_str(v, &["hero", "team_name"]))
            .unwrap_or_default();
        if let (Some(k), Some(prev)) = (kills, self.prev_kills) {
            if k > prev {
                events.push(EventSpec { kind: "kill", label: format!("击杀英雄 ×{}", k - prev), duration: 0.7 });
            }
        }
        if let (Some(d), Some(prev)) = (deaths, self.prev_deaths) {
            if d > prev {
                events.push(EventSpec { kind: "death", label: "阵亡".into(), duration: 0.9 });
            }
        }
        let post_game = state == "DOTA_GAMERULES_STATE_POST_GAME";
        let was_post = self.prev_state.as_deref() == Some("DOTA_GAMERULES_STATE_POST_GAME");
        if post_game && !was_post {
            let label = if !win_team.is_empty() && !my_team.is_empty() {
                if win_team.eq_ignore_ascii_case(&my_team) { "游戏胜利".to_string() } else { "游戏失败".to_string() }
            } else if !win_team.is_empty() {
                format!("比赛结束 · {} 胜", win_team)
            } else {
                "比赛结束".to_string()
            };
            let kind = if !win_team.is_empty() && !my_team.is_empty() && !win_team.eq_ignore_ascii_case(&my_team) {
                "lose"
            } else {
                "win"
            };
            events.push(EventSpec { kind, label, duration: 1.6 });
        }
        if kills.is_some() {
            self.prev_kills = kills;
        }
        if deaths.is_some() {
            self.prev_deaths = deaths;
        }
        self.prev_state = Some(state);
        events
    }
}

// ---------------------------------------------------------------------------
// osu! (tosu HTTP)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct OsuTracker {
    prev_playing: bool,
    prev_combo: i64,
    prev_total: i64,
    prev_miss: i64,
}

impl OsuTracker {
    pub fn on_payload(&mut self, v: &Value) -> Vec<EventSpec> {
        let mut events = Vec::new();
        let state = get_i64(v, &["menu", "state"]).unwrap_or(0);
        let playing = state == 2;
        let combo = get_i64(v, &["gameplay", "combo"]).unwrap_or(0);
        let hits = value_at(v, &["gameplay", "hits"]);
        let hit = |k: &str| hits.and_then(|h| h.get(k)).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64))).unwrap_or(0);
        let miss = hit("miss");
        let total = hit("0") + hit("50") + hit("100") + hit("300") + hit("geki") + hit("katu");
        if playing {
            if !self.prev_playing {
                self.prev_combo = combo;
                self.prev_total = total;
                self.prev_miss = miss;
            } else if combo > self.prev_combo && combo >= 100 && combo / 100 > self.prev_combo / 100 {
                events.push(EventSpec { kind: "combo", label: format!("Combo ×{combo}"), duration: 0.5 });
            }
        } else if self.prev_playing && self.prev_total > 0 {
            if self.prev_miss == 0 && self.prev_total >= 10 {
                events.push(EventSpec { kind: "fc", label: "Full Combo!".into(), duration: 1.3 });
            } else {
                events.push(EventSpec { kind: "lose", label: "游戏结束".into(), duration: 0.6 });
            }
        }
        self.prev_playing = playing;
        self.prev_combo = combo;
        self.prev_total = total;
        self.prev_miss = miss;
        events
    }
}

fn tosu_poll(hub: Arc<Hub>) {
    let host = std::env::var("FIELD75_TOSU_HOST").unwrap_or_else(|_| TOSU_DEFAULT.to_string());
    let mut tracker = OsuTracker::default();
    let mut last_poll: Option<std::time::Instant> = None;
    loop {
        thread::sleep(Duration::from_millis(50));
        let (enabled, source) = (
            *hub.game_enabled.lock().unwrap(),
            *hub.game_source.lock().unwrap(),
        );
        let generation = hub.generation();
        if !tosu_needed(enabled, source) {
            hub.game_status.lock().unwrap().tosu_ok = false;
            tracker = OsuTracker::default();
            last_poll = None;
            continue;
        }
        if last_poll.is_some_and(|t| t.elapsed() < Duration::from_millis(450)) {
            continue;
        }
        last_poll = Some(std::time::Instant::now());
        match http_get(&host, "/json", 250) {
            Some(body) => {
                hub.game_status.lock().unwrap().tosu_ok = true;
                if let Ok(v) = serde_json::from_str::<Value>(&body) {
                    for ev in tracker.on_payload(&v) {
                        let color = color_for(ev.kind);
                        hub.push_game_event_for(generation, ev.kind, &ev.label, color, ev.duration);
                    }
                }
            }
            None => {
                hub.game_status.lock().unwrap().tosu_ok = false;
                tracker = OsuTracker::default();
            }
        }
    }
}

fn http_get(host: &str, path: &str, timeout_ms: u64) -> Option<String> {
    let addr: SocketAddr = host.trim().parse().ok()?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(timeout_ms))).ok()?;
    s.set_write_timeout(Some(Duration::from_millis(timeout_ms))).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").ok()?;
    let mut resp = String::new();
    s.read_to_string(&mut resp).ok()?;
    let idx = resp.find("\r\n\r\n")?;
    Some(resp[idx + 4..].to_string())
}

// ---------------------------------------------------------------------------
// GSI 配置写入
// ---------------------------------------------------------------------------

fn cs2_gsi_config(port: u16) -> String {
    format!(
        "\"Game State Integration Configuration\"\n{{\n    \"uri\"       \"http://127.0.0.1:{port}\"\n    \"timeout\"   \"5.0\"\n    \"buffer\"    \"0.1\"\n    \"throttle\"  \"0.1\"\n    \"heartbeat\" \"10.0\"\n    \"auth\"\n    {{\n        \"token\" \"field75\"\n    }}\n    \"data\"\n    {{\n        \"provider\"            \"1\"\n        \"map\"                 \"1\"\n        \"round\"               \"1\"\n        \"player_id\"           \"1\"\n        \"player_state\"        \"1\"\n        \"player_weapons\"      \"1\"\n        \"player_match_stats\"  \"1\"\n    }}\n}}\n"
    )
}

fn dota2_gsi_config(port: u16) -> String {
    format!(
        "\"Game State Integration Configuration\"\n{{\n    \"uri\"       \"http://127.0.0.1:{port}\"\n    \"timeout\"   \"5.0\"\n    \"buffer\"    \"0.1\"\n    \"throttle\"  \"0.1\"\n    \"heartbeat\" \"30.0\"\n    \"data\"\n    {{\n        \"provider\" \"1\"\n        \"map\"      \"1\"\n        \"player\"   \"1\"\n        \"hero\"     \"1\"\n        \"abilities\" \"1\"\n    }}\n}}\n"
    )
}

/// 找到 Steam 库里安装的 CS2 / Dota2，把 GSI 配置写进它们的 cfg 目录。
/// 返回写入的文件路径；找不到游戏目录时报错。
pub fn install_gsi_configs() -> Result<Vec<String>, String> {
    install_gsi_configs_for(None)
}

/// 只写入当前所选游戏的 GSI 配置（CS2 或 Dota2）；其他来源返回错误，避免“点 CS2 页却改 Dota2”。
pub fn install_gsi_config_for(game: GameSource) -> Result<Vec<String>, String> {
    match game {
        GameSource::Cs2 | GameSource::Dota2 => install_gsi_configs_for(Some(game)),
        other => Err(format!("{} 不使用 GSI 配置", other.key())),
    }
}

fn install_gsi_configs_for(only: Option<GameSource>) -> Result<Vec<String>, String> {
    let want_cs2 = matches!(only, None | Some(GameSource::Cs2));
    let want_dota = matches!(only, None | Some(GameSource::Dota2));
    let mut steam_dirs: Vec<PathBuf> = Vec::new();
    let override_dir = std::env::var("FIELD75_STEAM_DIR")
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    if let Some(p) = &override_dir {
        // 显式指定 Steam 目录时只扫它（方便测试 / 自定义安装位置）。
        steam_dirs.push(PathBuf::from(p));
    } else {
        if let Ok(out) = Command::new("reg")
            .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(pos) = line.find("REG_SZ") {
                    let p = line[pos + 6..].trim().replace('/', "\\");
                    if !p.is_empty() {
                        steam_dirs.push(PathBuf::from(p));
                    }
                }
            }
        }
        for p in [
            r"C:\Program Files (x86)\Steam",
            r"C:\Program Files\Steam",
            r"D:\Steam",
            r"E:\Steam",
            r"D:\SteamLibrary",
            r"E:\SteamLibrary",
            r"F:\SteamLibrary",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_dir() {
                steam_dirs.push(pb);
            }
        }
    }
    steam_dirs.sort();
    steam_dirs.dedup();

    let mut libs: Vec<PathBuf> = Vec::new();
    for sd in &steam_dirs {
        if sd.is_dir() {
            libs.push(sd.clone());
        }
        let vdf = sd.join(r"steamapps\libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            for line in text.lines() {
                let t = line.trim();
                if t.starts_with("\"path\"") || t.starts_with("\"Path\"") {
                    let parts: Vec<&str> = t.split('"').collect();
                    // parts: ["", "path", "   ", "D:\\SteamLibrary", ...]
                    if parts.len() >= 4 {
                        let p = parts[3].replace("\\\\", "\\");
                        if !p.is_empty() {
                            libs.push(PathBuf::from(p));
                        }
                    }
                }
            }
        }
    }
    libs.sort();
    libs.dedup();

    let port = gsi_port();
    let mut written = Vec::new();
    for lib in &libs {
        if want_cs2 {
            let cs2_dir = lib.join(r"steamapps\common\Counter-Strike Global Offensive\game\csgo\cfg");
            if cs2_dir.is_dir() {
                let path = cs2_dir.join("gamestate_integration_field75.cfg");
                if std::fs::write(&path, cs2_gsi_config(port)).is_ok() {
                    written.push(path.display().to_string());
                }
            }
        }
        if want_dota {
            let dota_root = lib.join(r"steamapps\common\dota 2 beta");
            if dota_root.is_dir() {
                let cfg_dir = dota_root.join(r"game\dota\cfg\gamestate_integration");
                if std::fs::create_dir_all(&cfg_dir).is_ok() {
                    let path = cfg_dir.join("gamestate_integration_field75.cfg");
                    if std::fs::write(&path, dota2_gsi_config(port)).is_ok() {
                        written.push(path.display().to_string());
                    }
                }
            }
        }
    }
    if written.is_empty() {
        let which = match only {
            Some(GameSource::Cs2) => "CS2",
            Some(GameSource::Dota2) => "Dota2",
            _ => "CS2 / Dota2",
        };
        Err(format!(
            "未找到 {which} 配置目录（可设 FIELD75_STEAM_DIR 指向 Steam 根目录后重试）"
        ))
    } else {
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cs2_kill_and_round_events() {
        let mut t = Cs2Tracker::default();
        let mut base = serde_json::json!({
            "provider": {"name": "Counter-Strike: Global Offensive", "appid": 730},
            "map": {"team_ct": {"score": 0}, "team_t": {"score": 0}},
            "round": {"phase": "freezetime"},
            "player": {"team": "CT", "state": {"health": 100, "round_kills": 0, "round_killhs": 0}}
        });
        assert!(t.on_payload(&base).is_empty());
        base["round"]["phase"] = "live".into();
        base["player"]["state"]["health"] = 100.into();
        assert!(t.on_payload(&base).is_empty());
        base["player"]["state"]["round_kills"] = 1.into();
        base["player"]["state"]["round_killhs"] = 1.into();
        let evs = t.on_payload(&base);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "headshot");
        base["round"]["phase"] = "over".into();
        base["map"]["team_ct"]["score"] = 1.into();
        let evs = t.on_payload(&base);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "win");
    }

    #[test]
    fn cs2_bomb_death() {
        let mut t = Cs2Tracker::default();
        let mut p = serde_json::json!({
            "provider": {"name": "Counter-Strike: Global Offensive"},
            "map": {"team_ct": {"score": 0}, "team_t": {"score": 0}},
            "round": {"phase": "live"},
            "player": {"team": "T", "state": {"health": 100, "round_kills": 0, "round_killhs": 0}}
        });
        assert!(t.on_payload(&p).is_empty());
        p["round"]["bomb"] = "planted".into();
        p["player"]["state"]["health"] = 0.into();
        let evs = t.on_payload(&p);
        let kinds: Vec<&str> = evs.iter().map(|e| e.kind).collect();
        assert!(kinds.contains(&"bomb"));
        assert!(kinds.contains(&"death"));
    }

    #[test]
    fn osu_combo_and_fc() {
        let mut t = OsuTracker::default();
        let playing = serde_json::json!({"menu": {"state": 2}, "gameplay": {"combo": 0, "hits": {"0": 0, "50": 0, "100": 0, "300": 0, "geki": 0, "katu": 0, "miss": 0}}});
        assert!(t.on_payload(&playing).is_empty());
        let mut mid = playing.clone();
        mid["gameplay"]["combo"] = 120.into();
        mid["gameplay"]["hits"]["300"] = 120.into();
        let evs = t.on_payload(&mid);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "combo");
        let results = serde_json::json!({"menu": {"state": 5}, "gameplay": {"combo": 0, "hits": {"300": 300, "miss": 0}}});
        let evs = t.on_payload(&results);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, "fc");
    }

    /// 页签选择必须真的路由数据源：关闭时三个来源都不跑；开启时同一时刻只跑所选游戏的那一个。
    #[test]
    fn game_source_routing_is_exclusive() {
        let all = [
            GameSource::Cs2,
            GameSource::Dota2,
            GameSource::Osu,
            GameSource::DeltaForce,
            GameSource::Custom,
        ];
        for source in all {
            assert!(!gsi_needed(false, source));
            assert!(!tosu_needed(false, source));
            assert!(!vision_needed(false, source));
            // 任意一个页签下，三种来源最多只有一种被启用。
            let active = [
                gsi_needed(true, source),
                tosu_needed(true, source),
                vision_needed(true, source),
            ]
            .into_iter()
            .filter(|x| *x)
            .count();
            assert_eq!(active, 1, "{source:?} 应恰好启用一种来源");
        }
        assert!(gsi_needed(true, GameSource::Cs2));
        assert!(gsi_needed(true, GameSource::Dota2));
        assert!(gsi_needed(true, GameSource::Custom));
        assert!(!gsi_needed(true, GameSource::Osu));
        assert!(!gsi_needed(true, GameSource::DeltaForce));
        assert!(tosu_needed(true, GameSource::Osu));
        assert!(vision_needed(true, GameSource::DeltaForce));
        assert!(!vision_needed(true, GameSource::Cs2));
        assert!(install_gsi_config_for(GameSource::Osu).is_err());
    }
}
