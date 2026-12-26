mod analytics;
mod autostart;
mod hardware;
mod history;
mod i18n;
mod model;
mod notifications;
mod panel;
mod panel_ui;
mod protocols;
mod system;
mod theme;
mod tray_icon;
mod tray_service;
mod ui;

use analytics::DeviceAnalytics;
use anyhow::{Context, Result};
use history::{DeviceHistory, SampleHistory};
use model::{Device, State};
use notifications::LowBatteryAlerts;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use theme::{ResolvedTheme, ThemePreference};
use tray_icon::{Appearance, Orientation, Style, TrayLevel};
use tray_service::{Handle, ToolTip};
use zbus::blocking::{Connection, connection::Builder};

const RULES: &str = include_str!("../packaging/70-battery-life.rules");

#[derive(Clone, Serialize)]
pub struct Snapshot {
    version: &'static str,
    checked_at: u64,
    devices: Vec<Device>,
    warnings: Vec<String>,
}

impl Snapshot {
    pub fn visible_devices<'a>(&'a self, appearance: &'a Appearance) -> impl Iterator<Item = &'a Device> {
        self.devices
            .iter()
            .filter(|device| device.state != State::Missing && !appearance.is_hidden(&device.id))
    }
}

fn scan() -> Snapshot {
    let mut devices = model::expected();
    let known_count = devices.len();
    let mut warnings = Vec::new();
    system::scan(&mut devices, &mut warnings);
    hardware::scan(&mut devices, &mut warnings);
    devices[known_count..].sort_by(|left, right| left.name.cmp(&right.name).then_with(|| left.id.cmp(&right.id)));
    Snapshot {
        version: env!("CARGO_PKG_VERSION"),
        checked_at: model::now(),
        devices,
        warnings,
    }
}

pub enum Command {
    Refresh,
    OpenWindow,
    TestNotification,
    SetOrientation(Orientation),
    SetStyle(Style),
    SetTheme(ThemePreference),
    SetLanguage(i18n::Language),
    SetThreshold(u8),
    SetSound(bool),
    SetPollInterval(u16),
    SetAutostart(bool),
    ToggleMute(String),
    HideDevice(String),
    RestoreHiddenDevices,
    RenameDevice(String, String),
    ForgetDevice(String),
    TogglePanel(i32, i32),
    ContextMenu(i32, i32),
    PanelUnavailable,
    Quit,
}

pub enum Event {
    Command(Command),
    Snapshot(Snapshot),
}

enum WindowEvent<'a> {
    Update(&'a Snapshot, &'a Appearance, &'a BTreeMap<String, DeviceAnalytics>, ResolvedTheme),
    Show,
}

pub struct BatteryTray {
    snapshot: Snapshot,
    tx: mpsc::Sender<Event>,
    appearance: Appearance,
    icon_theme_path: String,
    tray_level: Option<TrayLevel>,
    has_panel: bool,
}

impl BatteryTray {
    pub fn activate(&mut self, x: i32, y: i32) {
        let command = if self.has_panel {
            Command::TogglePanel(x, y)
        } else {
            Command::OpenWindow
        };
        let _ = self.tx.send(Event::Command(command));
    }

    pub fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    pub fn refresh_tray_level(&mut self, reset_hysteresis: bool) {
        let previous = (!reset_hysteresis).then_some(self.tray_level).flatten();
        let level = TrayLevel::from_devices_smoothed(
            self.snapshot.visible_devices(&self.appearance),
            self.appearance.visual_low_threshold(),
            previous,
            self.snapshot.checked_at,
        );
        self.tray_level = Some(level);
    }

    pub fn icon_name(&self) -> String {
        let level = self.tray_level.unwrap_or_else(|| {
            TrayLevel::from_devices_smoothed(
                self.snapshot.visible_devices(&self.appearance),
                self.appearance.visual_low_threshold(),
                None,
                self.snapshot.checked_at,
            )
        });
        if self.icon_theme_path.is_empty() {
            return level.fallback_system_icon().into();
        }
        self.appearance.icon_name(level)
    }

    pub fn tool_tip(&self) -> ToolTip {
        let lang = self.appearance.language.resolve();
        let low_threshold = self.appearance.visual_low_threshold();
        let description = self
            .snapshot
            .visible_devices(&self.appearance)
            .map(|device| {
                format!(
                    "{}: {}",
                    self.appearance.display_name(device, lang),
                    device.label_at(lang, low_threshold)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        ToolTip {
            title: "Battery Life".into(),
            description: if description.is_empty() {
                lang.t("no_devices").into()
            } else {
                description
            },
        }
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Battery Life: {e:#}");
        std::process::exit(1);
    }
}

fn print_help() {
    let version = env!("CARGO_PKG_VERSION");
    match i18n::Language::System.resolve() {
        i18n::ResolvedLanguage::Russian => println!(
            "Battery Life {version}\n\nБез аргументов: значок в системном трее KDE.\n  --window             Также открыть окно подробностей\n  --once               Прочитать заряд и вывести JSON, без GUI\n  --diagnose           Вывести JSON со снимком и HID-инвентаризацией\n  --print-udev-rules   Вывести правила доступа для поддерживаемых устройств\n  --version            Версия\n\nИнтервал обновления по умолчанию: 30 секунд (настраивается). Отсутствие данных не означает 0%."
        ),
        i18n::ResolvedLanguage::English => println!(
            "Battery Life {version}\n\nNo arguments: run in the KDE Plasma system tray.\n  --window             Also open the details window\n  --once               Read battery levels and print JSON without GUI\n  --diagnose           Print JSON snapshot and HID inventory\n  --print-udev-rules   Print udev rules for supported devices\n  --version            Print version\n\nDefault polling interval: 30 seconds (configurable). Missing data does not mean 0%."
        ),
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args == ["--version"] {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args == ["--print-udev-rules"] {
        print!("{RULES}");
        return Ok(());
    }
    for a in &args {
        anyhow::ensure!(
            ["--once", "--diagnose", "--window"].contains(&a.as_str()),
            "Unknown argument: {a}. Use --help"
        );
    }
    if args.iter().any(|a| a == "--once" || a == "--diagnose") {
        let snapshot = scan();
        let output = if args.iter().any(|a| a == "--diagnose") {
            serde_json::json!({"snapshot": snapshot, "hardware": hardware::inventory()})
        } else {
            serde_json::to_value(snapshot)?
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    anyhow::ensure!(
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        "A Wayland session is required. Use --diagnose for headless diagnostics"
    );
    let instance = Builder::session()
        .and_then(|builder| builder.method_timeout(Duration::from_secs(3)).build())
        .context("Could not connect to the session D-Bus")?;
    instance
        .request_name("io.github.skyarse.BatteryLife")
        .context("Battery Life is already running or its D-Bus name is unavailable")?;

    let (tx, rx) = mpsc::channel();
    let initial = Snapshot {
        version: env!("CARGO_PKG_VERSION"),
        checked_at: model::now(),
        devices: model::expected(),
        warnings: vec![],
    };
    let appearance = Appearance::load();
    let system_theme = theme::detect_system_theme(Some(&instance));
    let resolved_theme = appearance.theme.resolve(system_theme);
    let show_window = args.iter().any(|a| a == "--window");
    let shared = Arc::new(Mutex::new(ui::WindowState {
        snapshot: initial.clone(),
        appearance: appearance.clone(),
        analytics: BTreeMap::new(),
        theme: resolved_theme,
    }));
    let has_window = match slint::BackendSelector::new().select() {
        Ok(()) => true,
        Err(error) if show_window => return Err(error.into()),
        Err(error) => {
            eprintln!("Battery Life: details window unavailable: {error:#}");
            false
        }
    };
    let handle = tray_service::spawn(
        BatteryTray {
            snapshot: initial,
            tx: tx.clone(),
            appearance,
            icon_theme_path: tray_icon::theme_path(),
            tray_level: None,
            has_panel: true,
        },
        Builder::session()?.method_timeout(Duration::from_secs(3)),
    )
    .context("Could not create KDE system tray icon")?;
    if !has_window {
        monitor(handle, rx, instance, |_| {});
        return Ok(());
    }

    if show_window {
        ui::show(&shared, tx.clone())?;
    }
    std::thread::spawn(move || {
        monitor(handle, rx, instance, |event| {
            let show = matches!(event, WindowEvent::Show);
            if let WindowEvent::Update(snapshot, appearance, analytics, resolved) = event
                && let Ok(mut current) = shared.lock()
            {
                current.snapshot = snapshot.clone();
                current.appearance = appearance.clone();
                current.analytics = analytics.clone();
                current.theme = resolved;
            }
            let shared_update = shared.clone();
            let tx = tx.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if show {
                    if let Err(error) = ui::show(&shared_update, tx) {
                        eprintln!("Battery Life: could not open window: {error}");
                    }
                } else {
                    ui::update_open_window(&shared_update);
                }
            });
        });
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    });
    slint::run_event_loop_until_quit()?;
    Ok(())
}

fn spawn_scanner(event_tx: mpsc::Sender<Event>) -> mpsc::Sender<()> {
    let (scan_tx, scan_rx) = mpsc::channel();
    std::thread::spawn(move || {
        while scan_rx.recv().is_ok() {
            // Coalesce burst triggers that arrived while a scan was already running.
            while scan_rx.try_recv().is_ok() {}
            let snapshot = scan();
            if event_tx.send(Event::Snapshot(snapshot)).is_err() {
                break;
            }
        }
    });
    scan_tx
}

fn monitor(
    handle: Handle,
    rx: mpsc::Receiver<Event>,
    session: Connection,
    window_event: impl Fn(WindowEvent<'_>),
) {
    let Some((sender, mut appearance, mut snapshot)) =
        handle.read(|tray| (tray.tx.clone(), tray.appearance.clone(), tray.snapshot.clone()))
    else {
        return;
    };
    let panel = panel::Panel::start(sender.clone());
    let scan_tx = spawn_scanner(sender.clone());
    system::spawn_watcher(sender);
    let history_path = history::state_path();
    let mut history = history_path
        .as_deref()
        .map(DeviceHistory::load)
        .transpose()
        .unwrap_or_else(|error| {
            eprintln!("Battery Life: could not read battery history: {error:#}");
            None
        })
        .unwrap_or_default();
    let mut history_dirty = false;
    let samples_path = history::samples_path();
    let mut samples = samples_path
        .as_deref()
        .map(SampleHistory::load)
        .transpose()
        .unwrap_or_else(|error| {
            eprintln!("Battery Life: could not read charge samples: {error:#}");
            None
        })
        .unwrap_or_default();
    let mut samples_dirty = false;
    let mut analytics_map: BTreeMap<String, DeviceAnalytics> = BTreeMap::new();
    let mut alerts = LowBatteryAlerts::default();
    if let Err(error) = autostart::sync_if_enabled() {
        eprintln!("Battery Life: could not refresh autostart entry: {error:#}");
    }
    let mut autostart_enabled = autostart::is_enabled();
    let mut system_theme = theme::detect_system_theme(Some(&session));
    let mut panel_system_theme = theme::detect_panel_theme(Some(&session));
    let mut resolved_theme = appearance.theme.resolve(system_theme);
    let mut resolved_panel_theme = appearance.theme.resolve(panel_system_theme);

    // Populate localized UI strings and settings before the first hardware scan completes.
    panel.send(panel::Message::Update(
        snapshot.clone(),
        appearance.clone(),
        analytics_map.clone(),
        resolved_panel_theme,
        autostart_enabled,
    ));

    let _ = scan_tx.send(());
    let mut next_scan = Instant::now() + appearance.poll_interval();

    loop {
        match rx.recv_timeout(next_scan.saturating_duration_since(Instant::now())) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = scan_tx.send(());
                next_scan = Instant::now() + appearance.poll_interval();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(Event::Snapshot(mut next_snapshot)) => {
                history_dirty |= history.update(&mut next_snapshot.devices);
                if let Some(path) = history_path.as_deref().filter(|_| history_dirty) {
                    match history.save(path) {
                        Ok(()) => history_dirty = false,
                        Err(error) => {
                            next_snapshot
                                .warnings
                                .push(format!("Could not save battery history: {error:#}"));
                        }
                    }
                }
                samples_dirty |= samples.record(&next_snapshot.devices, next_snapshot.checked_at);
                if let Some(path) = samples_path.as_deref().filter(|_| samples_dirty) {
                    match samples.save(path) {
                        Ok(()) => samples_dirty = false,
                        Err(error) => {
                            next_snapshot
                                .warnings
                                .push(format!("Could not save charge history: {error:#}"));
                        }
                    }
                }
                analytics_map = next_snapshot
                    .devices
                    .iter()
                    .map(|device| {
                        (
                            device.id.clone(),
                            analytics::analyze(
                                samples.samples_for(&device.id),
                                samples.last_charged_at(&device.id),
                                device,
                            ),
                        )
                    })
                    .collect();
                alerts.update(&next_snapshot.devices, &session, &appearance);
                system_theme = theme::detect_system_theme(Some(&session));
                panel_system_theme = theme::detect_panel_theme(Some(&session));
                resolved_theme = appearance.theme.resolve(system_theme);
                resolved_panel_theme = appearance.theme.resolve(panel_system_theme);
                snapshot = next_snapshot;
                window_event(WindowEvent::Update(&snapshot, &appearance, &analytics_map, resolved_theme));
                panel.send(panel::Message::Update(
                    snapshot.clone(),
                    appearance.clone(),
                    analytics_map.clone(),
                    resolved_panel_theme,
                    autostart_enabled,
                ));
                if handle
                    .update(|tray| {
                        tray.snapshot = snapshot.clone();
                        tray.refresh_tray_level(false);
                    })
                    .is_none()
                {
                    return;
                }
                next_scan = Instant::now() + appearance.poll_interval();
            }
            Ok(Event::Command(command)) => match command {
                Command::Refresh => {
                    let _ = scan_tx.send(());
                }
                Command::OpenWindow => {
                    system_theme = theme::detect_system_theme(Some(&session));
                    let next_window_theme = appearance.theme.resolve(system_theme);
                    if next_window_theme != resolved_theme {
                        resolved_theme = next_window_theme;
                        window_event(WindowEvent::Update(&snapshot, &appearance, &analytics_map, resolved_theme));
                    }
                    window_event(WindowEvent::Show);
                }
                Command::TestNotification => {
                    if let Err(error) = notifications::send_test(&session, &appearance) {
                        eprintln!("Battery Life: failed to send test notification: {error}");
                    }
                }
                Command::TogglePanel(x, y) => {
                    panel_system_theme = theme::detect_panel_theme(Some(&session));
                    let next_panel_theme = appearance.theme.resolve(panel_system_theme);
                    if next_panel_theme != resolved_panel_theme {
                        resolved_panel_theme = next_panel_theme;
                        panel.send(panel::Message::Update(
                            snapshot.clone(),
                            appearance.clone(),
                            analytics_map.clone(),
                            resolved_panel_theme,
                            autostart_enabled,
                        ));
                    }
                    panel.send(panel::Message::Toggle(x, y));
                }
                Command::ContextMenu(x, y) => {
                    panel_system_theme = theme::detect_panel_theme(Some(&session));
                    let next_panel_theme = appearance.theme.resolve(panel_system_theme);
                    if next_panel_theme != resolved_panel_theme {
                        resolved_panel_theme = next_panel_theme;
                        panel.send(panel::Message::Update(
                            snapshot.clone(),
                            appearance.clone(),
                            analytics_map.clone(),
                            resolved_panel_theme,
                            autostart_enabled,
                        ));
                    }
                    panel.send(panel::Message::ContextMenu(x, y));
                }
                Command::PanelUnavailable => {
                    handle.set_has_panel(false);
                }
                Command::SetAutostart(enabled) => match autostart::set_enabled(enabled) {
                    Ok(()) => {
                        autostart_enabled = enabled;
                        panel.send(panel::Message::Update(
                            snapshot.clone(),
                            appearance.clone(),
                            analytics_map.clone(),
                            resolved_panel_theme,
                            autostart_enabled,
                        ));
                    }
                    Err(error) => {
                        eprintln!("Battery Life: could not update autostart: {error:#}");
                        autostart_enabled = autostart::is_enabled();
                        panel.send(panel::Message::Update(
                            snapshot.clone(),
                            appearance.clone(),
                            analytics_map.clone(),
                            resolved_panel_theme,
                            autostart_enabled,
                        ));
                    }
                },
                Command::ForgetDevice(id) => {
                    alerts.forget(&id);
                    if history.forget(&id) {
                        history_dirty = true;
                        if let Some(path) = history_path.as_deref() {
                            match history.save(path) {
                                Ok(()) => history_dirty = false,
                                Err(error) => {
                                    eprintln!("Battery Life: could not save battery history: {error:#}");
                                }
                            }
                        }
                    }
                    if samples.forget(&id) {
                        samples_dirty = true;
                        if let Some(path) = samples_path.as_deref() {
                            match samples.save(path) {
                                Ok(()) => samples_dirty = false,
                                Err(error) => {
                                    eprintln!("Battery Life: could not save charge history: {error:#}");
                                }
                            }
                        }
                    }
                    analytics_map.remove(&id);
                    let mut prefs_changed = appearance.muted_devices.remove(&id);
                    prefs_changed |= appearance.hidden_devices.remove(&id);
                    prefs_changed |= appearance.custom_names.remove(&id).is_some();
                    if prefs_changed {
                        let _ = appearance.save();
                    }
                    if id.starts_with("auto-") {
                        snapshot.devices.retain(|d| d.id != id);
                    } else if let Some(device) = snapshot.devices.iter_mut().find(|d| d.id == id) {
                        device.state = State::Missing;
                        device.percent = None;
                        device.level = None;
                        device.updated_at = None;
                    }
                    let _ = handle.update(|tray| {
                        tray.snapshot = snapshot.clone();
                        tray.appearance = appearance.clone();
                        tray.refresh_tray_level(true);
                    });
                    panel.send(panel::Message::Update(
                        snapshot.clone(),
                        appearance.clone(),
                        analytics_map.clone(),
                        resolved_panel_theme,
                        autostart_enabled,
                    ));
                    window_event(WindowEvent::Update(&snapshot, &appearance, &analytics_map, resolved_theme));
                }
                Command::SetOrientation(_)
                | Command::SetStyle(_)
                | Command::SetTheme(_)
                | Command::SetLanguage(_)
                | Command::SetThreshold(_)
                | Command::SetSound(_)
                | Command::SetPollInterval(_)
                | Command::ToggleMute(_)
                | Command::HideDevice(_)
                | Command::RestoreHiddenDevices
                | Command::RenameDevice(_, _) => {
                    let mut recheck_alerts = false;
                    match command {
                        Command::SetOrientation(value) => appearance.orientation = value,
                        Command::SetStyle(value) => appearance.style = value,
                        Command::SetTheme(value) => {
                            appearance.theme = value;
                            system_theme = theme::detect_system_theme(Some(&session));
                            panel_system_theme = theme::detect_panel_theme(Some(&session));
                            resolved_theme = appearance.theme.resolve(system_theme);
                            resolved_panel_theme = appearance.theme.resolve(panel_system_theme);
                        }
                        Command::SetLanguage(value) => appearance.language = value,
                        Command::SetThreshold(value) => {
                            appearance.notification_threshold = value;
                            recheck_alerts = true;
                        }
                        Command::SetSound(value) => appearance.notification_sound = value,
                        Command::SetPollInterval(value) => {
                            appearance.poll_interval_secs = value;
                            next_scan = Instant::now() + appearance.poll_interval();
                        }
                        Command::ToggleMute(id) => {
                            if !appearance.muted_devices.remove(&id) {
                                appearance.muted_devices.insert(id);
                            } else {
                                recheck_alerts = true;
                            }
                        }
                        Command::HideDevice(id) => {
                            appearance.hidden_devices.insert(id);
                        }
                        Command::RestoreHiddenDevices => {
                            appearance.hidden_devices.clear();
                            recheck_alerts = true;
                        }
                        Command::RenameDevice(id, name) => {
                            appearance.set_custom_name(id, &name);
                        }
                        _ => unreachable!(),
                    }
                    if recheck_alerts {
                        alerts.update(&snapshot.devices, &session, &appearance);
                    }
                    let _ = handle.update(|tray| {
                        tray.appearance = appearance.clone();
                        tray.refresh_tray_level(true);
                    });
                    panel.send(panel::Message::Update(
                        snapshot.clone(),
                        appearance.clone(),
                        analytics_map.clone(),
                        resolved_panel_theme,
                        autostart_enabled,
                    ));
                    if let Err(error) = appearance.save() {
                        eprintln!("Battery Life: could not save settings: {error:#}");
                    }
                    window_event(WindowEvent::Update(&snapshot, &appearance, &analytics_map, resolved_theme));
                }
                Command::Quit => return,
            },
        }
    }
}
