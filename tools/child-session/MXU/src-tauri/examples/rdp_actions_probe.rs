//! 行为验证：仅查看（EnableWindow）、park（SW_HIDE）、恢复、停止（close）。
//! 直接调用生产模块 `child_session_rdp`，与 Tauri 命令走同一条路径。
use std::time::{Duration, Instant};

use mxu_lib::commands::child_session_rdp as rdp;
use windows::core::HSTRING;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, IsWindowVisible, PeekMessageW,
    TranslateMessage, MSG, PM_REMOVE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;

fn pump_for(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    unsafe {
        while Instant::now() < until {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// 找到 RDP 控件内部接收输入的窗口（UIMainClass），用于检查 EnableWindow 效果。
fn input_window(host: HWND) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW};

    unsafe extern "system" fn cb(window: HWND, param: windows::Win32::Foundation::LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(param.0 as *mut Option<HWND>) };
        let mut buffer = [0u16; 64];
        let len = unsafe { GetClassNameW(window, &mut buffer) };
        if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == "UIMainClass" {
            *out = Some(window);
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }

    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumChildWindows(
            Some(host),
            Some(cb),
            windows::Win32::Foundation::LPARAM(&mut found as *mut _ as isize),
        );
    }
    found
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let class = HSTRING::from("STATIC");
        let title = HSTRING::from("rdp actions probe");
        let window = CreateWindowExW(
            Default::default(),
            &class,
            &title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            60,
            60,
            900,
            700,
            None,
            None,
            None,
            None,
        );
        let Ok(window) = window else {
            println!("window failed");
            return;
        };

        if let Err(err) = rdp::embed(window.0 as isize, 0, 0, 880, 660) {
            println!("embed err: {err}");
            return;
        }
        pump_for(8000);

        let status = rdp::status();
        println!("[connect] running={:?} size={:?}x{:?}", status["running"], status["desktopWidth"], status["desktopHeight"]);

        // 宿主窗口 = 找 class 为 AtlAxWin 的顶层窗口（rdp 模块自己建的）
        let host = find_host();
        let Some(host) = host else {
            println!("host not found");
            let _ = DestroyWindow(window);
            return;
        };
        println!("[host] visible={} ", unsafe { IsWindowVisible(host).as_bool() });

        // 1) 仅查看：输入窗口应被禁用
        println!("view-only on  -> {:?}", rdp::set_view_only(true));
        pump_for(300);
        println!("  host enabled(with viewOnly) = {}", unsafe { IsWindowEnabled(host).as_bool() });
        if let Some(input) = input_window(host) {
            println!("  UIMainClass enabled = {}", unsafe { IsWindowEnabled(input).as_bool() });
        }

        println!("view-only off -> {:?}", rdp::set_view_only(false));
        pump_for(300);
        println!("  host enabled(after off) = {}", unsafe { IsWindowEnabled(host).as_bool() });

        // 2) park：窗口隐藏但连接不断
        println!("park -> {:?}", rdp::park());
        pump_for(1500);
        println!("  可见性 after park = {}", unsafe { IsWindowVisible(host).as_bool() });
        let status = rdp::status();
        println!("  running after park = {:?}", status["running"]);

        // 3) 恢复
        println!("embed again -> {:?}", rdp::embed(window.0 as isize, 0, 0, 880, 660));
        pump_for(2500);
        println!("  可见性 after embed = {}", unsafe { IsWindowVisible(host).as_bool() });
        let status = rdp::status();
        println!("  running after embed = {:?}", status["running"]);

        // 4) 停止
        println!("close -> {:?}", rdp::close());
        pump_for(800);
        let status = rdp::status();
        println!("  running after close = {:?}", status["running"]);

        let _ = DestroyWindow(window);
    }
}

fn find_host() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW};

    unsafe extern "system" fn cb(window: HWND, param: windows::Win32::Foundation::LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(param.0 as *mut Option<HWND>) };
        let mut buffer = [0u16; 64];
        let len = unsafe { GetClassNameW(window, &mut buffer) };
        if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == "AtlAxWin" {
            *out = Some(window);
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }

    let mut found: Option<HWND> = None;
    unsafe {
        let _ = EnumWindows(
            Some(cb),
            windows::Win32::Foundation::LPARAM(&mut found as *mut _ as isize),
        );
    }
    found
}
