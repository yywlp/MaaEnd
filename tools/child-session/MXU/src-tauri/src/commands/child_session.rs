use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Event {
    Launched,
    Log {
        level: String,
        message: String,
    },
    Finished {
        result: RunResult,
        detail: Option<String>,
    },
    Interrupted,
    MonitorFailed {
        detail: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RunResult {
    StartFailed,
    Failed,
    Succeeded,
    Stopped,
}

fn valid_run_id(run_id: &str) -> bool {
    run_id.len() == 32
        && run_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn failed_task_ids(instance: &super::types::InstanceRuntime) -> Vec<i64> {
    instance
        .task_run_state
        .pending_task_ids
        .iter()
        .copied()
        .filter(|id| instance.task_results.get(id) == Some(&super::run_completion::TaskOutcome::Failed))
        .collect()
}

#[tauri::command]
pub fn get_child_session_failed_task_ids(
    state: tauri::State<'_, std::sync::Arc<super::MaaState>>,
    instance_id: String,
) -> Result<Vec<i64>, String> {
    let instances = state.instances.lock().map_err(|err| err.to_string())?;
    Ok(instances.get(&instance_id).map(failed_task_ids).unwrap_or_default())
}

#[tauri::command]
pub fn is_child_session_run() -> bool {
    let cli = super::system::init_cli();
    cfg!(windows) && cli.autostart && cli.child_session_run.as_deref().is_some_and(valid_run_id)
}

/// 启动提示：由 CLI / 环境变量决定的「打开哪个页面」「是否自动连接子会话」。
///
/// - `--child-session-run` 标记任务回传，分身实例从任务页启动。
/// - 调试/自动化可用 `MXU_INITIAL_PAGE=childSession`、`MXU_CHILD_SESSION_AUTOCONNECT=1`。
#[tauri::command]
pub fn child_session_startup_hints() -> serde_json::Value {
    let configured = super::utils::get_app_data_dir()
        .ok()
        .and_then(|data_dir| {
            std::fs::read_to_string(data_dir.join("config/mxu-MaaEnd.json"))
                .ok()
                .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        })
        .and_then(|config| config.pointer("/settings/runInChildSession").and_then(|v| v.as_bool()));
    let configured = configured.or_else(|| {
        std::env::current_dir().ok().and_then(|dir| {
            std::fs::read_to_string(dir.join("config/mxu-MaaEnd.json")).ok().and_then(|content| {
                serde_json::from_str::<serde_json::Value>(&content).ok().and_then(|config| {
                    config.pointer("/settings/runInChildSession").and_then(|v| v.as_bool())
                })
            })
        })
    }).unwrap_or(false);
    let auto_connect = configured
        || std::env::var("MXU_CHILD_SESSION_AUTOCONNECT")
            .map(|value| value == "1")
            .unwrap_or(false);
    let initial_page = std::env::var("MXU_INITIAL_PAGE")
        .ok()
        .or_else(|| auto_connect.then(|| "childSession".to_string()));
    serde_json::json!({ "initialPage": initial_page, "autoConnect": auto_connect })
}

#[tauri::command]
pub fn write_child_session_event(event: Event) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = event;
        Err("Desktop Session requires Windows.".into())
    }
    #[cfg(windows)]
    {
        use std::io::Write;

        let cli = super::system::init_cli();
        let run_id = cli
            .child_session_run
            .as_deref()
            .filter(|id| cli.autostart && valid_run_id(id))
            .ok_or("No Desktop Session run is active.")?;
        if !matches!(event, Event::Log { .. } | Event::Finished { .. }) {
            return Err("Invalid Desktop Session report event.".into());
        }
        let runtime = super::utils::get_exe_directory()?;
        let session_dir = runtime
            .parent()
            .ok_or("Missing Desktop Session directory.")?;
        if runtime.file_name().and_then(|name| name.to_str()) != Some("Runtime") {
            return Err("Desktop Session reports require the child runtime directory.".into());
        }
        let mut line = serde_json::to_vec(&event).map_err(|err| err.to_string())?;
        line.push(b'\n');
        std::fs::OpenOptions::new()
            .append(true)
            .open(report_path(session_dir, run_id))
            .and_then(|mut file| file.write_all(&line))
            .map_err(|err| err.to_string())
    }
}

#[tauri::command]
pub async fn control_child_session_preview(
    window: tauri::WebviewWindow,
    action: String,
    x: Option<i32>,
    y: Option<i32>,
    w: Option<i32>,
    h: Option<i32>,
    value: Option<String>,
) -> Result<serde_json::Value, String> {
    #[cfg(not(windows))]
    {
        let _ = (window, action, x, y, w, h, value);
        Err("Desktop Session requires Windows.".into())
    }
    #[cfg(windows)]
    {
        // 全部动作都在主线程（STA）执行：ATL 宿主窗口与 mstscax 的 COM 调用都不能跨线程裸调。
        let (tx, rx) = std::sync::mpsc::channel::<Result<serde_json::Value, String>>();
        let owner = window.hwnd().map(|handle| handle.0 as isize).unwrap_or(0);
        window
            .run_on_main_thread(move || {
                let result = match action.as_str() {
                    "status" => Ok(super::child_session_rdp::status()),
                    // 前端给的是 CSS 像素矩形 + CSS 视口尺寸；这里按窗口客户区换算成物理像素，
                    // 避免 DPI 缩放 / WebView2 zoom 导致错位。
                    "embed" => match (x, y, w, h) {
                        (Some(x), Some(y), Some(w), Some(h)) => {
                            let viewport = value.as_deref().unwrap_or("").to_string();
                            match preview_bounds_in_window(owner, x, y, w, h, &viewport) {
                                Some((px, py, pw, ph)) => {
                                    super::child_session_rdp::embed(owner, px, py, pw, ph)
                                        .map(|_| serde_json::json!({ "ok": true }))
                                }
                                None => Err("Cannot resolve preview bounds.".into()),
                            }
                        }
                        _ => Err("Missing preview bounds.".into()),
                    },
                    "park" | "detach" => super::child_session_rdp::park()
                        .map(|_| serde_json::json!({ "ok": true })),
                    "view-only" => {
                        let mode = value.as_deref().unwrap_or("toggle").to_string();
                        let current = super::child_session_rdp::status()["viewOnly"]
                            .as_bool()
                            .unwrap_or(true);
                        let only = match mode.as_str() {
                            "on" => Some(true),
                            "off" => Some(false),
                            "toggle" => Some(!current),
                            _ => None,
                        };
                        match only {
                            None => Err(format!("Invalid view-only mode: {mode}")),
                            Some(only) => match super::child_session_rdp::set_view_only(only) {
                                Ok(()) => Ok(serde_json::json!({ "ok": true, "viewOnly": only })),
                                Err(err) => Err(err),
                            },
                        }
                    }
                    "close" => super::child_session_rdp::close()
                        .map(|_| serde_json::json!({ "ok": true })),
                    other => Err(format!("Unsupported preview action: {other}")),
                };
                let _ = tx.send(result);
            })
            .map_err(|err| err.to_string())?;
        rx.recv().map_err(|err| err.to_string())?
    }
}

/// 把 CSS 像素矩形换算成窗口客户区内的物理像素矩形（WS_CHILD 坐标相对于父窗口客户区左上角）。
#[cfg(windows)]
fn preview_bounds_in_window(
    owner: isize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    viewport: &str,
) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    let hwnd = HWND(owner as *mut std::ffi::c_void);
    if hwnd.0.is_null() {
        return None;
    }
    let mut client = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
        return None;
    }

    // viewport 形如 "2560x1392"（CSS 像素）；缺省时按 dpr=1 处理
    let (vw, vh) = viewport
        .split_once('x')
        .and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)))
        .unwrap_or((client.right as f32, client.bottom as f32));
    if vw <= 0.0 || vh <= 0.0 {
        return None;
    }
    let scale_x = client.right as f32 / vw;
    let scale_y = client.bottom as f32 / vh;
    log::info!(
        "[rdp] bounds css=({x},{y},{w}x{h}) viewport=({vw}x{vh}) client=({}x{}) scale=({scale_x:.3},{scale_y:.3})",
        client.right, client.bottom
    );

    // 前端给的矩形先换算成客户区物理像素，再裁到客户区内
    let mut left = (x as f32 * scale_x).round() as i32;
    let mut top = (y as f32 * scale_y).round() as i32;
    let mut width = (w as f32 * scale_x).round() as i32;
    let mut height = (h as f32 * scale_y).round() as i32;

    if left < 0 {
        width += left;
        left = 0;
    }
    if top < 0 {
        height += top;
        top = 0;
    }
    width = width.min(client.right - left);
    height = height.min(client.bottom - top);
    if width < 64 || height < 64 {
        return None;
    }

    // 在裁剪后的区域里放最大的 16:9 矩形并居中（客户区相对坐标，不加屏幕原点）
    let ratio = 16.0 / 9.0;
    let mut fit_w = width;
    let mut fit_h = (width as f32 / ratio).round() as i32;
    if fit_h > height {
        fit_h = height;
        fit_w = (height as f32 * ratio).round() as i32;
    }
    let px = left + (width - fit_w) / 2;
    let py = top + (height - fit_h) / 2;
    Some((px, py, fit_w, fit_h))
}

#[tauri::command]
pub fn start_child_session_app_sweeper(apps: Vec<String>) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let _ = apps;
        Ok(())
    }
    #[cfg(windows)]
    {
        if !is_child_session_run() {
            return Ok(());
        }
        let targets = normalize_close_apps(apps);
        if targets.is_empty() {
            return Ok(());
        }
        tauri::async_runtime::spawn(async move {
            for _ in 0..30 {
                let targets_clone = targets.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    sweep_apps_in_current_session(&targets_clone)
                })
                .await;
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        });
        Ok(())
    }
}

/// 规范化“分身内自动关闭”的程序名：去空白、统一小写、补 `.exe`，并保护关键进程。
#[cfg(windows)]
fn normalize_close_apps(apps: Vec<String>) -> std::collections::HashSet<String> {
    const PROTECTED: [&str; 4] = ["maaend.exe", "endfield.exe", "explorer.exe", "dwm.exe"];
    let mut set = std::collections::HashSet::new();
    for raw in apps {
        let name = raw.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let name = if name.ends_with(".exe") {
            name
        } else {
            format!("{name}.exe")
        };
        if PROTECTED.contains(&name.as_str()) {
            continue;
        }
        set.insert(name);
    }
    set
}

/// 只在**当前会话**里结束匹配的进程（该命令由子会话内的 MaaEnd 调用，所以不会动到主桌面）。
#[cfg(windows)]
fn sweep_apps_in_current_session(targets: &std::collections::HashSet<String>) -> u32 {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let session = current_session_id();
    let filter = match session {
        Some(id) => format!("SESSION eq {id}"),
        None => return 0,
    };

    let Ok(output) = std::process::Command::new("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return 0;
    };

    let mut killed = 0u32;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    for line in text.lines() {
        let mut fields = line.split("\",\"");
        let Some(image) = fields.next() else { continue };
        let image = image.trim_matches('"').to_ascii_lowercase();
        if image.is_empty() || !targets.contains(&image) {
            continue;
        }
        let Some(pid) = fields.next().map(|s| s.trim_matches('"')) else { continue };
        if std::process::Command::new("taskkill")
            .args(["/F", "/PID", pid])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            killed += 1;
        }
    }
    killed
}

/// 当前进程所在的 Windows 会话号（用于把清理范围限制在本会话内）。
#[cfg(windows)]
fn current_session_id() -> Option<u32> {
    #[link(name = "kernel32")]
    extern "system" {
        fn ProcessIdToSessionId(pid: u32, session_id: *mut u32) -> i32;
    }
    let mut session = 0u32;
    let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    (ok != 0).then_some(session)
}

#[cfg(windows)]
fn report_path(session_dir: &std::path::Path, run_id: &str) -> std::path::PathBuf {
    session_dir
        .join("TaskReports")
        .join(format!("{run_id}.jsonl"))
}

#[cfg(windows)]
pub struct ReportFile {
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
}

#[cfg(windows)]
impl Drop for ReportFile {
    fn drop(&mut self) {
        self.file.take();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
pub fn create_report(session_dir: &std::path::Path, run_id: &str) -> Result<ReportFile, String> {
    if !valid_run_id(run_id) {
        return Err("Invalid Desktop Session run ID.".into());
    }
    std::fs::create_dir_all(session_dir.join("TaskReports")).map_err(|err| err.to_string())?;
    let path = report_path(session_dir, run_id);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|err| err.to_string())?;
    Ok(ReportFile {
        path,
        file: Some(file),
    })
}

#[cfg(windows)]
pub async fn monitor(mut report: ReportFile, pid: u32, on_event: tauri::ipc::Channel<Event>) {
    if on_event.send(Event::Launched).is_err() {
        return;
    }
    let Some(file) = report.file.take() else {
        return;
    };
    if let Err(detail) = relay_report(file, pid, |event| {
        on_event.send(event).map_err(|err| err.to_string())
    })
    .await
    {
        let _ = on_event.send(Event::MonitorFailed { detail });
    }
}

#[cfg(windows)]
async fn relay_report(
    report: std::fs::File,
    pid: u32,
    mut emit: impl FnMut(Event) -> Result<(), String>,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use winsafe::{co, HPROCESS};

    let process = match HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, pid) {
        Ok(process) => Some(process),
        Err(co::ERROR::INVALID_PARAMETER) => None,
        Err(err) => return Err(err.to_string()),
    };
    let mut report = BufReader::new(report);
    let mut line = Vec::new();
    loop {
        let running = match &process {
            Some(process) => {
                process
                    .WaitForSingleObject(Some(0))
                    .map_err(|err| err.to_string())?
                    == co::WAIT::TIMEOUT
            }
            None => false,
        };
        while report
            .read_until(b'\n', &mut line)
            .map_err(|err| err.to_string())?
            > 0
        {
            // Keep an incomplete write until the next read.
            if !line.ends_with(b"\n") {
                break;
            }
            let event: Event = serde_json::from_slice(&line).map_err(|err| err.to_string())?;
            line.clear();
            let finished = matches!(event, Event::Finished { .. });
            emit(event)?;
            if finished {
                return Ok(());
            }
        }
        if !running {
            return emit(Event::Interrupted);
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{Seek, Write};

    async fn collect_report(content: &[u8], pid: u32) -> Vec<Event> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(content).unwrap();
        file.rewind().unwrap();
        let mut events = Vec::new();
        relay_report(file, pid, |event| {
            events.push(event);
            Ok(())
        })
        .await
        .unwrap();
        events
    }

    #[test]
    fn failed_tasks_follow_queue_order_and_skip_tasks_without_results() {
        let mut instance = super::super::types::InstanceRuntime::default();
        instance.task_run_state.pending_task_ids = vec![40, 20, 30, 10];
        instance.task_results.extend([(10, false), (40, false), (20, true), (50, false)]);
        assert_eq!(failed_task_ids(&instance), vec![40, 10]);
    }

    #[tokio::test]
    async fn relays_error_before_terminal_result() {
        let mut records = Vec::new();
        writeln!(
            records,
            "{}",
            r#"{"kind":"log","level":"error","message":"启动游戏失败"}"#
        )
        .unwrap();
        writeln!(
            records,
            "{}",
            r#"{"kind":"finished","result":"startFailed"}"#
        )
        .unwrap();
        let events = collect_report(&records, std::process::id()).await;
        assert!(matches!(&events[..], [
            Event::Log { level, message },
            Event::Finished { result: RunResult::StartFailed, .. },
        ] if level == "error" && message == "启动游戏失败"));
    }

    #[tokio::test]
    async fn missing_process_with_partial_record_reports_interruption() {
        let events = collect_report(br#"{"kind":"log""#, 0).await;
        assert!(matches!(&events[..], [Event::Interrupted]));
    }

    #[test]
    fn report_file_is_removed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let run_id = "0123456789abcdef0123456789abcdef";
        let path = report_path(dir.path(), run_id);
        {
            let _report = create_report(dir.path(), run_id).unwrap();
            assert!(path.is_file());
        }
        assert!(!path.exists());
    }
}

