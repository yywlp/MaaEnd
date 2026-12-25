//! 进程内 RDP ActiveX 宿主（对标 ok-bd2 的 `ok/ui/qt/child_session/rdp_view.py`）。
//!
//! 做法与 ok-bd2 一致：
//! 1. `atl.dll` 的 `AtlAxWinInit()` 注册 ATL 的 ActiveX 宿主窗口类 `AtlAxWin`；
//! 2. `CreateWindowExW(0, "AtlAxWin", "<CLSID>", WS_CHILD | WS_CLIPCHILDREN, ...)`，
//!    直接作为 MXU 主窗口的 `WS_CHILD` 子窗口；
//!    **但 WebView2 用 DirectComposition 渲染，会把兄弟 HWND 整块盖住（画面全黑）**，
//!    所以还要在 webview 窗口上用 `SetWindowRgn` 在预览区「挖洞」，RDP 子窗口才露得出来
//!    （见 `punch_webview_hole`）；页面切换/收起时把洞撤掉；
//! 3. `AtlAxGetControl` 取 `IUnknown` → `QueryInterface` 成 `IDispatch`；
//! 4. 属性/方法按名字走 `IDispatch`（windows-rs 没有生成 mstscax 接口），
//!    `IMsRdpExtendedSettings::Property("ConnectToChildSession")` 走手写 vtable；
//! 5. 仅查看用 `EnableWindow(hwnd, false)`（与 ok-bd2 相同，不影响 WM_PAINT）。
//!
//! 约束：所有函数必须在 Tauri 主线程（STA）调用。

#![cfg(windows)]

use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::{Interface, BSTR, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, VARIANT_BOOL};
use windows::Win32::System::Com::{
    CoInitializeEx, IDispatch, DISPATCH_METHOD, DISPATCH_PROPERTYGET,
    DISPATCH_PROPERTYPUT, DISPPARAMS, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BOOL, VT_BSTR, VT_I4};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumChildWindows, IsWindow, SetWindowPos, ShowWindow, HWND_TOP,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNA, WS_CHILD, WS_CLIPCHILDREN,
};

/// `MsRdpClient9NotSafeForScripting`（与 ok-bd2 相同）
pub const RDP_CLSID: &str = "{8B918B82-7985-4C24-89DF-C33AD2BBFBCD}";

/// `IID_IMsRdpExtendedSettings`（从 mstscax 类型库读出：{302D8188-0052-4807-806A-362B628F9AC5}）
const IID_EXTENDED: GUID = GUID::from_u128(0x302D_8188_0052_4807_806A_362B_628F_9AC5);

/// `IID_IMsRdpClientNonScriptable3`（{B3378D90-0728-45C7-8ED7-B6159FB92219}）
const IID_NONSCRIPTABLE3: GUID = GUID::from_u128(0xB337_8D90_0728_45C7_8ED7_B615_9FB9_2219);
/// `PromptForCredentials` 的 put 在 `IMsRdpClientNonScriptable3` 的 vtable 槽位（0 = QueryInterface）
const SLOT_PUT_PROMPT_FOR_CREDENTIALS: usize = 19;

/// `DISPID_PROPERTYPUT`
const DISPID_PROPERTYPUT: i32 = -3;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: PCWSTR) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
}

type AtlAxWinInitFn = unsafe extern "system" fn() -> i32;
type AtlAxGetControlFn =
    unsafe extern "system" fn(hwnd: HWND, unknown: *mut *mut c_void) -> windows::core::HRESULT;

struct RdpHost {
    /// 宿主窗口的 owner（MXU 主窗口）
    owner: isize,
    hwnd: isize,
    disp: IDispatch,
    view_only: bool,
    connected: bool,
    /// 宿主窗口当前是否正在子会话页的预览槽里展示（embed 后 true，park 后 false）。
    /// 仅预连接（`ensure_connected_hidden`）出来的宿主必须保持隐藏。
    visible: bool,
}

// SAFETY: 宿主只在主线程使用；IDispatch 是进程内 COM 指针，跨线程仅用于 Mutex 保护下的存取。
unsafe impl Send for RdpHost {}

static HOST: Mutex<Option<RdpHost>> = Mutex::new(None);

fn atl_proc(name: &str) -> windows::core::Result<*const c_void> {
    unsafe {
        let module_name = HSTRING::from("atl.dll");
        let module = LoadLibraryW(PCWSTR(module_name.as_ptr()));
        if module == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let symbol = format!("{name}\0");
        let address = GetProcAddress(module, symbol.as_ptr());
        if address.is_null() {
            return Err(windows::core::Error::from_win32());
        }
        Ok(address)
    }
}

// ---------- VARIANT 构造 ----------

fn var_bool(value: bool) -> VARIANT {
    let mut var: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = VARIANT_BOOL(if value { -1 } else { 0 });
    }
    var
}

fn var_i32(value: i32) -> VARIANT {
    let mut var: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = value;
    }
    var
}

fn var_bstr(value: &str) -> VARIANT {
    let mut var: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BSTR;
        inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(value));
    }
    var
}

fn var_clear(var: &mut VARIANT) {
    unsafe {
        let _ = VariantClear(var);
    }
}

// ---------- IDispatch 调用 ----------

fn dispid_of(disp: &IDispatch, name: &str) -> windows::core::Result<i32> {
    let wide = HSTRING::from(name);
    let mut id = 0i32;
    unsafe {
        disp.GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide.as_ptr()), 1, 0, &mut id)?;
    }
    Ok(id)
}

fn call_method(disp: &IDispatch, name: &str) -> windows::core::Result<()> {
    let id = dispid_of(disp, name)?;
    let params = DISPPARAMS::default();
    unsafe {
        disp.Invoke(id, &GUID::zeroed(), 0, DISPATCH_METHOD, &params, None, None, None)
    }
}

fn put_variant(disp: &IDispatch, name: &str, value: &mut VARIANT) -> windows::core::Result<()> {
    let id = dispid_of(disp, name)?;
    let mut named = DISPID_PROPERTYPUT;
    let params = DISPPARAMS {
        rgvarg: value as *mut VARIANT,
        rgdispidNamedArgs: &mut named as *mut i32,
        cArgs: 1,
        cNamedArgs: 1,
    };
    unsafe {
        disp.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_PROPERTYPUT,
            &params,
            None,
            None,
            None,
        )
    }
}

fn put_bool(disp: &IDispatch, name: &str, value: bool) -> windows::core::Result<()> {
    let mut var = var_bool(value);
    let result = put_variant(disp, name, &mut var);
    var_clear(&mut var);
    result
}

fn put_i32(disp: &IDispatch, name: &str, value: i32) -> windows::core::Result<()> {
    let mut var = var_i32(value);
    let result = put_variant(disp, name, &mut var);
    var_clear(&mut var);
    result
}

fn put_str(disp: &IDispatch, name: &str, value: &str) -> windows::core::Result<()> {
    let mut var = var_bstr(value);
    let result = put_variant(disp, name, &mut var);
    var_clear(&mut var);
    result
}

fn get_bool(disp: &IDispatch, name: &str) -> windows::core::Result<bool> {
    let id = dispid_of(disp, name)?;
    let params = DISPPARAMS::default();
    let mut result: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        disp.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_PROPERTYGET,
            &params,
            Some(&mut result as *mut VARIANT),
            None,
            None,
        )?;
        let inner = &*result.Anonymous.Anonymous;
        let value = inner.Anonymous.boolVal.0 != 0;
        var_clear(&mut result);
        Ok(value)
    }
}

fn get_i32(disp: &IDispatch, name: &str) -> windows::core::Result<i32> {
    let id = dispid_of(disp, name)?;
    let params = DISPPARAMS::default();
    let mut result: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        disp.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_PROPERTYGET,
            &params,
            Some(&mut result as *mut VARIANT),
            None,
            None,
        )?;
        let inner = &*result.Anonymous.Anonymous;
        Ok(inner.Anonymous.lVal)
    }
}

fn get_object(disp: &IDispatch, name: &str) -> windows::core::Result<IDispatch> {
    let id = dispid_of(disp, name)?;
    let params = DISPPARAMS::default();
    let mut result: VARIANT = unsafe { std::mem::zeroed() };
    unsafe {
        disp.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_PROPERTYGET,
            &params,
            Some(&mut result as *mut VARIANT),
            None,
            None,
        )?;
        let inner = &*result.Anonymous.Anonymous;
        let raw = match &*inner.Anonymous.pdispVal {
            Some(dispatch) => dispatch.clone(),
            None => return Err(windows::core::Error::from_win32()),
        };
        Ok(raw)
    }
}

// ---------- IMsRdpExtendedSettings（手写 vtable）----------

#[repr(C)]
struct ExtendedVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    // 类型库里 _set_Property 在槽位 3，_get_Property 在槽位 4（comtypes 给的就是这个顺序）
    put_property: unsafe extern "system" fn(*mut c_void, BSTR, *mut VARIANT) -> i32,
    get_property: unsafe extern "system" fn(*mut c_void, BSTR, *mut VARIANT) -> i32,
}

fn get_extended_bool(disp: &IDispatch, name: &str) -> windows::core::Result<bool> {
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        disp.query(&IID_EXTENDED, &mut raw).ok()?;
        let vtable = *(raw as *const *const ExtendedVtbl);
        let mut value = var_bool(false);
        let hr = ((*vtable).get_property)(raw, BSTR::from(name), &mut value);
        let inner = &*value.Anonymous.Anonymous;
        let result = inner.Anonymous.boolVal.0 != 0;
        ((*vtable).release)(raw);
        var_clear(&mut value);
        if hr < 0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(hr)));
        }
        Ok(result)
    }
}

fn set_connect_to_child_session(disp: &IDispatch) -> windows::core::Result<()> {
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        disp.query(&IID_EXTENDED, &mut raw).ok()?;
        let vtbl = *(raw as *const *const ExtendedVtbl);
        let mut value = var_bool(true);
        let hr = ((*vtbl).put_property)(raw, BSTR::from("ConnectToChildSession"), &mut value);
        ((*vtbl).release)(raw);
        var_clear(&mut value);
        if hr < 0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(hr)));
        }
    }
    Ok(())
}


/// `IMsRdpClientNonScriptable3::put_PromptForCredentials`：不弹凭据框，靠子会话令牌自动登录。
fn set_prompt_for_credentials(disp: &IDispatch, allow_prompt: bool) -> windows::core::Result<()> {
    unsafe {
        let mut raw: *mut c_void = std::ptr::null_mut();
        disp.query(&IID_NONSCRIPTABLE3, &mut raw).ok()?;
        let vtable = *(raw as *const *const *const c_void);
        let putter: unsafe extern "system" fn(*mut c_void, VARIANT_BOOL) -> i32 =
            std::mem::transmute(*vtable.add(SLOT_PUT_PROMPT_FOR_CREDENTIALS));
        let hr = putter(raw, VARIANT_BOOL(if allow_prompt { -1 } else { 0 }));
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtable.add(2));
        release(raw);
        if hr < 0 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(hr)));
        }
    }
    Ok(())
}


// ---------- 残留子会话清理 ----------

#[link(name = "wtsapi32")]
extern "system" {
    fn WTSGetChildSessionId(session_id: *mut u32) -> i32;
    fn WTSQuerySessionInformationW(
        server: *mut c_void,
        session_id: u32,
        info_class: u32,
        buffer: *mut *mut u16,
        bytes_returned: *mut u32,
    ) -> i32;
    fn WTSFreeMemory(memory: *mut c_void);
    /// 直接调 API 注销会话，不开 `logoff.exe` 进程（会弹黑色控制台窗口）。
    fn WTSLogoffSession(server: *mut c_void, session_id: u32, wait: i32) -> i32;
}

/// `WTS_INFO_CLASS::WTSConnectState`
const WTS_CONNECT_STATE: u32 = 8;
const WTS_DISCONNECTED: u32 = 4;
const WTS_RESET: u32 = 6;

/// 注销当前的子会话（分身里所有程序一起退出）。
///
/// 「停止」按钮和关闭主窗口时调用：只 `Disconnect` 的话分身里的 MaaEnd 还会继续跑，
/// 下次启动就会撞上「already open in Desktop Session」。
pub fn logoff_child_session() -> bool {
    let mut session_id = u32::MAX;
    let ok = unsafe { WTSGetChildSessionId(&mut session_id) };
    if ok == 0 || session_id == u32::MAX {
        return false;
    }
    let wait = 1i32;
    let result = unsafe { WTSLogoffSession(std::ptr::null_mut(), session_id, wait) };
    if result == 0 {
        log::warn!("WTSLogoffSession({session_id}) 失败");
        return false;
    }
    log::info!("已注销子会话 session {session_id}");
    true
}

/// 连接前清理「断开/重置」状态的残留子会话。
///
/// 上一次连接异常结束时，Windows 会保留一个 blocked 的子会话，
/// 这时再连会被拒绝并弹「已登录到另一个被阻止的会话」。
/// 清理用 `WTSLogoffSession`（同步等待，不开子进程）。
fn clear_stale_child_session() {
    let mut session_id = u32::MAX;
    let ok = unsafe { WTSGetChildSessionId(&mut session_id) };
    if ok == 0 || session_id == u32::MAX {
        return;
    }

    let mut buffer: *mut u16 = std::ptr::null_mut();
    let mut bytes = 0u32;
    let queried = unsafe {
        WTSQuerySessionInformationW(
            std::ptr::null_mut(),
            session_id,
            WTS_CONNECT_STATE,
            &mut buffer,
            &mut bytes,
        )
    };
    let mut state = u32::MAX;
    if queried != 0 && !buffer.is_null() && bytes >= 4 {
        state = unsafe { *(buffer as *const u32) };
        unsafe { WTSFreeMemory(buffer as *mut c_void) };
    }

    if state == WTS_DISCONNECTED || state == WTS_RESET {
        log::info!("清理残留子会话 session {session_id}（state={state}）");
        let wait = 1i32; // 同步等待注销完成
        let ok = unsafe { WTSLogoffSession(std::ptr::null_mut(), session_id, wait) };
        if ok == 0 {
            log::warn!("WTSLogoffSession({session_id}) 失败");
        }
    }
}

// ---------- 凭据（Windows 凭据管理器）----------

#[repr(C)]
struct CredentialW {
    flags: u32,
    type_: u32,
    target_name: *const u16,
    comment: *const u16,
    last_written: u64,
    credential_blob_size: u32,
    credential_blob: *const u8,
    persist: u32,
    attribute_count: u32,
    attributes: *const c_void,
    target_alias: *const u16,
    user_name: *const u16,
}

#[link(name = "advapi32")]
extern "system" {
    fn CredReadW(target: PCWSTR, cred_type: u32, flags: u32, credential: *mut *mut CredentialW) -> i32;
    fn CredFree(buffer: *const c_void);
}

const CRED_TYPE_GENERIC: u32 = 1;

fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

/// 读凭据：先用本项目的 target，再退回 ok-bd2 用过的 target（同一台机器上通常已经填过）。
fn load_credentials() -> Option<(String, String)> {
    const TARGETS: [&str; 2] = ["maaend/child-session/localhost", "ok-script/child-session/localhost"];
    for target in TARGETS {
        let wide = HSTRING::from(target);
        let mut raw: *mut CredentialW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(PCWSTR(wide.as_ptr()), CRED_TYPE_GENERIC, 0, &mut raw) };
        if ok == 0 || raw.is_null() {
            continue;
        }
        let (user, password) = unsafe {
            let cred = &*raw;
            let user = wide_to_string(cred.user_name);
            let bytes = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize)
                    .to_vec()
            };
            CredFree(raw as *const c_void);
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            let end = units.iter().position(|c| *c == 0).unwrap_or(units.len());
            (user, String::from_utf16_lossy(&units[..end]))
        };
        if !user.is_empty() || !password.is_empty() {
            return Some((user, password));
        }
    }
    None
}

/// 量出控件渲染面（`UIContainerClass`）的屏幕矩形。
fn inner_surface_rect(host: HWND) -> Option<(i32, i32, i32, i32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect};

    unsafe extern "system" fn cb(window: HWND, param: LPARAM) -> BOOL {
        let out = unsafe { &mut *(param.0 as *mut Option<(i32, i32, i32, i32)>) };
        let mut buffer = [0u16; 64];
        let len = unsafe { GetClassNameW(window, &mut buffer) };
        if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == "UIContainerClass" {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(window, &mut rect) }.is_ok() {
                *out = Some((
                    rect.left,
                    rect.top,
                    (rect.right - rect.left).max(0),
                    (rect.bottom - rect.top).max(0),
                ));
            }
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut found: Option<(i32, i32, i32, i32)> = None;
    unsafe {
        let _ = EnumChildWindows(
            Some(host),
            Some(cb),
            LPARAM(&mut found as *mut _ as isize),
        );
    }
    found
}

// ---------- WebView2 挖洞 ----------

/// 在 WebView2 的子窗口上「挖洞」，让底下的 `WS_CHILD` RDP 控件露出来。
///
/// WebView2 用 DirectComposition 渲染，兄弟 HWND 无论 z 序都被它盖住（表现为画面全黑）。
/// 把 webview 窗口的区域（`SetWindowRgn`）裁掉预览区，RDP 子窗口就能正常显示。
fn punch_webview_hole(owner: HWND, slot: (i32, i32, i32, i32), enable: bool) -> bool {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, SetWindowRgn, ERROR, RGN_DIFF,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetClientRect};

    unsafe extern "system" fn find_webview(window: HWND, param: LPARAM) -> BOOL {
        let out = unsafe { &mut *(param.0 as *mut Option<HWND>) };
        let mut buffer = [0u16; 128];
        let len = unsafe { GetClassNameW(window, &mut buffer) };
        if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == "WRY_WEBVIEW" {
            *out = Some(window);
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut webview: Option<HWND> = None;
    unsafe {
        let _ = EnumChildWindows(
            Some(owner),
            Some(find_webview),
            LPARAM(&mut webview as *mut _ as isize),
        );
    }
    let Some(webview) = webview else {
        return false;
    };

    if !enable {
        // 恢复整块区域，页面恢复正常绘制
        unsafe {
            let _ = SetWindowRgn(webview, None, true);
        }
        return true;
    }

    unsafe {
        let mut client = RECT::default();
        if GetClientRect(webview, &mut client).is_err() {
            return false;
        }
        let mut client_origin = POINT { x: 0, y: 0 };
        if !ClientToScreen(webview, &mut client_origin).as_bool() {
            return false;
        }
        let (sx, sy, sw, sh) = slot;
        let left = sx - client_origin.x;
        let top = sy - client_origin.y;
        let right = left + sw;
        let bottom = top + sh;

        let full = CreateRectRgn(0, 0, client.right, client.bottom);
        let hole = CreateRectRgn(left, top, right, bottom);
        let mode = CombineRgn(Some(full), Some(full), Some(hole), RGN_DIFF);
        let _ = windows::Win32::Graphics::Gdi::DeleteObject(hole.into());
        if mode.0 == ERROR {
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(full.into());
            return false;
        }
        // 区域交给系统管理，不要再释放
        SetWindowRgn(webview, Some(full), true) != 0
    }
}

// ---------- 宿主窗口 ----------

fn ensure_host(owner: isize, width: i32, height: i32) -> windows::core::Result<isize> {
    let mut guard = HOST.lock().unwrap();
    if let Some(host) = guard.as_ref() {
        let hwnd = HWND(host.hwnd as *mut c_void);
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Ok(host.hwnd);
        }
        *guard = None;
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let init: AtlAxWinInitFn = std::mem::transmute(atl_proc("AtlAxWinInit")?);
        if init() == 0 {
            return Err(windows::core::Error::from_win32());
        }

        let class = HSTRING::from("AtlAxWin");
        let content = HSTRING::from(RDP_CLSID);

        // 与 ok-bd2 一致：保持主线程原生 DPI 上下文创建 WS_CHILD 宿主，
        // 避免 DPI_AWARENESS_CONTEXT_UNAWARE 导致 1.5x/1.27x 虚拟化缩放错位。
        let hwnd = CreateWindowExW(
            Default::default(),
            &class,
            &content,
            WS_CHILD | WS_CLIPCHILDREN,
            0,
            0,
            width.max(64),
            height.max(64),
            Some(HWND(owner as *mut c_void)),
            None,
            None,
            None,
        )
        .map_err(|err| err)?;

        let get_control: AtlAxGetControlFn = std::mem::transmute(atl_proc("AtlAxGetControl")?);
        let mut raw: *mut c_void = std::ptr::null_mut();
        let hr = get_control(hwnd, &mut raw);
        if hr.is_err() || raw.is_null() {
            return Err(windows::core::Error::from_hresult(hr));
        }
        let control: windows::core::IUnknown = Interface::from_raw(raw);
        let disp: IDispatch = control.cast()?;

        // 基础属性：固定标准 1920x1080 远端分辨率，由 SmartSizing 自动缩放到预览槽大小，
        // 既保证分身内游戏分辨率标准（MaaEnd 识图稳定），又不会把宿主窗口撑爆。
        let _ = put_str(&disp, "Server", "localhost");
        let _ = put_i32(&disp, "DesktopWidth", 1920);
        let _ = put_i32(&disp, "DesktopHeight", 1080);
        let _ = put_bool(&disp, "FullScreen", false);
        if let Ok(advanced) = get_object(&disp, "AdvancedSettings9") {
            let _ = put_bool(&advanced, "SmartSizing", true);
            let _ = put_bool(&advanced, "EnableCredSspSupport", true);

            // 子会话 RDP 必须以当前用户身份登录，密码来自 Windows 凭据管理器
            match load_credentials() {
                Some((user, password)) => {
                    let _ = put_str(&disp, "UserName", &user);
                    let _ = put_str(&disp, "Domain", ".");
                    let _ = put_str(&advanced, "ClearTextPassword", &password);
                }
                None => eprintln!(
                    "未找到子会话凭据（maaend/child-session/localhost 或 ok-script/child-session/localhost）"
                ),
            }
        }
        // 自动登录：不弹凭据框（子会话用同用户令牌，靠 ConnectToChildSession 直连）
        if let Err(err) = set_prompt_for_credentials(&disp, false) {
            log::warn!("PromptForCredentials=false 失败: {err:?}");
        }
        // 关键：这条让控件连到 Windows 子会话而不是普通 RDP 主机
        if let Err(err) = set_connect_to_child_session(&disp) {
            log::warn!("ConnectToChildSession 设置失败: {err:?}");
        } else {
            match get_extended_bool(&disp, "ConnectToChildSession") {
                Ok(value) => log::info!("ConnectToChildSession 回读 = {value}"),
                Err(err) => log::warn!("ConnectToChildSession 回读失败: {err:?}"),
            }
        }

        let handle = hwnd.0 as isize;
        *guard = Some(RdpHost {
            owner,
            hwnd: handle,
            disp,
            view_only: true,
            connected: false,
            visible: false,
        });
        Ok(handle)
    }
}

// ---------- 对外动作 ----------

pub fn embed(owner: isize, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
    let handle = ensure_host(owner, w, h).map_err(|err| format!("RDP 宿主创建失败：{err}"))?;
    let mut guard = HOST.lock().unwrap();
    let host = guard.as_mut().ok_or_else(|| "RDP 宿主未初始化".to_string())?;

    // 调用方（child_session.rs）已经按客户区裁剪并适配成 16:9（客户区相对物理像素坐标）
    let (px, py, win_w, win_h) = (x, y, w, h);

    unsafe {
        SetWindowPos(
            HWND(handle as *mut c_void),
            Some(HWND_TOP),
            px,
            py,
            win_w,
            win_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
        .map_err(|err| err.to_string())?;
        let _ = ShowWindow(HWND(handle as *mut c_void), SW_SHOWNA);
        let _ = EnableWindow(HWND(handle as *mut c_void), !host.view_only);
        host.visible = true;
    }

    // 让 WebView2 在预览区精确「挖洞」，否则它的合成层会把 RDP 子窗口整块盖住（黑屏）。
    let hole = {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        let mut origin = POINT { x: 0, y: 0 };
        let _ = unsafe { ClientToScreen(HWND(owner as *mut c_void), &mut origin) };
        (origin.x + px, origin.y + py, win_w, win_h)
    };
    punch_webview_hole(HWND(owner as *mut c_void), hole, true);

    if !host.connected {
        clear_stale_child_session();
        call_method(&host.disp, "Connect").map_err(|err| format!("RDP 连接失败：{err}"))?;
        host.connected = true;
    }
    Ok(())
}

pub fn ensure_connected_hidden(owner: isize, view_only: bool) -> Result<(), String> {
    let handle = ensure_host(owner, 1280, 720).map_err(|err| format!("RDP 宿主创建失败：{err}"))?;
    let mut guard = HOST.lock().unwrap();
    let host = guard.as_mut().ok_or_else(|| "RDP 宿主未初始化".to_string())?;
    host.view_only = view_only;
    unsafe {
        let _ = EnableWindow(HWND(handle as *mut c_void), !view_only);
    }
    if !host.connected {
        clear_stale_child_session();
        call_method(&host.disp, "Connect").map_err(|err| format!("RDP 连接失败：{err}"))?;
        host.connected = true;
    }
    // 后台预连接（例如在任务页直接启动分身）时，宿主是一个挂在主窗口左上角、
    // 1280x720 的 WS_CHILD 兄弟窗口，WebView2 盖不住它的命中测试；
    // 不隐藏的话鼠标一旦移进 MaaEnd 窗口左上区域就会被 RDP 控件抢走（即使不在子会话页）。
    // 真正进入子会话页时由 embed() 重新显示到预览槽；已在前台展示的宿主不动。
    if !host.visible {
        let _ = unsafe { ShowWindow(HWND(handle as *mut c_void), SW_HIDE) };
    }
    Ok(())
}

pub fn park() -> Result<(), String> {
    let mut guard = HOST.lock().unwrap();
    let Some(host) = guard.as_mut() else {
        return Ok(());
    };
    unsafe {
        let _ = ShowWindow(HWND(host.hwnd as *mut c_void), SW_HIDE);
    }
    host.visible = false;
    // 收起时撤掉洞，页面恢复正常绘制
    punch_webview_hole(
        HWND(host.owner as *mut c_void),
        (0, 0, 0, 0),
        false,
    );
    Ok(())
}

pub fn set_view_only(only: bool) -> Result<(), String> {
    let mut guard = HOST.lock().unwrap();
    let Some(host) = guard.as_mut() else {
        return Err("RDP 宿主未初始化".into());
    };
    host.view_only = only;
    unsafe {
        let _ = EnableWindow(HWND(host.hwnd as *mut c_void), !only);
    }
    Ok(())
}

pub fn status() -> serde_json::Value {
    let guard = HOST.lock().unwrap();
    match guard.as_ref() {
        None => serde_json::json!({ "running": false, "attached": false, "viewOnly": true }),
        Some(host) => {
            // 原始属性读取（None = 属性读失败，便于区分“真的连上”与“只是调用没报错”）
            let raw_connected = get_bool(&host.disp, "Connected").ok();
            let disconnect_reason = get_i32(&host.disp, "DisconnectReason").ok();
            let extended_reason = get_i32(&host.disp, "ExtendedDisconnectReason").ok();
            let raw_desktop_width = get_i32(&host.disp, "DesktopWidth").ok();
            let connected = raw_connected.unwrap_or(host.connected);
            serde_json::json!({
                "running": connected,
                "attached": connected,
                "viewOnly": host.view_only,
                "sessionExists": connected,
                "rawConnected": raw_connected,
                "desktopWidth": raw_desktop_width,
                "connectCalled": host.connected,
                "disconnectReason": disconnect_reason,
                "extendedDisconnectReason": extended_reason,
            })
        }
    }
}

pub fn close() -> Result<(), String> {
    let mut guard = HOST.lock().unwrap();
    if let Some(host) = guard.take() {
        let _ = call_method(&host.disp, "Disconnect");
        unsafe {
            let _ = DestroyWindow(HWND(host.hwnd as *mut c_void));
        }
        punch_webview_hole(HWND(host.owner as *mut c_void), (0, 0, 0, 0), false);
    }
    drop(guard);
    // 断开连接只是看不到画面，分身里的程序还在跑；用户点「停止」是要分身彻底退出
    logoff_child_session();
    Ok(())
}
