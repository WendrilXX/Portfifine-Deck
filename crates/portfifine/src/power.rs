//! Listens for Windows display power state changes (`GUID_CONSOLE_DISPLAY_STATE`) and suspend/resume
//! via a hidden Win32 message-only window (event-driven, zero polling).

use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::thread;

use deckcore::Input;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, TranslateMessage,
    MSG, WM_POWERBROADCAST,
};

const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;
const DEVICE_NOTIFY_WINDOW_HANDLE: u32 = 0;

#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct PowerBroadcastSetting {
    power_setting: Guid,
    data_length: u32,
    data: [u8; 1],
}

// {6FE69556-704A-47A0-8F24-C28D936FDA47}
const GUID_CONSOLE_DISPLAY_STATE: Guid = Guid {
    data1: 0x6FE6_9556,
    data2: 0x704A,
    data3: 0x47A0,
    data4: [0x8F, 0x24, 0xC2, 0x8D, 0x93, 0x6F, 0xDA, 0x47],
};

// {02731015-4510-4526-99E6-E5A17EBD1AEA}
const GUID_MONITOR_POWER_ON: Guid = Guid {
    data1: 0x0273_1015,
    data2: 0x4510,
    data3: 0x4526,
    data4: [0x99, 0xE6, 0xE5, 0xA1, 0x7E, 0xBD, 0x1A, 0xEA],
};

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WndClassW) -> u16;
    fn RegisterPowerSettingNotification(recipient: HWND, guid: *const Guid, flags: u32) -> *mut c_void;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
}

static INPUTS: OnceLock<Sender<Input>> = OnceLock::new();

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_POWERBROADCAST {
        if let Some(tx) = INPUTS.get() {
            match wparam {
                PBT_APMSUSPEND => {
                    let _ = tx.send(Input::DisplayPower(false));
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    let _ = tx.send(Input::DisplayPower(true));
                }
                PBT_POWERSETTINGCHANGE if lparam != 0 => {
                    let setting = &*(lparam as *const PowerBroadcastSetting);
                    if setting.data_length >= 1 {
                        match setting.data[0] {
                            0 => {
                                winsys::log::info("display turned off -> sleeping deck");
                                let _ = tx.send(Input::DisplayPower(false));
                            }
                            1 => {
                                winsys::log::info("display turned on -> waking deck");
                                let _ = tx.send(Input::DisplayPower(true));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        return 1;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn spawn(inputs: Sender<Input>) {
    let _ = INPUTS.set(inputs);
    thread::Builder::new()
        .name("display-power".into())
        .spawn(|| unsafe {
            let h_instance = GetModuleHandleW(std::ptr::null());
            let class_name: Vec<u16> = "PortfifineDisplayPower\0".encode_utf16().collect();
            let wc = WndClassW {
                style: 0,
                lpfn_wnd_proc: Some(wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance,
                h_icon: std::ptr::null_mut(),
                h_cursor: std::ptr::null_mut(),
                hbr_background: std::ptr::null_mut(),
                lpsz_menu_name: std::ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            // Must be a hidden top-level window (NOT HWND_MESSAGE): message-only windows do not
            // receive WM_POWERBROADCAST notifications from Windows.
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                h_instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                winsys::log::warn("display power watcher unavailable");
                return;
            }
            let n1 = RegisterPowerSettingNotification(hwnd, &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
            let n2 = RegisterPowerSettingNotification(hwnd, &GUID_MONITOR_POWER_ON, DEVICE_NOTIFY_WINDOW_HANDLE);
            if n1.is_null() && n2.is_null() {
                winsys::log::warn("RegisterPowerSettingNotification failed for display power watcher");
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("spawning display power watcher");
}
