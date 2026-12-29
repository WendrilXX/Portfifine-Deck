//! Native AI / Agents integrations:
//! - Herdr live agent status (Windows + WSL without waking WSL) and WezTerm tab focusing
//! - AI usage quota monitor (Antigravity `agy usage` + Claude Code OAuth in WSL when running)

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use deckcore::{AiUsageState, HerdrScope, HerdrState};
use serde_json::Value;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn run_hidden(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Checks whether any WSL distribution is currently running, WITHOUT starting WSL.
pub fn is_wsl_running() -> bool {
    let Ok(out) = Command::new("wsl.exe")
        .args(["--list", "--running", "--quiet"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    if !out.status.success() || out.stdout.is_empty() {
        return false;
    }
    // `wsl --list` outputs UTF-16LE on Windows.
    let text = if out.stdout.len() >= 2 && out.stdout[1] == 0 {
        let u16s: Vec<u16> = out
            .stdout
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    text.lines().any(|l| !l.trim().trim_start_matches('\u{feff}').is_empty())
}

/// Counts (blocked, done, working, idle, unknown) agents from a `herdr api snapshot` JSON payload.
fn count_herdr_agents(json_text: &str) -> (u16, u16, u16, u16, u16) {
    let Ok(v) = serde_json::from_str::<Value>(json_text) else { return (0, 0, 0, 0, 0) };
    let Some(agents) = v["result"]["snapshot"]["agents"].as_array() else { return (0, 0, 0, 0, 0) };
    let (mut blocked, mut done, mut working, mut idle, mut unknown) = (0u16, 0u16, 0u16, 0u16, 0u16);
    for a in agents {
        match a["agent_status"].as_str().unwrap_or("") {
            "blocked" | "waiting" | "needs_input" | "attention" | "permission" => blocked += 1,
            "done" => done += 1,
            "working" | "running" | "busy" => working += 1,
            "idle" => idle += 1,
            _ => unknown += 1,
        }
    }
    (blocked, done, working, idle, unknown)
}

pub fn read_herdr() -> HerdrState {
    let (win_blocked, win_done, win_working, win_idle, win_unknown) = run_hidden("herdr", &["api", "snapshot"])
        .map(|t| count_herdr_agents(&t))
        .unwrap_or((0, 0, 0, 0, 0));
    let (wsl_blocked, wsl_done, wsl_working, wsl_idle, wsl_unknown) = if is_wsl_running() {
        run_hidden("wsl.exe", &["-e", "bash", "-lc", "herdr api snapshot"])
            .map(|t| count_herdr_agents(&t))
            .unwrap_or((0, 0, 0, 0, 0))
    } else {
        (0, 0, 0, 0, 0)
    };
    HerdrState {
        win_blocked,
        win_done,
        win_working,
        win_idle,
        win_unknown,
        wsl_blocked,
        wsl_done,
        wsl_working,
        wsl_idle,
        wsl_unknown,
    }
}

fn parse_pct(s: &str) -> Option<u8> {
    s.trim().trim_end_matches('%').trim().parse::<u8>().ok().map(|v| v.min(100))
}

/// Reads remaining quota percentages from native Windows `agy usage`.
fn read_agy_usage() -> (Option<u8>, Option<u8>, Option<u8>, Option<u8>) {
    let Some(text) = run_hidden("agy", &["usage"]) else {
        return (None, None, None, None);
    };
    let (mut g5, mut gw, mut c5, mut cw) = (None, None, None, None);
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let group = cols[0].to_ascii_lowercase();
        let kind = cols[1].to_ascii_lowercase();
        let pct = parse_pct(cols[2]);
        if group.contains("gemini") {
            if kind.contains("five hour") {
                g5 = pct;
            } else if kind.contains("weekly") {
                gw = pct;
            }
        } else if group.contains("claude") {
            if kind.contains("five hour") {
                c5 = pct;
            } else if kind.contains("weekly") {
                cw = pct;
            }
        }
    }
    (g5, gw, c5, cw)
}

/// Reads Claude Code remaining quota (100 - utilization) ONLY if WSL is already running.
fn read_claude_code_usage() -> (Option<u8>, Option<u8>, bool) {
    if !is_wsl_running() {
        return (None, None, true);
    }
    let Some(raw) = run_hidden("wsl.exe", &["-e", "bash", "-lc", "cat ~/.claude/.credentials.json 2>/dev/null"]) else {
        return (None, None, false);
    };
    let Ok(creds) = serde_json::from_str::<Value>(&raw) else {
        return (None, None, false);
    };
    let Some(token) = creds["claudeAiOauth"]["accessToken"].as_str().filter(|t| !t.is_empty()) else {
        return (None, None, false);
    };
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .user_agent("claude-code/2.0")
        .build();
    let Ok(resp) = agent
        .get("https://api.anthropic.com/api/oauth/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .call()
    else {
        return (None, None, false);
    };
    let Ok(body) = resp.into_string() else {
        return (None, None, false);
    };
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return (None, None, false);
    };
    let rem = |key: &str| -> Option<u8> {
        let used = v[key]["utilization"].as_f64()?;
        Some((100.0 - used).round().clamp(0.0, 100.0) as u8)
    };
    (rem("five_hour"), rem("seven_day"), false)
}

pub fn read_ai_usage(want_agy: bool, want_claude: bool, prev: AiUsageState) -> AiUsageState {
    let mut state = prev;
    if want_agy {
        let (g5, gw, c5, cw) = read_agy_usage();
        state.agy_gemini_5h = g5;
        state.agy_gemini_week = gw;
        state.agy_claude_5h = c5;
        state.agy_claude_week = cw;
    }
    if want_claude {
        let (c5, cw, wsl_off) = read_claude_code_usage();
        state.claude_code_5h = c5;
        state.claude_code_week = cw;
        state.claude_wsl_off = wsl_off;
    }
    state
}

fn pick_priority_pane_filtered(json_text: &str, want_blocked: bool) -> Option<String> {
    let v = serde_json::from_str::<Value>(json_text).ok()?;
    let agents = v["result"]["snapshot"]["agents"].as_array()?;
    let matches = |a: &&Value| {
        if want_blocked {
            matches!(a["agent_status"].as_str(), Some("blocked" | "waiting" | "needs_input" | "attention" | "permission"))
        } else {
            a["agent_status"].as_str() == Some("done")
        }
    };
    let unfocused = |a: &&Value| a["focused"].as_bool() != Some(true);
    let target = agents.iter().find(|a| matches(a) && unfocused(a)).or_else(|| agents.iter().find(matches))?;
    target["pane_id"].as_str().map(String::from)
}

/// Switches WezTerm to the tab running Windows or WSL Herdr and brings WezTerm to the foreground.
fn focus_wezterm_tab(is_wsl: bool) {
    let Some(userprofile) = std::env::var_os("USERPROFILE") else { return };
    let pids = winsys::process::find("wezterm-gui.exe");
    for pid in &pids {
        let sock = PathBuf::from(&userprofile).join(".local").join("share").join("wezterm").join(format!("gui-sock-{pid}"));
        if !sock.exists() {
            continue;
        }
        let out = Command::new("wezterm")
            .args(["cli", "list", "--format", "json"])
            .env("WEZTERM_UNIX_SOCKET", &sock)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if let Ok(out) = out {
            if out.status.success() {
                if let Ok(Value::Array(panes)) = serde_json::from_slice::<Value>(&out.stdout) {
                    let is_wsl_pane = |p: &Value| {
                        let cwd = p["cwd"].as_str().unwrap_or("");
                        cwd.contains("/home/") || cwd.contains("/root") || (cwd.starts_with("file://") && !cwd.starts_with("file:///"))
                    };
                    let is_herdr_pane = |p: &Value| p["title"].as_str().unwrap_or("").contains(" > ");
                    let chosen = panes
                        .iter()
                        .find(|p| is_herdr_pane(p) && is_wsl_pane(p) == is_wsl)
                        .or_else(|| panes.iter().find(|p| is_wsl_pane(p) == is_wsl));
                    if let Some(pane_id) = chosen.and_then(|p| p["pane_id"].as_u64()) {
                        let _ = Command::new("wezterm")
                            .args(["cli", "activate-pane", "--pane-id", &pane_id.to_string()])
                            .env("WEZTERM_UNIX_SOCKET", &sock)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .creation_flags(CREATE_NO_WINDOW)
                            .status();
                        break;
                    }
                }
            }
        }
    }
    if let Some(&pid) = pids.first() {
        bring_process_to_front(pid);
    }
}

fn bring_process_to_front(target_pid: u32) {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };
    struct Ctx {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn cb(hwnd: HWND, data: LPARAM) -> BOOL {
        let ctx = &mut *(data as *mut Ctx);
        if IsWindowVisible(hwnd) != 0 {
            let mut p = 0u32;
            GetWindowThreadProcessId(hwnd, &mut p);
            if p == ctx.pid {
                ctx.hwnd = hwnd;
                return 0;
            }
        }
        1
    }
    let mut ctx = Ctx { pid: target_pid, hwnd: std::ptr::null_mut() };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
        if !ctx.hwnd.is_null() {
            if IsIconic(ctx.hwnd) != 0 {
                ShowWindow(ctx.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(ctx.hwnd);
        }
    }
}

/// Focuses the next Herdr agent that needs attention: `blocked` first across Win/WSL,
/// then `done` across Win/WSL, switching WezTerm's active tab and bringing it to front.
/// Does nothing if no agent is `blocked` or `done`.
pub fn focus_herdr_agent(scope: HerdrScope) -> Result<(), String> {
    let check_win = matches!(scope, HerdrScope::All | HerdrScope::Windows);
    let check_wsl = matches!(scope, HerdrScope::All | HerdrScope::Wsl) && is_wsl_running();
    let win_snap = if check_win { run_hidden("herdr", &["api", "snapshot"]) } else { None };
    let wsl_snap = if check_wsl { run_hidden("wsl.exe", &["-e", "bash", "-lc", "herdr api snapshot"]) } else { None };

    for want_blocked in [true, false] {
        if let Some(pane_id) = win_snap.as_deref().and_then(|t| pick_priority_pane_filtered(t, want_blocked)) {
            let _ = run_hidden("herdr", &["agent", "focus", &pane_id]);
            focus_wezterm_tab(false);
            return Ok(());
        }
        if let Some(pane_id) = wsl_snap.as_deref().and_then(|t| pick_priority_pane_filtered(t, want_blocked)) {
            let cmd = format!("herdr agent focus {pane_id}");
            let _ = run_hidden("wsl.exe", &["-e", "bash", "-lc", &cmd]);
            focus_wezterm_tab(true);
            return Ok(());
        }
    }
    Ok(())
}
