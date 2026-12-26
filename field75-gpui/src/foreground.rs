//! 最近前台应用监视（只读取可执行文件名，不记录标题、按键或内容）。
//!
//! 独立后台线程每 200ms 查询一次前台窗口所属进程；同一外部应用持续 650ms 才提交，
//! 并且忽略本程序自身，回到控制台调设置时不会立刻触发“离开绑定应用”的恢复。

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct ForegroundState {
    /// 最近一次稳定提交的外部前台应用（小写 exe 文件名）。
    pub current: String,
    /// 最近出现过的外部前台应用，最新在前，最多 8 个。
    pub recent: Vec<String>,
    /// 每次 current 改变递增（仅用于诊断/测试）。
    pub seq: u64,
}

pub fn normalize_exe_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    let base = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    base.to_lowercase()
}

fn own_exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
        .map(|s| normalize_exe_name(&s))
        .unwrap_or_default()
}

fn poll_interval() -> Duration {
    let ms = std::env::var("FIELD75_FOREGROUND_POLL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(200)
        .clamp(100, 5000);
    Duration::from_millis(ms)
}

fn settle_hold() -> Duration {
    let ms = std::env::var("FIELD75_FOREGROUND_HOLD_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(650)
        .clamp(0, 10_000);
    Duration::from_millis(ms)
}

/// 启动常驻前台监视线程（仅小写 exe 名；低开销，自动切换关闭时也可用于采集“最近前台”）。
pub fn spawn() -> Arc<Mutex<ForegroundState>> {
    let shared = Arc::new(Mutex::new(ForegroundState::default()));
    let worker = shared.clone();
    let own = own_exe_name();
    let _ = thread::Builder::new()
        .name("field75-foreground".into())
        .spawn(move || monitor_loop(worker, own));
    shared
}

fn monitor_loop(shared: Arc<Mutex<ForegroundState>>, own: String) {
    let interval = poll_interval();
    let hold = settle_hold();
    let mut candidate = String::new();
    let mut candidate_since = Instant::now();
    loop {
        thread::sleep(interval);
        let Some(raw) = foreground_process_name() else {
            continue;
        };
        let app = normalize_exe_name(&raw);
        if app.is_empty() || (!own.is_empty() && app == own) {
            // 忽略自己的窗口：保留上一个外部应用，不触发离开/恢复。
            candidate.clear();
            continue;
        }
        if candidate != app {
            candidate = app;
            candidate_since = Instant::now();
            continue;
        }
        if candidate_since.elapsed() < hold {
            continue;
        }
        let Ok(mut state) = shared.lock() else { break };
        if state.current != candidate {
            state.current = candidate.clone();
            state.seq = state.seq.wrapping_add(1);
            state.recent.retain(|a| a != &candidate);
            state.recent.insert(0, candidate.clone());
            state.recent.truncate(8);
        }
    }
}

#[cfg(windows)]
pub fn foreground_process_name() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
            return None;
        }
        process_name_by_pid(pid)
    }
}

/// 先走 OpenProcess + QueryFullProcessImageName；对以管理员权限运行的游戏/工具（普通权限
/// OpenProcess 会拒绝访问），退回 Toolhelp32 快照按 PID 查 exe 名，不要求打开目标进程。
#[cfg(windows)]
fn process_name_by_pid(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok != 0 && len > 0 {
                return Some(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                if pe.th32ProcessID == pid {
                    let end = pe
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(pe.szExeFile.len());
                    found = Some(String::from_utf16_lossy(&pe.szExeFile[..end]));
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
pub fn foreground_process_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_only_the_executable_basename() {
        assert_eq!(normalize_exe_name(r"C:\Program Files\Microsoft VS Code\Code.exe"), "code.exe");
        assert_eq!(normalize_exe_name("  C:/Windows/System32/notepad.EXE  "), "notepad.exe");
        assert_eq!(normalize_exe_name("\"C:\\Program Files\\App\\Game.Exe\""), "game.exe");
        assert_eq!(normalize_exe_name(""), "");
    }

    #[cfg(windows)]
    #[test]
    fn process_lookup_reads_current_test_process() {
        let raw = process_name_by_pid(std::process::id()).expect("current process name");
        let name = normalize_exe_name(&raw);
        assert!(name.ends_with(".exe"), "unexpected process name: {raw}");
        assert!(!name.contains('\\') && !name.contains('/'), "must be basename: {name}");
    }
}
