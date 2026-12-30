use crate::{BatteryTray, Command, Event};
use anyhow::Result;
use futures_util::StreamExt;
use std::sync::{Arc, Mutex};
use zbus::{Connection, ObjectPath, Proxy, block_on};

const PATH: &str = "/StatusNotifierItem";
const INTERFACE: &str = "org.kde.StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

type Pixmaps = Vec<(i32, i32, Vec<u8>)>;
type Tooltip = (String, Pixmaps, String, String);

#[derive(Clone, Default)]
pub struct ToolTip {
    pub title: String,
    pub description: String,
}

pub struct Handle {
    state: Arc<Mutex<BatteryTray>>,
    connection: Connection,
}

impl Handle {
    pub fn read<R>(&self, inspect: impl FnOnce(&BatteryTray) -> R) -> Option<R> {
        let tray = self.state.lock().ok()?;
        Some(inspect(&tray))
    }

    pub fn update<R>(&self, update: impl FnOnce(&mut BatteryTray) -> R) -> Option<R> {
        let result = {
            let mut tray = self.state.lock().ok()?;
            update(&mut tray)
        };
        for signal in ["NewIcon", "NewToolTip"] {
            let _ =
                block_on(
                    self.connection
                        .emit_signal(None::<&str>, PATH, INTERFACE, signal, &()),
                );
        }
        Some(result)
    }

    pub fn set_has_panel(&self, has_panel: bool) {
        if let Ok(mut tray) = self.state.lock() {
            tray.has_panel = has_panel;
        }
    }
}

struct StatusNotifierItem(Arc<Mutex<BatteryTray>>);

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    fn activate(&self, x: i32, y: i32) {
        if let Ok(mut tray) = self.0.lock() {
            tray.activate(x, y);
        }
    }

    fn context_menu(&self, x: i32, y: i32) {
        if let Ok(tray) = self.0.lock() {
            let command = if tray.has_panel {
                Command::ContextMenu(x, y)
            } else {
                Command::OpenWindow
            };
            let _ = tray.tx.send(Event::Command(command));
        }
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}
    fn provide_xdg_activation_token(&self, _token: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &zbus::object_server::SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "battery-life"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "Battery Life"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked("/NO_DBUSMENU")
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> String {
        self.0
            .lock()
            .map(|tray| tray.icon_theme_path())
            .unwrap_or_default()
    }
    #[zbus(property)]
    fn icon_name(&self) -> String {
        self.0
            .lock()
            .map(|tray| tray.icon_name())
            .unwrap_or_default()
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Pixmaps {
        Vec::new()
    }
    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Pixmaps {
        Vec::new()
    }
    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Pixmaps {
        Vec::new()
    }
    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn tool_tip(&self) -> Tooltip {
        let tip = self
            .0
            .lock()
            .map(|tray| tray.tool_tip())
            .unwrap_or_default();
        (String::new(), Vec::new(), tip.title, tip.description)
    }
}

fn is_watcher_missing(error: &zbus::Error) -> bool {
    matches!(
        error,
        zbus::Error::FDO(reason)
            if matches!(reason.as_ref(), zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_))
    )
}

fn register(connection: &Connection) -> std::result::Result<(), zbus::Error> {
    let watcher = block_on(Proxy::new(
        connection,
        WATCHER,
        "/StatusNotifierWatcher",
        WATCHER,
    ))?;
    block_on(watcher.call::<_, _, ()>("RegisterStatusNotifierItem", &(PATH,)))?;
    Ok(())
}

pub fn spawn(tray: BatteryTray, builder: zbus::connection::Builder<'_>) -> Result<Handle> {
    let state = Arc::new(Mutex::new(tray));
    let connection = block_on(
        builder
            .serve_at(PATH, StatusNotifierItem(state.clone()))
            .build(),
    )?;
    let dbus = block_on(zbus::fdo::DBusProxy::new(&connection))?;
    let mut changes = block_on(dbus.receive_name_owner_changed_with_args(&[(0, WATCHER)]))?;
    match register(&connection) {
        Ok(()) => {}
        Err(error) if is_watcher_missing(&error) => {
            // Autostart can launch before Plasma registers StatusNotifierWatcher; wait for NameOwnerChanged.
            eprintln!("Battery Life tray: waiting for {WATCHER} to appear on D-Bus");
        }
        Err(error) => return Err(error.into()),
    }
    let watcher_connection = connection.clone();
    std::thread::spawn(move || {
        while let Some(change) = block_on(changes.next()) {
            if let Ok(args) = change.args()
                && args.name().as_str() == WATCHER
                && args.new_owner().as_ref().is_some()
                && let Err(error) = register(&watcher_connection)
            {
                eprintln!("Battery Life tray: {error:#}");
            }
        }
    });
    Ok(Handle { state, connection })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Snapshot, tray_icon::Appearance};
    use std::sync::mpsc;

    #[test]
    fn right_click_requests_exit_menu_without_advertising_native_menu() {
        let (tx, rx) = mpsc::channel();
        let item = StatusNotifierItem(Arc::new(Mutex::new(BatteryTray {
            snapshot: Snapshot {
                version: "test",
                checked_at: 0,
                devices: vec![],
                warnings: vec![],
            },
            tx,
            appearance: Appearance::default(),
            icon_theme_path: String::new(),
            tray_level: None,
            has_panel: true,
        })));
        assert_eq!(item.menu().as_str(), "/NO_DBUSMENU");
        assert!(!item.item_is_menu());
        item.context_menu(120, 800);
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Command(Command::ContextMenu(120, 800)))
        ));
        item.activate(120, 800);
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Command(Command::TogglePanel(120, 800)))
        ));
        assert_eq!(item.tool_tip().2, "Battery Life");
        item.0.lock().unwrap().has_panel = false;
        item.context_menu(120, 800);
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Command(Command::OpenWindow))
        ));
    }

    #[test]
    fn second_instance_forwards_window_request_without_taking_ownership() -> Result<()> {
        let (_bus, address) = start_test_bus()?;
        let connect = || block_on(zbus::connection::Builder::address(address.as_str()).build());
        let first = connect()?;
        let second = connect()?;
        let (tx, rx) = mpsc::channel();
        assert!(crate::claim_instance(&first, tx, false)?);
        let (other, _) = mpsc::channel();
        assert!(!crate::claim_instance(&second, other, true)?);
        assert!(matches!(
            rx.recv_timeout(std::time::Duration::from_secs(2))?,
            Event::Command(Command::OpenWindow)
        ));
        Ok(())
    }

    struct Watcher(mpsc::Sender<String>);
    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, service: &str) {
            let _ = self.0.send(service.to_owned());
        }
    }

    struct Bus(std::process::Child);
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn start_test_bus() -> Result<(Bus, String)> {
        use std::{
            io::{BufRead, BufReader},
            process::{Command as ProcessCommand, Stdio},
            sync::atomic::{AtomicU64, Ordering},
        };
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let address_arg = format!(
            "--address=unix:abstract=battery-life-tray-test-{}-{seq}",
            std::process::id()
        );
        let mut bus = Bus(ProcessCommand::new("dbus-daemon")
            .args(["--session", "--nofork", &address_arg, "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()?);
        let mut address = String::new();
        BufReader::new(bus.0.stdout.as_mut().unwrap()).read_line(&mut address)?;
        Ok((bus, address.trim().to_owned()))
    }

    #[test]
    fn dbus_registers_custom_context_menu_and_keeps_left_activation_separate() -> Result<()> {
        let (_bus, address) = start_test_bus()?;
        let (tx, rx) = mpsc::channel();
        let (registered, registrations) = mpsc::channel();
        let client = block_on(
            zbus::connection::Builder::address(address.as_str())
                .method_timeout(std::time::Duration::from_secs(3))
                .name(WATCHER)
                .serve_at("/StatusNotifierWatcher", Watcher(registered))
                .build(),
        )?;
        let handle = spawn(
            BatteryTray {
                snapshot: Snapshot {
                    version: "test",
                    checked_at: 0,
                    devices: vec![],
                    warnings: vec![],
                },
                tx,
                appearance: Appearance::default(),
                icon_theme_path: String::new(),
                tray_level: None,
                has_panel: true,
            },
            zbus::connection::Builder::address(address.as_str()),
        )?;
        assert_eq!(
            registrations.recv_timeout(std::time::Duration::from_secs(1))?,
            PATH
        );
        let proxy = block_on(Proxy::new(
            &client,
            handle.connection.unique_name().unwrap().as_str(),
            PATH,
            INTERFACE,
        ))?;
        handle
            .update(|tray| tray.icon_theme_path = "/test/icons".into())
            .unwrap();
        let icon_path: String = block_on(proxy.get_property("IconThemePath"))?;
        assert_eq!(icon_path, "/test/icons");
        let menu: zbus::OwnedObjectPath = block_on(proxy.get_property("Menu"))?;
        assert_eq!(menu.as_str(), "/NO_DBUSMENU");
        let tooltip: Tooltip = block_on(proxy.get_property("ToolTip"))?;
        assert_eq!(tooltip.2, "Battery Life");
        block_on(proxy.call::<_, _, ()>("ContextMenu", &(120_i32, 800_i32)))?;
        assert!(matches!(
            rx.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(Event::Command(Command::ContextMenu(120, 800)))
        ));
        block_on(proxy.call::<_, _, ()>("Activate", &(140_i32, 820_i32)))?;
        assert!(matches!(
            rx.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(Event::Command(Command::TogglePanel(140, 820)))
        ));
        Ok(())
    }

    #[test]
    fn autostart_survives_missing_watcher_and_registers_when_watcher_appears() -> Result<()> {
        let (_bus, address) = start_test_bus()?;
        let (tx, _rx) = mpsc::channel();
        let _handle = spawn(
            BatteryTray {
                snapshot: Snapshot {
                    version: "test",
                    checked_at: 0,
                    devices: vec![],
                    warnings: vec![],
                },
                tx,
                appearance: Appearance::default(),
                icon_theme_path: String::new(),
                tray_level: None,
                has_panel: true,
            },
            zbus::connection::Builder::address(address.as_str()),
        )?;
        let (registered, registrations) = mpsc::channel();
        let _watcher = block_on(
            zbus::connection::Builder::address(address.as_str())
                .method_timeout(std::time::Duration::from_secs(3))
                .name(WATCHER)
                .serve_at("/StatusNotifierWatcher", Watcher(registered))
                .build(),
        )?;
        assert_eq!(
            registrations.recv_timeout(std::time::Duration::from_secs(2))?,
            PATH
        );
        Ok(())
    }
}
