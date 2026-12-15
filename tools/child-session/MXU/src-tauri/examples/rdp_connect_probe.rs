//! 用生产代码路径验证：AtlAxWin 宿主 + ConnectToChildSession + Connect 能否连上子会话。
//! 创建的是一个 800x600 的普通顶层窗口，RDP 控件以 WS_CHILD 贴在它上面。
use std::time::{Duration, Instant};

use mxu_lib::commands::child_session_rdp as rdp;
use windows::core::HSTRING;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, PeekMessageW, SetWindowPos, TranslateMessage,
    HWND_TOPMOST, MSG, PM_REMOVE, SWP_SHOWWINDOW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let class = HSTRING::from("STATIC");
        let title = HSTRING::from("rdp connect probe");
        let window = CreateWindowExW(
            Default::default(),
            &class,
            &title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            80,
            80,
            820,
            620,
            None,
            None,
            None,
            None,
        );
        let Ok(window) = window else {
            println!("probe window failed: {window:?}");
            return;
        };
        println!("probe hwnd = {:?}", window);
        // 置顶，方便截图时不被别的窗口挡住
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), 80, 80, 820, 640, SWP_SHOWWINDOW);

        match rdp::embed(window.0 as isize, 0, 0, 800, 580) {
            Ok(()) => println!("embed() ok"),
            Err(err) => println!("embed() err: {err}"),
        }

        let start = Instant::now();
        let mut last = String::new();
        let pump_for = |ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                pump();
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        pump_for(6000);
        println!("[T+6s ] 连接状态 {:?}", rdp::status()["rawConnected"]);
        println!("[T+6s ] park -> {:?}", rdp::park());
        pump_for(5000);
        println!("[T+11s] 隐藏 5s 后 rawConnected = {:?}", rdp::status()["rawConnected"]);
        println!("[T+11s] 重新 embed -> {:?}", rdp::embed(window.0 as isize, 0, 0, 800, 580));
        pump_for(6000);
        println!("[T+17s] 恢复后 rawConnected = {:?}", rdp::status()["rawConnected"]);
        println!("[T+17s] view-only on -> {:?}", rdp::set_view_only(true));
        pump_for(3000);
        println!("[T+20s] 仅查看下 rawConnected = {:?}", rdp::status()["rawConnected"]);
        // 留出时间让外部截图验证是否真的渲染出画面
        while start.elapsed() < Duration::from_secs(40) {
            pump();
            let status = rdp::status();
            let line = status.to_string();
            if line != last {
                println!("[{:>4}ms] {line}", start.elapsed().as_millis());
                last = line;
            }

            std::thread::sleep(Duration::from_millis(400));
        }

        println!("view-only off -> {:?}", rdp::set_view_only(false));
        println!("view-only on  -> {:?}", rdp::set_view_only(true));
        println!("close         -> {:?}", rdp::close());
        let _ = DestroyWindow(window);
    }
}
