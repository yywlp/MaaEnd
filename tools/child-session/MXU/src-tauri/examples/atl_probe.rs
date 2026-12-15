//! 最小验证：atl.dll 的 AtlAxWinInit + AtlAxWin 窗口能否实例化 mstscax 的 RDP ActiveX。
//! 只创建一个隐藏的 WS_POPUP 探针窗口，不连接、不影响系统。
use std::ffi::c_void;

use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoInitializeEx, IDispatch, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_POPUP, WS_VISIBLE,
};

const RDP_CLSID: &str = "{8B918B82-7985-4C24-89DF-C33AD2BBFBCD}";

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: PCWSTR) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
}

type InitFn = unsafe extern "system" fn() -> i32;
type GetControlFn = unsafe extern "system" fn(HWND, *mut *mut c_void) -> windows::core::HRESULT;

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let module_name = HSTRING::from("atl.dll");
        let module = LoadLibraryW(PCWSTR(module_name.as_ptr()));
        println!("atl.dll = {module}");
        if module == 0 {
            return;
        }
        let init_addr = GetProcAddress(module, b"AtlAxWinInit\0".as_ptr());
        let get_addr = GetProcAddress(module, b"AtlAxGetControl\0".as_ptr());
        println!("AtlAxWinInit = {:?}, AtlAxGetControl = {:?}", init_addr, get_addr);
        if init_addr.is_null() || get_addr.is_null() {
            return;
        }
        let init: InitFn = std::mem::transmute(init_addr);
        let ok = init();
        println!("AtlAxWinInit() -> {ok}");

        let class = HSTRING::from("AtlAxWin");
        let content = HSTRING::from(RDP_CLSID);
        let hwnd = CreateWindowExW(
            Default::default(),
            &class,
            &content,
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            200,
            150,
            None,
            None,
            None,
            None,
        );
        println!("CreateWindowExW(AtlAxWin) -> {hwnd:?}");
        let Ok(hwnd) = hwnd else { return };

        let get_control: GetControlFn = std::mem::transmute(get_addr);
        let mut raw: *mut c_void = std::ptr::null_mut();
        let hr = get_control(hwnd, &mut raw);
        println!("AtlAxGetControl -> hr={hr:?} unknown={raw:?}");
        if hr.is_ok() && !raw.is_null() {
            let unknown: windows::core::IUnknown =
                windows::core::Interface::from_raw(raw);
            match unknown.cast::<IDispatch>() {
                Ok(dispatch) => {
                    let mut id = 0i32;
                    let name = HSTRING::from("Server");
                    let query = dispatch.GetIDsOfNames(
                        &windows::core::GUID::zeroed(),
                        &PCWSTR(name.as_ptr()),
                        1,
                        0,
                        &mut id,
                    );
                    println!("GetIDsOfNames(\"Server\") -> {query:?} dispid={id}");
                }
                Err(err) => println!("QueryInterface(IDispatch) 失败: {err:?}"),
            }
        }
        let _ = DestroyWindow(hwnd);
    }
}
