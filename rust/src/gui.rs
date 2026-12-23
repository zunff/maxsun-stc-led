#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! GUI page + system-tray icon for stc-led.
//!
//! Uses the same egui/eframe 0.38.1 stack as C:\code\communicator so the
//! dependencies and Cargo registry cache are shared. The device layer is the
//! same `stc_led::cli` library used by the command-line tool.

use eframe::egui;
use stc_led::cli;
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const APP_TITLE: &str = "stc-led";
const DEFAULT_COLOR: u32 = 0xFF6600;

const TRAY_SHOW: &str = "show";
const TRAY_OFF: &str = "off";
const TRAY_RECONNECT: &str = "reconnect";
const TRAY_QUIT: &str = "quit";

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "stc-led";
const CREATE_NO_WINDOW: u32 = 0x08000000;

// The vendor STC HAL sleeps 50 ms after each overlapped write/read before
// harvesting the result. Match that conservative timing in the GUI.
const HAL_WAIT_MS: u32 = 50;
// Official GlobalConfig defaults ResumeDelay to 15000 ms. Reopening the device
// immediately after resume can race with the driver's power-state handling.
const RESUME_DELAY_MS: u64 = 15_000;

const SINGLE_INSTANCE_MUTEX: &str = "Local\\stc-led-gui-single-instance";
const ERROR_ALREADY_EXISTS: u32 = 183;
// Registered (not WM_APP) so both GUI processes resolve it to the same id.
const SHOW_WINDOW_MESSAGE_NAME: &str = "stc-led-gui-show-window-v1";
const HWND_BROADCAST: *mut c_void = 0xffff as *mut c_void;
const ASFW_ANY: u32 = 0xffff_ffff;
const ACTIVATION_WINDOW_CLASS: &str = "StcLedGuiActivationWindow";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *mut c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> *mut c_void;
    fn CloseHandle(h_object: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn SetLastError(dw_err_code: u32);
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterWindowMessageW(lp_string: *const u16) -> u32;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn UnregisterClassW(class_name: *const u16, instance: *mut c_void) -> i32;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

struct SingleInstanceGuard {
    handle: *mut c_void,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

fn wide_string(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Window message shared by every stc-led GUI process in the session.
fn show_window_message_id() -> u32 {
    *SHOW_WINDOW_MESSAGE.get_or_init(|| {
        let name = wide_string(SHOW_WINDOW_MESSAGE_NAME);
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    })
}

/// Ask the already-running instance (which may be hidden in the notification
/// area) to bring its window back to the foreground.
fn notify_existing_instance() {
    let message = show_window_message_id();
    if message == 0 {
        gui_log("another instance is running, but the show-window message is unavailable");
        return;
    }
    unsafe {
        // The user just launched this second process, so it is allowed to hand
        // its foreground right over to the tray-hidden first instance.
        AllowSetForegroundWindow(ASFW_ANY);
        PostMessageW(HWND_BROADCAST, message, 0, 0);
    }
    gui_log(&format!(
        "another instance is already running; asked it to show the window (message {message})"
    ));
}

/// First-instance-only hidden top-level window. The broadcast message from a
/// second launch lands in this window's WndProc, which routes it into the
/// same `SHOW_PENDING` path used by the tray icon's left click.
unsafe extern "system" fn activation_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if msg != 0 && msg == show_window_message_id() {
        SHOW_PENDING.store(true, Ordering::SeqCst);
        request_repaint();
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

struct ActivationWindow {
    hwnd: *mut c_void,
    class_name: Vec<u16>,
}

impl ActivationWindow {
    fn install() -> Result<Self, String> {
        let class_name = wide_string(ACTIVATION_WINDOW_CLASS);
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(format!(
                "GetModuleHandleW failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        if show_window_message_id() == 0 {
            return Err(format!(
                "RegisterWindowMessageW failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let window_class = WndClassW {
            style: 0,
            lpfn_wnd_proc: Some(activation_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: instance,
            h_icon: ptr::null_mut(),
            h_cursor: ptr::null_mut(),
            hbr_background: ptr::null_mut(),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: class_name.as_ptr(),
        };
        if unsafe { RegisterClassW(&window_class) } == 0 {
            return Err(format!(
                "RegisterClassW failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        // A message-only window (HWND_MESSAGE) would not receive the
        // HWND_BROADCAST message, so keep this a plain hidden top-level window.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe {
                UnregisterClassW(class_name.as_ptr(), instance);
            }
            return Err(format!("CreateWindowExW failed: {error}"));
        }
        Ok(Self { hwnd, class_name })
    }
}

impl Drop for ActivationWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
            let instance = GetModuleHandleW(ptr::null());
            if !instance.is_null() {
                UnregisterClassW(self.class_name.as_ptr(), instance);
            }
        }
    }
}

fn acquire_single_instance(activate_existing: bool) -> Result<Option<SingleInstanceGuard>, String> {
    let wide = wide_string(SINGLE_INSTANCE_MUTEX);
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexW(ptr::null_mut(), 0, wide.as_ptr()) };
    if handle.is_null() {
        let error = std::io::Error::last_os_error();
        return Err(format!("CreateMutexW failed: {error}"));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        if activate_existing {
            notify_existing_instance();
        } else {
            gui_log("another instance is already running; autostart launch stays hidden");
        }
        return Ok(None);
    }
    Ok(Some(SingleInstanceGuard { handle }))
}

// ---- Windows suspend/resume notification ---------------------------------

const DEVICE_NOTIFY_CALLBACK: u32 = 2;
const PBT_APMSUSPEND: u32 = 0x0004;
const PBT_APMRESUMESUSPEND: u32 = 0x0007;
const PBT_APMRESUMEAUTOMATIC: u32 = 0x0012;

static RESUME_PENDING: AtomicBool = AtomicBool::new(false);
static SUSPEND_PENDING: AtomicBool = AtomicBool::new(false);
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static SHOW_WINDOW_MESSAGE: OnceLock<u32> = OnceLock::new();
static SHOW_PENDING: AtomicBool = AtomicBool::new(false);
static OFF_PENDING: AtomicBool = AtomicBool::new(false);
static RECONNECT_PENDING: AtomicBool = AtomicBool::new(false);
static QUIT_PENDING: AtomicBool = AtomicBool::new(false);

fn app_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("stc-led"))
}

fn state_path() -> Option<PathBuf> {
    app_data_dir().map(|dir| dir.join("state.txt"))
}

fn load_saved_color() -> Option<u32> {
    let text = std::fs::read_to_string(state_path()?).ok()?;
    cli::parse_hex6(text.trim())
}

fn save_color(color: u32) {
    let Some(path) = state_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(&path, format!("{color:06X}\n")) {
        gui_log(&format!("state save failed: {error}"));
    }
}

fn request_repaint() {
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

fn reconnect_delay(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_secs(2),
        2 => Duration::from_secs(5),
        3 => Duration::from_secs(10),
        _ => Duration::from_secs(30),
    }
}

fn is_autostart_enabled() -> bool {
    Command::new("reg.exe")
        .args(["query", RUN_KEY, "/v", RUN_VALUE])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn set_autostart(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let command = format!("\"{}\" --autostart", exe.display());
        let output = Command::new("reg.exe")
            .args([
                "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &command, "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    } else {
        if !is_autostart_enabled() {
            return Ok(());
        }
        let output = Command::new("reg.exe")
            .args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}

fn queue_menu_action(id: &str) {
    match id {
        TRAY_SHOW => SHOW_PENDING.store(true, Ordering::SeqCst),
        TRAY_OFF => OFF_PENDING.store(true, Ordering::SeqCst),
        TRAY_RECONNECT => RECONNECT_PENDING.store(true, Ordering::SeqCst),
        TRAY_QUIT => QUIT_PENDING.store(true, Ordering::SeqCst),
        _ => {}
    }
}

fn gui_log(message: &str) {
    let Some(dir) = app_data_dir() else {
        return;
    };
    let path: PathBuf = dir.join("gui.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(file, "[{secs}] {message}");
    }
}

type PowerCallback = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> u32;

#[repr(C)]
struct DeviceNotifySubscribeParameters {
    callback: PowerCallback,
    context: *mut c_void,
}

#[link(name = "powrprof")]
unsafe extern "system" {
    fn PowerRegisterSuspendResumeNotification(
        flags: u32,
        recipient: *mut c_void,
        registration_handle: *mut *mut c_void,
    ) -> u32;
    fn PowerUnregisterSuspendResumeNotification(registration_handle: *mut c_void) -> u32;
}

unsafe extern "system" fn power_callback(
    _context: *mut c_void,
    event_type: u32,
    _setting: *mut c_void,
) -> u32 {
    match event_type {
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
            RESUME_PENDING.store(true, Ordering::SeqCst);
            gui_log("power callback: resume");
        }
        PBT_APMSUSPEND => {
            SUSPEND_PENDING.store(true, Ordering::SeqCst);
            gui_log("power callback: suspend");
        }
        _ => {}
    }
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
    0
}

struct PowerWatcher {
    _params: Box<DeviceNotifySubscribeParameters>,
    handle: *mut c_void,
}

impl PowerWatcher {
    fn new() -> Option<Self> {
        let mut params = Box::new(DeviceNotifySubscribeParameters {
            callback: power_callback,
            context: ptr::null_mut(),
        });
        let mut handle: *mut c_void = ptr::null_mut();
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                params.as_mut() as *mut DeviceNotifySubscribeParameters as *mut c_void,
                &mut handle,
            )
        };
        if result == 0 && !handle.is_null() {
            Some(Self {
                _params: params,
                handle,
            })
        } else {
            None
        }
    }
}

impl Drop for PowerWatcher {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                PowerUnregisterSuspendResumeNotification(self.handle);
            }
        }
    }
}

// ---- Application ----------------------------------------------------------

struct StcApp {
    device: Option<cli::Device>,
    counts: (u8, u8),
    fw_version: Option<i32>,
    connected: bool,
    status: String,
    rgb: [u8; 3],
    hex_input: String,
    last_color: Option<u32>,
    reconnect_at: Option<Instant>,
    reconnect_failures: u32,
    suspended: bool,
    quitting: bool,
    hidden: bool,
    autostart_enabled: bool,
    start_hidden: bool,
    tray: Option<TrayIcon>,
    icon_texture: egui::TextureHandle,
    _power: Option<PowerWatcher>,
}

impl StcApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let _ = UI_CTX.set(cc.egui_ctx.clone());

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(10, 15, 24);
        visuals.window_fill = egui::Color32::from_rgb(16, 24, 38);
        visuals.extreme_bg_color = egui::Color32::from_rgb(7, 11, 19);
        visuals.selection.bg_fill = egui::Color32::from_rgb(59, 130, 246);
        cc.egui_ctx.set_visuals(visuals);
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        cc.egui_ctx.set_global_style(style);

        let icon_image = egui::ColorImage::from_rgba_unmultiplied(
            [256, 256],
            include_bytes!("../assets/stc-led-256.rgba"),
        );
        let icon_texture =
            cc.egui_ctx
                .load_texture("stc-led-icon", icon_image, egui::TextureOptions::LINEAR);

        // Important: tray-icon/muda only deliver events to the handler OR the
        // receiver channel, never both. We install handlers (so they wake the
        // eframe event loop even while the window is hidden), therefore the
        // handlers must also store the actions for `logic` to process.
        TrayIconEvent::set_event_handler(Some(|event| {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => SHOW_PENDING.store(true, Ordering::SeqCst),
                _ => {}
            }
            request_repaint();
        }));
        MenuEvent::set_event_handler(Some(Arc::new(|event| {
            queue_menu_action(&event.id.0);
            request_repaint();
        })));

        let tray = create_tray();
        let power = PowerWatcher::new();
        let saved_color = load_saved_color();
        let autostart_arg = std::env::args().any(|arg| arg == "--autostart");
        let auto_start_enabled = is_autostart_enabled();
        gui_log(&format!(
            "startup; power_notification={}; tray={}; autostart_arg={}; autostart_enabled={}; saved_color={:?}",
            power.is_some(),
            tray.is_some(),
            autostart_arg,
            auto_start_enabled,
            saved_color
        ));
        let initial_color = saved_color.unwrap_or(DEFAULT_COLOR);
        let rgb = [
            ((initial_color >> 16) & 0xff) as u8,
            ((initial_color >> 8) & 0xff) as u8,
            (initial_color & 0xff) as u8,
        ];
        let mut app = Self {
            device: None,
            counts: (64, 64),
            fw_version: None,
            connected: false,
            status: "正在连接…".to_string(),
            rgb,
            hex_input: format!("{initial_color:06X}"),
            last_color: saved_color,
            reconnect_at: None,
            reconnect_failures: 0,
            suspended: false,
            quitting: false,
            hidden: false,
            autostart_enabled: auto_start_enabled,
            start_hidden: autostart_arg,
            tray,
            icon_texture,
            _power: power,
        };
        if autostart_arg {
            app.hide_window(&cc.egui_ctx);
        }
        app.try_connect();
        app.schedule_next(&cc.egui_ctx, Instant::now());
        app
    }

    fn update_tray_tooltip(&self) {
        if let Some(tray) = &self.tray {
            let text = if self.connected {
                format!(
                    "stc-led · 已连接 · {} + {} LEDs",
                    self.counts.0, self.counts.1
                )
            } else {
                "stc-led · 未连接（正在重试）".to_string()
            };
            let _ = tray.set_tooltip(Some(text));
        }
    }

    fn set_color_ui_state(&mut self, color: u32) {
        self.rgb = [
            ((color >> 16) & 0xff) as u8,
            ((color >> 8) & 0xff) as u8,
            (color & 0xff) as u8,
        ];
        self.hex_input = format!("{color:06X}");
    }

    fn sync_hex_from_rgb(&mut self) {
        self.hex_input = format!("{:02X}{:02X}{:02X}", self.rgb[0], self.rgb[1], self.rgb[2]);
    }

    fn apply_color_internal(&mut self, color: u32) -> Result<(), String> {
        let Some(device) = self.device.as_mut() else {
            return Err("设备未连接".to_string());
        };
        let frame = cli::build_color_frame(self.counts.0, self.counts.1, color, None)?;
        cli::send_frame(device, &frame, false)?;
        self.last_color = Some(color);
        self.status = format!("已应用颜色 #{color:06X}");
        gui_log(&format!("applied color #{color:06X}"));
        self.update_tray_tooltip();
        Ok(())
    }

    fn apply_requested(&mut self, color: u32) {
        self.set_color_ui_state(color);
        self.last_color = Some(color);
        save_color(color);
        if !self.connected || self.device.is_none() {
            self.status = format!("设备未连接，重连后将应用 #{color:06X}");
            self.ensure_reconnect();
            self.update_tray_tooltip();
            return;
        }
        if let Err(e) = self.apply_color_internal(color) {
            self.status = format!("写入失败：{e}");
            self.device = None;
            self.connected = false;
            self.reconnect_failures = self.reconnect_failures.saturating_add(1);
            self.reconnect_at = Some(Instant::now() + reconnect_delay(self.reconnect_failures));
            self.update_tray_tooltip();
        }
    }

    fn set_autostart_from_ui(&mut self, enabled: bool) {
        match set_autostart(enabled) {
            Ok(()) => {
                self.autostart_enabled = enabled;
                self.status = if enabled {
                    "已开启开机自启".to_string()
                } else {
                    "已关闭开机自启".to_string()
                };
                gui_log(&format!("autostart set to {enabled}"));
            }
            Err(error) => {
                self.status = format!("设置开机自启失败：{error}");
                gui_log(&format!("autostart set failed: {error}"));
            }
        }
    }

    fn ensure_reconnect(&mut self) {
        if self.reconnect_at.is_none() && !self.suspended {
            self.reconnect_at = Some(Instant::now() + reconnect_delay(self.reconnect_failures));
        }
    }

    fn try_connect(&mut self) {
        match cli::open_device(None) {
            Ok((mut device, _path)) => {
                device.set_wait_ms(HAL_WAIT_MS);
                match cli::probe_with_open(&mut device, false) {
                    Ok(info) => {
                        self.device = Some(device);
                        self.counts = (info.count1, info.count2);
                        self.fw_version = Some(info.version);
                        self.connected = true;
                        self.suspended = false;
                        self.reconnect_at = None;
                        self.reconnect_failures = 0;
                        self.status = "已连接".to_string();
                        self.update_tray_tooltip();
                        gui_log(&format!(
                            "connected; counts={},{}; fw={}",
                            self.counts.0, self.counts.1, info.version
                        ));

                        // Re-apply the last requested colour after a sleep/resume or
                        // a driver reconnect. On the very first start last_color is None.
                        if let Some(color) = self.last_color {
                            if let Err(e) = self.apply_color_internal(color) {
                                self.status = format!("已连接，但重放颜色失败：{e}");
                                self.device = None;
                                self.connected = false;
                                self.reconnect_failures = self.reconnect_failures.saturating_add(1);
                                self.reconnect_at =
                                    Some(Instant::now() + reconnect_delay(self.reconnect_failures));
                                self.update_tray_tooltip();
                            }
                        }
                    }
                    Err(_) => self.mark_disconnected(),
                }
            }
            Err(_) => self.mark_disconnected(),
        }
    }

    fn mark_disconnected(&mut self) {
        self.device = None;
        self.connected = false;
        self.status = "未连接，正在重试…".to_string();
        self.reconnect_failures = self.reconnect_failures.saturating_add(1);
        self.reconnect_at = Some(Instant::now() + reconnect_delay(self.reconnect_failures));
        self.update_tray_tooltip();
    }

    fn handle_suspend(&mut self) {
        gui_log("handling suspend: releasing device");
        self.device = None;
        self.connected = false;
        self.suspended = true;
        self.reconnect_at = None;
        self.status = "系统即将睡眠，已释放设备".to_string();
        self.update_tray_tooltip();
    }

    fn handle_resume(&mut self) {
        gui_log("handling resume: reopening device after delay");
        self.device = None;
        self.connected = false;
        self.suspended = false;
        self.reconnect_failures = 0;
        self.status = "系统已从睡眠唤醒，正在重新连接…".to_string();
        self.reconnect_at = Some(Instant::now() + Duration::from_millis(RESUME_DELAY_MS));
        self.update_tray_tooltip();
    }

    fn reconnect_now(&mut self) {
        self.device = None;
        self.connected = false;
        self.suspended = false;
        self.reconnect_failures = 0;
        self.status = "正在重新连接…".to_string();
        self.reconnect_at = Some(Instant::now() + Duration::from_millis(80));
        self.update_tray_tooltip();
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn quit(&mut self, ctx: &egui::Context) {
        gui_log("quit requested");
        self.quitting = true;
        self.tray = None; // remove the notification-area icon immediately
        self.device = None; // release the STC handle before exiting
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
        // Closing a hidden winit window has historically been unreliable.
        // A short watchdog makes "退出" deterministic without affecting the
        // normal graceful eframe shutdown path.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(1200));
            gui_log("quit watchdog: forcing process exit");
            std::process::exit(0);
        });
    }

    fn schedule_next(&self, ctx: &egui::Context, now: Instant) {
        if self.suspended {
            return;
        }
        // No periodic device I/O while connected. Only user actions, power
        // resume, and reconnect attempts are allowed to touch the STC device.
        let next = if self.connected {
            None
        } else {
            self.reconnect_at
        };
        if let Some(t) = next {
            let delay = t
                .saturating_duration_since(now)
                .max(Duration::from_millis(50));
            ctx.request_repaint_after(delay);
        }
    }

    fn process_pending_actions(&mut self, ctx: &egui::Context) {
        if QUIT_PENDING.swap(false, Ordering::SeqCst) {
            self.quit(ctx);
            return;
        }
        if SHOW_PENDING.swap(false, Ordering::SeqCst) {
            self.show_window(ctx);
        }
        if OFF_PENDING.swap(false, Ordering::SeqCst) {
            self.apply_requested(0);
        }
        if RECONNECT_PENDING.swap(false, Ordering::SeqCst) {
            self.reconnect_now();
        }
    }

    fn draw_status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.label(
                egui::RichText::new("仅控制 ARGB LED · 不访问风扇 PWM / 温控")
                    .size(12.0)
                    .color(egui::Color32::from_gray(135)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(egui::Color32::from_gray(120)),
                );
                let (dot, text) = if self.connected {
                    (egui::Color32::from_rgb(52, 211, 153), "已连接")
                } else {
                    (egui::Color32::from_rgb(248, 113, 113), "未连接")
                };
                ui.colored_label(dot, "●");
                ui.label(
                    egui::RichText::new(text)
                        .size(12.0)
                        .color(egui::Color32::from_gray(170)),
                );
            });
        });
    }

    fn draw_page(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(10, 15, 24))
                    .inner_margin(egui::Margin::same(22)),
            )
            .show(ui, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.image((self.icon_texture.id(), egui::vec2(58.0, 58.0)));
                    ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.heading(egui::RichText::new("stc-led").size(28.0).strong());
                        ui.label(
                            egui::RichText::new("铭瑄 H610M-H V1 WIFI · STC ARGB 灯控")
                                .size(12.0)
                                .color(egui::Color32::from_gray(145)),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (dot, text) = if self.connected {
                            (egui::Color32::from_rgb(52, 211, 153), "已连接")
                        } else {
                            (egui::Color32::from_rgb(248, 113, 113), "未连接")
                        };
                        ui.colored_label(dot, "●");
                        ui.label(egui::RichText::new(text).size(14.0));
                    });
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(12.0);

                // Color card
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(17, 25, 39))
                    .corner_radius(egui::CornerRadius::same(16))
                    .inner_margin(egui::Margin::same(18))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(33, 48, 72)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("颜色").strong().size(16.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.color_edit_button_srgb(&mut self.rgb).changed() {
                                        self.sync_hex_from_rgb();
                                    }
                                    ui.label(
                                        egui::RichText::new("选择颜色")
                                            .size(12.0)
                                            .color(egui::Color32::from_gray(140)),
                                    );
                                },
                            );
                        });
                        ui.add_space(8.0);

                        ui.horizontal(|ui| {
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(88.0, 88.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                egui::CornerRadius::same(16),
                                egui::Color32::from_rgb(self.rgb[0], self.rgb[1], self.rgb[2]),
                            );
                            ui.painter().rect_stroke(
                                rect,
                                egui::CornerRadius::same(16),
                                egui::Stroke::new(2.0, egui::Color32::from_gray(80)),
                                egui::StrokeKind::Inside,
                            );

                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "当前选择  #{:02X}{:02X}{:02X}",
                                        self.rgb[0], self.rgb[1], self.rgb[2]
                                    ))
                                    .strong()
                                    .size(15.0),
                                );
                                ui.add_space(4.0);

                                let mut r = self.rgb[0] as u32;
                                if ui
                                    .add(egui::Slider::new(&mut r, 0..=255).text("R"))
                                    .changed()
                                {
                                    self.rgb[0] = r as u8;
                                    self.sync_hex_from_rgb();
                                }
                                let mut g = self.rgb[1] as u32;
                                if ui
                                    .add(egui::Slider::new(&mut g, 0..=255).text("G"))
                                    .changed()
                                {
                                    self.rgb[1] = g as u8;
                                    self.sync_hex_from_rgb();
                                }
                                let mut b = self.rgb[2] as u32;
                                if ui
                                    .add(egui::Slider::new(&mut b, 0..=255).text("B"))
                                    .changed()
                                {
                                    self.rgb[2] = b as u8;
                                    self.sync_hex_from_rgb();
                                }
                            });
                        });

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label("Hex");
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.hex_input)
                                    .desired_width(92.0)
                                    .char_limit(7),
                            );
                            let enter_pressed = response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if ui.button("应用颜色").clicked() || enter_pressed {
                                match cli::parse_hex6(&self.hex_input) {
                                    Some(color) => self.apply_requested(color),
                                    None => {
                                        self.status =
                                            "Hex 格式错误（应为 6 位十六进制）".to_string();
                                    }
                                }
                            }
                            if ui.button("关灯").clicked() {
                                self.apply_requested(0);
                            }
                        });

                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new("预设")
                                    .size(12.0)
                                    .color(egui::Color32::from_gray(145)),
                            );
                            for (name, color) in [
                                ("橙", 0xFF6600u32),
                                ("绿", 0x00FF00),
                                ("蓝", 0x0000FF),
                                ("白", 0xFFFFFF),
                                ("红", 0xFF0000),
                                ("紫", 0x8000FF),
                            ] {
                                let rgb = [
                                    ((color >> 16) & 0xff) as u8,
                                    ((color >> 8) & 0xff) as u8,
                                    (color & 0xff) as u8,
                                ];
                                let button = egui::Button::new(
                                    egui::RichText::new(name)
                                        .color(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])),
                                )
                                .fill(egui::Color32::from_rgb(22, 32, 49));
                                if ui.add(button).clicked() {
                                    self.apply_requested(color);
                                }
                            }
                        });
                    });

                ui.add_space(12.0);

                // Device card
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(17, 25, 39))
                    .corner_radius(egui::CornerRadius::same(16))
                    .inner_margin(egui::Margin::same(18))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(33, 48, 72)))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("设备").strong().size(16.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("隐藏到托盘").clicked() {
                                        let ctx = ui.ctx().clone();
                                        self.hide_window(&ctx);
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {} + {} LEDs{}",
                                self.status,
                                self.counts.0,
                                self.counts.1,
                                self.fw_version
                                    .map(|v| format!(" · 固件 {v}"))
                                    .unwrap_or_default()
                            ))
                            .size(13.0)
                            .color(egui::Color32::from_gray(170)),
                        );
                        ui.add_space(6.0);
                        let mut auto_start = self.autostart_enabled;
                        if ui
                            .checkbox(&mut auto_start, "开机自启（登录后自动恢复上次颜色）")
                            .changed()
                        {
                            self.set_autostart_from_ui(auto_start);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("重新连接").clicked() {
                                self.reconnect_now();
                            }
                            if ui.button("退出").clicked() {
                                let ctx = ui.ctx().clone();
                                self.quit(&ctx);
                            }
                            ui.label(
                                egui::RichText::new("关闭窗口会隐藏到托盘，灯控继续运行")
                                    .size(12.0)
                                    .color(egui::Color32::from_gray(125)),
                            );
                        });
                    });

                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "提示：睡眠唤醒、重新连接或登录后自启时，会自动重开设备、探测 MCU，并重放上次应用的颜色。",
                    )
                    .size(12.0)
                    .color(egui::Color32::from_gray(120)),
                );
            });
    }
}

impl eframe::App for StcApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.start_hidden {
            self.start_hidden = false;
            self.hide_window(ctx);
        }

        // While hidden, egui keeps the input snapshot from the last visible
        // frame. Do not re-check close_requested then, or the window could
        // never be shown again from the tray.
        if !self.quitting && !self.hidden && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }

        if SUSPEND_PENDING.swap(false, Ordering::SeqCst) {
            self.handle_suspend();
        }
        // Windows can deliver both PBT_APMRESUMEAUTOMATIC and
        // PBT_APMRESUMESUSPEND for one wake. Only act on a resume if the
        // matching suspend was actually handled; otherwise we would close and
        // reopen the device twice after every wake.
        if RESUME_PENDING.swap(false, Ordering::SeqCst) && self.suspended {
            self.handle_resume();
        }

        self.process_pending_actions(ctx);
        if self.quitting {
            return;
        }

        let now = Instant::now();
        if !self.suspended && !self.connected {
            if let Some(at) = self.reconnect_at {
                if now >= at {
                    self.try_connect();
                }
            }
        }

        self.schedule_next(ctx, now);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::bottom("status_bar")
            .default_size(34.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(8, 12, 20))
                    .inner_margin(egui::Margin::symmetric(16, 7)),
            )
            .show(ui, |ui| self.draw_status_bar(ui));

        self.draw_page(ui);
    }
}

fn create_tray() -> Option<TrayIcon> {
    let menu = Menu::new();
    let show = MenuItem::with_id(TRAY_SHOW, "打开控制面板", true, None);
    let off = MenuItem::with_id(TRAY_OFF, "关灯", true, None);
    let reconnect = MenuItem::with_id(TRAY_RECONNECT, "重新连接", true, None);
    let quit = MenuItem::with_id(TRAY_QUIT, "退出", true, None);
    let sep1 = PredefinedMenuItem::separator();
    let sep2 = PredefinedMenuItem::separator();
    menu.append_items(&[&show, &sep1, &reconnect, &off, &sep2, &quit])
        .ok()?;

    let icon = tray_icon::Icon::from_resource(1, Some((32, 32)))
        .or_else(|_| {
            tray_icon::Icon::from_rgba(include_bytes!("../assets/stc-led-32.rgba").to_vec(), 32, 32)
        })
        .ok()?;

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .with_tooltip("stc-led · 正在连接…")
        .with_menu_on_left_click(false)
        .build()
        .ok()
}

fn main() -> eframe::Result {
    // A login autostart launch must stay silent if an instance already exists.
    // Any other launch (e.g. double-clicking the desktop shortcut) asks the
    // existing instance, including one hidden in the notification area, to
    // show its window and then exits.
    let autostart = std::env::args().any(|arg| arg == "--autostart");
    let _single_instance = match acquire_single_instance(!autostart) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => {
            return Ok(());
        }
        Err(error) => {
            // Do not prevent the only instance from running if the mutex
            // check itself fails for an unexpected reason.
            gui_log(&format!("single-instance check failed: {error}"));
            None
        }
    };
    // Created once, on the main thread, and kept alive for the whole process.
    // winit's message pump dispatches its WndProc (see winit's
    // dispatch_peeked_messages, which PeekMessageW's every thread window).
    let _activation_window = match ActivationWindow::install() {
        Ok(window) => Some(window),
        Err(error) => {
            gui_log(&format!("activation window unavailable: {error}"));
            None
        }
    };
    let icon_data = egui::IconData {
        rgba: include_bytes!("../assets/stc-led-256.rgba").to_vec(),
        width: 256,
        height: 256,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_inner_size([560.0, 690.0])
            .with_min_inner_size([480.0, 600.0])
            .with_icon(Arc::new(icon_data)),
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(|cc| Ok(Box::new(StcApp::new(cc)))),
    )
}
