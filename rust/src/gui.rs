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
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const APP_TITLE: &str = "stc-led";
const DEFAULT_COLOR: u32 = 0xFF6600;

const TRAY_SHOW: &str = "show";
const TRAY_OFF: &str = "off";
const TRAY_RECONNECT: &str = "reconnect";
const TRAY_QUIT: &str = "quit";

// ---- Windows suspend/resume notification ---------------------------------

const DEVICE_NOTIFY_CALLBACK: u32 = 2;
const PBT_APMSUSPEND: u32 = 0x0004;
const PBT_APMRESUMESUSPEND: u32 = 0x0007;
const PBT_APMRESUMEAUTOMATIC: u32 = 0x0012;

static RESUME_PENDING: AtomicBool = AtomicBool::new(false);
static SUSPEND_PENDING: AtomicBool = AtomicBool::new(false);
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();

fn gui_log(message: &str) {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path: PathBuf = PathBuf::from(local_app_data)
        .join("stc-led")
        .join("gui.log");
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
    next_health: Instant,
    suspended: bool,
    quitting: bool,
    hidden: bool,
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

        // Wake the eframe event loop when a tray/menu event arrives, including
        // while the main window is hidden in the notification area.
        TrayIconEvent::set_event_handler(Some(|_event| {
            if let Some(ctx) = UI_CTX.get() {
                ctx.request_repaint();
            }
        }));
        MenuEvent::set_event_handler(Some(Arc::new(|_event| {
            if let Some(ctx) = UI_CTX.get() {
                ctx.request_repaint();
            }
        })));

        let tray = create_tray();
        let power = PowerWatcher::new();
        gui_log(&format!(
            "startup; power_notification={}; tray={}",
            power.is_some(),
            tray.is_some()
        ));
        let rgb = [
            ((DEFAULT_COLOR >> 16) & 0xff) as u8,
            ((DEFAULT_COLOR >> 8) & 0xff) as u8,
            (DEFAULT_COLOR & 0xff) as u8,
        ];
        let mut app = Self {
            device: None,
            counts: (64, 64),
            fw_version: None,
            connected: false,
            status: "正在连接…".to_string(),
            rgb,
            hex_input: format!("{DEFAULT_COLOR:06X}"),
            last_color: None,
            reconnect_at: None,
            next_health: Instant::now() + Duration::from_secs(5),
            suspended: false,
            quitting: false,
            hidden: false,
            tray,
            icon_texture,
            _power: power,
        };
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
        self.update_tray_tooltip();
        Ok(())
    }

    fn apply_requested(&mut self, color: u32) {
        self.set_color_ui_state(color);
        self.last_color = Some(color);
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
            self.reconnect_at = Some(Instant::now() + Duration::from_secs(1));
            self.update_tray_tooltip();
        }
    }

    fn ensure_reconnect(&mut self) {
        if self.reconnect_at.is_none() && !self.suspended {
            self.reconnect_at = Some(Instant::now() + Duration::from_millis(100));
        }
    }

    fn try_connect(&mut self) {
        match cli::open_device(None) {
            Ok((mut device, _path)) => match cli::probe_with_open(&mut device, false) {
                Ok(info) => {
                    self.device = Some(device);
                    self.counts = (info.count1, info.count2);
                    self.fw_version = Some(info.version);
                    self.connected = true;
                    self.suspended = false;
                    self.reconnect_at = None;
                    self.next_health = Instant::now() + Duration::from_secs(5);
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
                            self.reconnect_at = Some(Instant::now() + Duration::from_secs(1));
                            self.update_tray_tooltip();
                        }
                    }
                }
                Err(_) => self.mark_disconnected(),
            },
            Err(_) => self.mark_disconnected(),
        }
    }

    fn mark_disconnected(&mut self) {
        self.device = None;
        self.connected = false;
        self.status = "未连接，正在重试…".to_string();
        self.reconnect_at = Some(Instant::now() + Duration::from_secs(2));
        self.update_tray_tooltip();
    }

    fn health_check(&mut self, now: Instant) {
        let result = match self.device.as_mut() {
            Some(device) => cli::probe_with_open(device, false),
            None => {
                self.mark_disconnected();
                return;
            }
        };
        match result {
            Ok(info) => {
                self.counts = (info.count1, info.count2);
                self.fw_version = Some(info.version);
                self.connected = true;
                self.next_health = now + Duration::from_secs(5);
                self.update_tray_tooltip();
            }
            Err(_) => {
                self.status = "设备已断开，等待重连…".to_string();
                self.mark_disconnected();
            }
        }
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
        self.status = "系统已从睡眠唤醒，正在重新连接…".to_string();
        self.reconnect_at = Some(Instant::now() + Duration::from_millis(800));
        self.next_health = Instant::now() + Duration::from_secs(5);
        self.update_tray_tooltip();
    }

    fn reconnect_now(&mut self) {
        self.device = None;
        self.connected = false;
        self.suspended = false;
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
        self.quitting = true;
        self.tray = None; // remove the notification-area icon immediately
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn schedule_next(&self, ctx: &egui::Context, now: Instant) {
        if self.suspended {
            return;
        }
        let next = if self.connected {
            Some(self.next_health)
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

    fn process_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => self.show_window(ctx),
                _ => {}
            }
        }

        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                TRAY_SHOW => self.show_window(ctx),
                TRAY_OFF => self.apply_requested(0),
                TRAY_RECONNECT => self.reconnect_now(),
                TRAY_QUIT => self.quit(ctx),
                _ => {}
            }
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
                        ui.horizontal(|ui| {
                            if ui.button("重新连接").clicked() {
                                self.reconnect_now();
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
                        "提示：睡眠唤醒后会自动重新打开设备、重新探测 MCU，并重放最后一次颜色。",
                    )
                    .size(12.0)
                    .color(egui::Color32::from_gray(120)),
                );
            });
    }
}

impl eframe::App for StcApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        if RESUME_PENDING.swap(false, Ordering::SeqCst) {
            self.handle_resume();
        }

        self.process_events(ctx);

        let now = Instant::now();
        if !self.suspended {
            if self.connected {
                if now >= self.next_health {
                    self.health_check(now);
                }
            } else if let Some(at) = self.reconnect_at {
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
    let icon_data = egui::IconData {
        rgba: include_bytes!("../assets/stc-led-256.rgba").to_vec(),
        width: 256,
        height: 256,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_inner_size([560.0, 620.0])
            .with_min_inner_size([480.0, 540.0])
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
