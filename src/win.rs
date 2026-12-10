//! Small safe wrappers around the Win32 bits that aren't part of the engine.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(Some(0))
        .collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn user_prefers_russian() -> bool {
    // LANG_RUSSIAN is 0x19, the primary language id is the low 10 bits.
    let lang = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3ff == 0x19
}

/// Executable file name (e.g. `notepad.exe`) of the process owning `hwnd`.
pub fn process_name_of_window(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return None;
    }
    process_name(pid)
}

pub fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let full = OsString::from_wide(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

pub fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

/// Names of processes that currently have a visible, titled window.
/// That's what people mean by "running apps", unlike a full process list.
pub fn running_apps() -> Vec<String> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        unsafe {
            let set = &mut *(lparam as *mut BTreeSet<String>);
            if IsWindowVisible(hwnd) != 0
                && GetWindowTextLengthW(hwnd) > 0
                && let Some(name) = process_name_of_window(hwnd)
            {
                set.insert(name);
            }
        }
        1
    }

    let mut set = BTreeSet::<String>::new();
    unsafe { EnumWindows(Some(collect), &mut set as *mut _ as LPARAM) };
    let me = current_exe_name();
    set.into_iter()
        .filter(|n| Some(n) != me.as_ref() && !n.eq_ignore_ascii_case("explorer.exe"))
        .collect()
}

fn current_exe_name() -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

/// Starts a new elevated copy of ourselves. Returns false if the user
/// declined the UAC prompt.
pub fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe = wide_path(&exe);
    let verb = wide("runas");
    let args = wide("--elevated");
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            exe.as_ptr(),
            args.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute returns a fake HINSTANCE, > 32 means success.
    res as isize > 32
}

pub struct SingleInstance(HANDLE);

impl SingleInstance {
    /// None if another copy is already running.
    pub fn acquire() -> Option<Self> {
        let name = wide("Local\\Kiseki.SingleInstance");
        unsafe {
            let handle = CreateMutexW(null(), 0, name.as_ptr());
            if handle.is_null() {
                // Something odd is going on, don't block startup over it.
                return Some(Self(handle));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Asks an already running copy to show its window.
pub fn wake_existing_instance() {
    let class = wide(crate::engine::ENGINE_CLASS);
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), null());
        if !hwnd.is_null() {
            // Let the other process take the foreground, we're the one that
            // the user just interacted with.
            AllowSetForegroundWindow(ASFW_ANY);
            PostMessageW(hwnd, crate::engine::WM_APP_SHOW, 0, 0);
        }
    }
}

/// Hands unused memory pages back to Windows. Called when we hide to the
/// tray: the UI's buffers aren't needed until the window comes back, and Task
/// Manager shows a much friendlier number afterwards.
pub fn trim_memory() {
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

pub fn open_folder(path: &Path) {
    let path = wide_path(path);
    let verb = wide("open");
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "Kiseki";

pub fn autostart_enabled() -> bool {
    let key = wide(RUN_KEY);
    let value = wide(RUN_VALUE);
    let mut size = 0u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    err == ERROR_SUCCESS
}

pub fn set_autostart(on: bool) -> bool {
    let key = wide(RUN_KEY);
    let value = wide(RUN_VALUE);
    let err = if on {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let cmd = wide(&format!("\"{}\" --minimized", exe.display()));
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                cmd.as_ptr() as *const _,
                (cmd.len() * 2) as u32,
            )
        }
    } else {
        let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if err == ERROR_FILE_NOT_FOUND {
            ERROR_SUCCESS
        } else {
            err
        }
    };
    err == ERROR_SUCCESS
}
