//! The engine thread.
//!
//! Everything that touches keyboard input lives on one dedicated thread with
//! its own message loop:
//!
//! * a hidden window that receives Raw Input (always on — used for key capture
//!   and for the Hybrid method);
//! * a low-level keyboard hook, installed only while a Release-method profile
//!   is active, so we stay out of the hook chain the rest of the time;
//! * a WinEvent hook that tells us when the foreground window changes;
//! * the toggle hotkey and the tray icon.
//!
//! The UI talks to the engine through [`Engine`]: it swaps the config and
//! pokes the thread, and reads back a [`Status`] snapshot.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::config::{Config, Method};
use crate::socd::{PairState, Synth, Verdict};
use crate::{keys, tray, win};

/// Marks events we inject so our own hook lets them through untouched.
const KISEKI_MARK: usize = 0x4B53_4B49; // "KSKI"

const WM_APP_RELOAD: u32 = WM_APP + 1;
const WM_APP_QUIT: u32 = WM_APP + 2;
/// Sent by a second copy of the app to the hidden engine window.
pub const WM_APP_SHOW: u32 = WM_APP + 3;
pub const ENGINE_CLASS: &str = "KisekiEngine";
const HOTKEY_ID: i32 = 1;
const FOREGROUND_TIMER: usize = 1;

#[derive(Debug, Clone, Default)]
pub struct PairLive {
    pub held: [bool; 2],
    pub sent: [bool; 2],
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub foreground_exe: Option<String>,
    /// Index of the profile matching the foreground window.
    pub active_profile: Option<usize>,
    pub hook_installed: bool,
    pub hotkey_ok: bool,
    /// Live view of the active profile's pairs.
    pub pairs: Vec<PairLive>,
}

pub struct Engine {
    config: Mutex<Config>,
    status: Mutex<Status>,
    enabled: AtomicBool,
    capturing: AtomicBool,
    captured: Mutex<Option<u16>>,
    thread_id: AtomicU32,
    /// Set by the tray / a second instance, picked up by the UI.
    show_requested: AtomicBool,
    repaint: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();

pub fn get() -> &'static Arc<Engine> {
    ENGINE.get().expect("engine not started")
}

impl Engine {
    pub fn start(config: Config) -> Arc<Engine> {
        let engine = Arc::new(Engine {
            enabled: AtomicBool::new(config.enabled),
            config: Mutex::new(config),
            status: Mutex::new(Status::default()),
            capturing: AtomicBool::new(false),
            captured: Mutex::new(None),
            thread_id: AtomicU32::new(0),
            show_requested: AtomicBool::new(false),
            repaint: OnceLock::new(),
        });
        ENGINE
            .set(engine.clone())
            .ok()
            .expect("engine started twice");

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("kiseki-engine".into())
            .spawn(move || run(tx))
            .expect("failed to spawn engine thread");
        let tid = rx.recv().expect("engine thread died during startup");
        engine.thread_id.store(tid, Ordering::SeqCst);
        engine
    }

    pub fn set_repaint(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.repaint.set(Box::new(f));
    }

    fn repaint(&self) {
        if let Some(f) = self.repaint.get() {
            f();
        }
    }

    fn post(&self, msg: u32) {
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe { PostThreadMessageW(tid, msg, 0, 0) };
        }
    }

    pub fn update_config(&self, cfg: &Config) {
        *self.config.lock().unwrap() = cfg.clone();
        self.enabled.store(cfg.enabled, Ordering::SeqCst);
        self.post(WM_APP_RELOAD);
    }

    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Flips the master switch from outside the UI (hotkey, tray).
    pub fn toggle(&self) {
        let mut cfg = self.config.lock().unwrap();
        cfg.enabled = !cfg.enabled;
        self.enabled.store(cfg.enabled, Ordering::SeqCst);
        let _ = cfg.save();
        drop(cfg);
        self.post(WM_APP_RELOAD);
        self.repaint();
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// The next physical key press will be reported by [`Engine::take_captured`]
    /// instead of being handled.
    pub fn begin_capture(&self) {
        *self.captured.lock().unwrap() = None;
        self.capturing.store(true, Ordering::SeqCst);
    }

    pub fn cancel_capture(&self) {
        self.capturing.store(false, Ordering::SeqCst);
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
    }

    pub fn take_captured(&self) -> Option<u16> {
        self.captured.lock().unwrap().take()
    }

    /// Asks the UI to bring the main window back.
    pub fn request_show(&self) {
        self.show_requested.store(true, Ordering::SeqCst);
        self.repaint();
    }

    pub fn take_show_request(&self) -> bool {
        self.show_requested.swap(false, Ordering::SeqCst)
    }

    pub fn quit(&self) {
        self.post(WM_APP_QUIT);
    }
}

// ---------------------------------------------------------------------------
// Engine thread internals. Only ever touched from the engine thread.

struct Worker {
    hwnd: HWND,
    hook: HHOOK,
    win_event: HWINEVENTHOOK,
    hotkey: Option<u16>,
    cfg: Config,
    active: Option<usize>,
    foreground_exe: Option<String>,
    /// vk -> (pair index, side)
    key_map: Vec<(u16, usize, usize)>,
    pairs: Vec<PairState>,
    tray: Option<tray::Tray>,
}

thread_local! {
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
}

fn with_worker<R>(f: impl FnOnce(&mut Worker) -> R) -> Option<R> {
    WORKER.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.as_mut().map(f)))
}

fn run(ready: std::sync::mpsc::Sender<u32>) {
    unsafe {
        let class = win::wide(ENGINE_CLASS);
        let hinstance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        // A plain hidden top-level window: raw input with INPUTSINK is happier
        // with that than with a message-only window.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        let rid = RAWINPUTDEVICE {
            usUsagePage: 0x01, // generic desktop
            usUsage: 0x06,     // keyboard
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);

        let win_event = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(on_foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        // WinEvents can be missed (e.g. a game that recreates its window), so
        // double check the foreground window now and then.
        SetTimer(hwnd, FOREGROUND_TIMER, 1000, None);

        let engine = get();
        let tray = tray::Tray::new(engine.enabled()).ok();

        WORKER.with(|w| {
            *w.borrow_mut() = Some(Worker {
                hwnd,
                hook: null_mut(),
                win_event,
                hotkey: None,
                cfg: engine.config(),
                active: None,
                foreground_exe: None,
                key_map: Vec::new(),
                pairs: Vec::new(),
                tray,
            })
        });

        let _ = ready.send(GetCurrentThreadId());
        reload();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            match msg.message {
                WM_APP_RELOAD => reload(),
                WM_APP_QUIT => break,
                WM_HOTKEY if msg.wParam == HOTKEY_ID as usize => get().toggle(),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        with_worker(|w| {
            w.set_hook(false);
            if !w.win_event.is_null() {
                UnhookWinEvent(w.win_event);
            }
            w.tray = None;
        });
    }
    // The UI thread may be parked waiting for us, end the process from here
    // now that the hook is gone and the tray icon has been removed.
    std::process::exit(0);
}

/// Re-reads the config and re-evaluates the foreground window.
fn reload() {
    let engine = get();
    with_worker(|w| {
        w.cfg = engine.config();
        w.apply_hotkey();
        if let Some(t) = &w.tray {
            t.set_enabled(engine.enabled(), w.cfg.lang);
        }
        w.active = None; // force the profile to be rebuilt
        w.check_foreground();
    });
}

impl Worker {
    fn apply_hotkey(&mut self) {
        if self.hotkey == self.cfg.toggle_hotkey {
            return;
        }
        unsafe {
            if self.hotkey.is_some() {
                UnregisterHotKey(self.hwnd, HOTKEY_ID);
            }
            self.hotkey = self.cfg.toggle_hotkey;
            let ok = match self.hotkey {
                Some(vk) => RegisterHotKey(self.hwnd, HOTKEY_ID, MOD_NOREPEAT, vk as u32) != 0,
                None => true,
            };
            get().status.lock().unwrap().hotkey_ok = ok;
        }
    }

    fn check_foreground(&mut self) {
        let fg = unsafe { GetForegroundWindow() };
        let exe = if fg.is_null() {
            None
        } else {
            win::process_name_of_window(fg)
        };
        let title = if fg.is_null() {
            String::new()
        } else {
            win::window_title(fg)
        };

        // Our own window should never trigger a profile, even "any window" ones,
        // otherwise configuring keys would fight with the engine.
        let ours = exe.as_deref().map(is_own_exe).unwrap_or(false);
        let profile = if get().enabled() && !ours {
            self.cfg.profile_for(exe.as_deref(), &title)
        } else {
            None
        };

        let changed = profile != self.active || exe != self.foreground_exe;
        self.foreground_exe = exe;
        if profile != self.active {
            self.activate(profile);
        }
        if changed {
            self.publish();
        }
    }

    fn activate(&mut self, profile: Option<usize>) {
        self.active = profile;
        self.key_map.clear();
        self.pairs.clear();

        if let Some(p) = profile.and_then(|i| self.cfg.profiles.get(i)) {
            for (i, pair) in p.pairs.iter().enumerate() {
                self.key_map.push((pair.a, i, 0));
                self.key_map.push((pair.b, i, 1));
            }
            self.pairs = vec![PairState::default(); p.pairs.len()];
        }

        let want_hook = self.active_method() == Some(Method::Release);
        self.set_hook(want_hook);
    }

    fn active_method(&self) -> Option<Method> {
        self.active
            .and_then(|i| self.cfg.profiles.get(i))
            .map(|p| p.method)
    }

    fn set_hook(&mut self, on: bool) {
        unsafe {
            if on && self.hook.is_null() {
                self.hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard_hook),
                    GetModuleHandleW(null()),
                    0,
                );
            } else if !on && !self.hook.is_null() {
                UnhookWindowsHookEx(self.hook);
                self.hook = null_mut();
            }
        }
    }

    /// Feeds a physical event into the SOCD logic. Returns the verdict for the
    /// original event and fills `out` with keys to inject.
    fn handle(
        &mut self,
        vk: u16,
        down: bool,
        can_block: bool,
        out: &mut Vec<(u16, bool)>,
    ) -> Verdict {
        let Some(&(_, pair, side)) = self.key_map.iter().find(|(k, _, _)| *k == vk) else {
            return Verdict::Pass;
        };
        let Some(profile) = self.active.and_then(|i| self.cfg.profiles.get(i)) else {
            return Verdict::Pass;
        };
        let keys = profile.pairs[pair];
        let mut synth: Vec<Synth> = Vec::new();
        let verdict = self.pairs[pair].on_event(side, down, profile.mode, can_block, &mut synth);
        out.extend(
            synth
                .iter()
                .map(|s| (if s.side == 0 { keys.a } else { keys.b }, s.down)),
        );
        self.publish();
        verdict
    }

    fn publish(&self) {
        let engine = get();
        {
            let mut st = engine.status.lock().unwrap();
            st.foreground_exe = self.foreground_exe.clone();
            st.active_profile = self.active;
            st.hook_installed = !self.hook.is_null();
            st.pairs = self
                .pairs
                .iter()
                .map(|p| PairLive {
                    held: [p.sides[0].held, p.sides[1].held],
                    sent: [p.sides[0].sent(), p.sides[1].sent()],
                })
                .collect();
        }
        engine.repaint();
    }
}

fn is_own_exe(name: &str) -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
        .unwrap_or(false)
}

/// Reports a captured key to the UI. Returns true if the event was consumed.
fn try_capture(vk: u16, down: bool) -> bool {
    let engine = get();
    if !down || !engine.capturing.load(Ordering::SeqCst) {
        return false;
    }
    engine.capturing.store(false, Ordering::SeqCst);
    *engine.captured.lock().unwrap() = Some(vk);
    engine.repaint();
    true
}

fn inject(events: &[(u16, bool)]) {
    if events.is_empty() {
        return;
    }
    let inputs: Vec<INPUT> = events
        .iter()
        .map(|&(vk, down)| {
            let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
            let mut flags = KEYEVENTF_SCANCODE;
            if keys::is_extended(vk) {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !down {
                flags |= KEYEVENTF_KEYUP;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: KISEKI_MARK,
                    },
                },
            }
        })
        .collect();
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let ours = kb.dwExtraInfo == KISEKI_MARK;
            let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wparam as u32, WM_KEYUP | WM_SYSKEYUP);

            if !ours && (down || up) {
                let vk = kb.vkCode as u16;
                let mut out = Vec::new();
                let verdict =
                    with_worker(|w| w.handle(vk, down, true, &mut out)).unwrap_or(Verdict::Pass);
                // Inject after the worker borrow is released.
                inject(&out);
                if verdict == Verdict::Block {
                    return 1;
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

unsafe extern "system" fn on_foreground_changed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _obj: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    with_worker(|w| w.check_foreground());
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_INPUT => {
                on_raw_input(lparam as HRAWINPUT);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_APP_SHOW => {
                get().request_show();
                0
            }
            WM_TIMER if wparam == FOREGROUND_TIMER => {
                with_worker(|w| w.check_foreground());
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe fn on_raw_input(handle: HRAWINPUT) {
    unsafe {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = GetRawInputData(
            handle,
            RID_INPUT,
            &mut raw as *mut _ as *mut _,
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if read == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD {
            return;
        }
        // Injected input (ours, AHK, on-screen keyboards) has no device.
        if raw.header.hDevice.is_null() {
            return;
        }
        let kb = raw.data.keyboard;
        if kb.VKey == 0xFF {
            // Fake key that is part of an escape sequence (Pause etc).
            return;
        }
        let down = kb.Flags as u32 & RI_KEY_BREAK == 0;
        let vk = normalize_vk(kb.VKey, kb.MakeCode, kb.Flags);

        if try_capture(vk, down) {
            return;
        }

        let mut out = Vec::new();
        with_worker(|w| {
            if w.active_method() == Some(Method::Hybrid) {
                w.handle(vk, down, false, &mut out);
            }
        });
        inject(&out);
    }
}

/// Raw input reports generic Shift/Ctrl/Alt. The hook (and the config) use the
/// left/right specific codes, so translate them.
fn normalize_vk(vk: u16, make: u16, flags: u16) -> u16 {
    let e0 = flags as u32 & RI_KEY_E0 != 0;
    match vk {
        0x10 => unsafe { MapVirtualKeyW(make as u32, MAPVK_VSC_TO_VK_EX) as u16 },
        0x11 => {
            if e0 {
                0xA3
            } else {
                0xA2
            }
        }
        0x12 => {
            if e0 {
                0xA5
            } else {
                0xA4
            }
        }
        _ => vk,
    }
}
