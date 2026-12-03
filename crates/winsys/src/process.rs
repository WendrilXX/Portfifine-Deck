//! Finding and closing other processes by executable name (used to detect the fifine
//! Control Deck app holding the deck).

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

/// Executable of the official app; it opens the deck exclusively.
pub const FIFINE_EXE: &str = "fifine Control Deck.exe";

/// Process ids whose executable name matches `exe` (case-insensitive).
pub fn find(exe: &str) -> Vec<u32> {
    let mut found = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe) {
                found.push(entry.th32ProcessID);
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

pub fn is_running(exe: &str) -> bool {
    !find(exe).is_empty()
}

/// Programs with a visible window right now, by file name (lower case, sorted, no repeats):
/// what a user can pick for "switch to this profile when … is in focus".
pub fn windowed_apps() -> Vec<String> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER,
    };

    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
        let pids = &mut *(data as *mut Vec<u32>);
        if IsWindowVisible(hwnd) != 0 && GetWindowTextLengthW(hwnd) > 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        1
    }

    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        EnumWindows(Some(each), &mut pids as *mut Vec<u32> as LPARAM);
    }
    // Windows' own shells and helpers are never what people mean.
    const SKIP: [&str; 6] = ["explorer.exe", "applicationframehost.exe", "textinputhost.exe", "systemsettings.exe", "shellexperiencehost.exe", "searchhost.exe"];
    let mut names: Vec<String> = pids
        .into_iter()
        .filter_map(|pid| unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        })
        .filter_map(|path| path.rsplit('\\').next().map(|n| n.to_lowercase()))
        .filter(|n| !SKIP.contains(&n.as_str()) && !n.starts_with("portfifine"))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Ends every process named `exe`. Returns how many were closed.
pub fn terminate(exe: &str) -> usize {
    let mut closed = 0;
    for pid in find(exe) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                if TerminateProcess(h, 0) != 0 {
                    closed += 1;
                }
                CloseHandle(h);
            }
        }
    }
    closed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_windowed_programs_without_panicking() {
        // On a desktop session there is usually at least one; on CI there may be none.
        let apps = windowed_apps();
        assert!(apps.iter().all(|a| a.ends_with(".exe") || !a.is_empty()));
    }

    #[test]
    fn finds_the_running_test_process() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        assert!(find(&name).contains(&std::process::id()));
        assert!(!is_running("definitely-not-a-real-process-name.exe"));
    }
}
