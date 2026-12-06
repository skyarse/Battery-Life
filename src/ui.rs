use crate::{
    Command, Event, Snapshot,
    model::State,
    theme::ResolvedTheme,
    tray_icon::Appearance,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
};

pub struct WindowState {
    pub snapshot: Snapshot,
    pub appearance: Appearance,
    pub theme: ResolvedTheme,
}

slint::slint! {
    import { Button, Palette, ScrollView } from "std-widgets.slint";
    export struct DeviceRow {
        id: string,
        name: string,
        value: string,
        detail: string,
        source: string,
        percent: float,
        has-percent: bool,
        stale: bool,
        can-forget: bool,
    }
    export struct WindowStrings {
        subtitle: string,
        no-devices: string,
        usb-access-title: string,
        usb-access-body: string,
        refresh: string,
        forget: string,
    }
    export component DetailsWindow inherits Window {
        title: "Battery Life";
        preferred-width: 620px;
        preferred-height: 750px;
        min-width: 500px;
        min-height: 560px;
        background: root.light-theme ? #eff2f6 : #18212b;
        in property <[DeviceRow]> rows;
        in property <WindowStrings> tr;
        in property <bool> light-theme: false;
        in property <string> app-version;
        in property <string> status;
        callback refresh();
        callback forget-device(string);
        public function apply-theme(light: bool) {
            Palette.color-scheme = light ? ColorScheme.light : ColorScheme.dark;
        }

        property <color> card-bg: root.light-theme ? #ffffff : #222e3b;
        property <color> text-primary: root.light-theme ? #1b2430 : #f2f5f8;
        property <color> text-secondary: root.light-theme ? #4a5968 : #b4c1cf;
        property <color> text-muted: root.light-theme ? #637384 : #8496a9;
        property <color> bar-track: root.light-theme ? #d8e0e9 : #384657;
        property <color> accent-ok: root.light-theme ? #1f7a5a : #83d6bb;
        property <color> accent-bar: root.light-theme ? #2c9670 : #65c4a2;
        property <color> accent-stale: root.light-theme ? #b36b12 : #e8bd6a;

        VerticalLayout {
            padding: 20px;
            spacing: 12px;
            HorizontalLayout {
                spacing: 10px;
                alignment: start;
                Text { text: "Battery Life"; color: root.text-primary; font-size: 26px; font-weight: 700; }
                Text {
                    text: root.app-version;
                    color: root.text-muted;
                    font-size: 13px;
                    vertical-alignment: bottom;
                }
            }
            Text { text: root.tr.subtitle; color: root.text-secondary; font-size: 14px; }
            ScrollView {
                vertical-stretch: 1;
                VerticalLayout {
                    spacing: 8px;
                    if root.rows.length == 0: Text {
                        text: root.tr.no-devices;
                        color: root.text-secondary;
                    }
                    for row in root.rows: Rectangle {
                        height: card-content.preferred-height + 24px;
                        background: root.card-bg;
                        border-radius: 8px;
                        card-content := VerticalLayout {
                            padding: 12px;
                            spacing: 5px;
                            HorizontalLayout {
                                spacing: 10px;
                                Text { text: row.name; color: root.text-primary; font-size: 15px; font-weight: 600; }
                                Text {
                                    text: row.value;
                                    color: row.stale ? root.accent-stale : root.accent-ok;
                                    horizontal-alignment: right;
                                }
                                if row.can-forget: Button {
                                    text: root.tr.forget;
                                    clicked => { root.forget-device(row.id); }
                                }
                            }
                            if row.has-percent: Rectangle {
                                height: 4px;
                                background: root.bar-track;
                                border-radius: 2px;
                                Rectangle {
                                    x: 0px;
                                    width: parent.width * row.percent / 100;
                                    height: parent.height;
                                    background: row.stale ? root.accent-stale : root.accent-bar;
                                    border-radius: 2px;
                                }
                            }
                            Text { text: row.detail; color: root.text-secondary; font-size: 12px; wrap: word-wrap; }
                            Text { text: row.source; color: root.text-muted; font-size: 11px; }
                        }
                    }
                }
            }
            Text { text: root.status; color: root.text-muted; font-size: 11px; wrap: word-wrap; }
            Rectangle {
                background: root.card-bg;
                border-radius: 8px;
                height: 102px;
                VerticalLayout {
                    padding: 12px;
                    spacing: 5px;
                    Text { text: root.tr.usb-access-title; color: root.text-primary; font-weight: 600; }
                    Text { text: root.tr.usb-access-body; color: root.text-secondary; font-size: 12px; wrap: word-wrap; }
                }
            }
            Button { text: root.tr.refresh; clicked => { root.refresh(); } }
        }
    }
}

thread_local! {
    static DETAILS_WINDOW: RefCell<Option<DetailsWindow>> = const { RefCell::new(None) };
}

pub fn show(shared: &Arc<Mutex<WindowState>>, tx: mpsc::Sender<Event>) -> anyhow::Result<()> {
    DETAILS_WINDOW.with_borrow_mut(|stored| {
        if stored.is_none() {
            let window = DetailsWindow::new()?;
            let refresh_tx = tx.clone();
            window.on_refresh(move || { let _ = refresh_tx.send(Event::Command(Command::Refresh)); });
            window.on_forget_device(move |id| {
                let _ = tx.send(Event::Command(Command::ForgetDevice(id.into())));
            });
            window.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);
            *stored = Some(window);
        }
        let window = stored.as_ref().expect("details window was created");
        update(window, shared);
        window.show()?;
        Ok(())
    })
}

pub fn update_open_window(shared: &Arc<Mutex<WindowState>>) {
    DETAILS_WINDOW.with_borrow(|stored| {
        if let Some(window) = stored {
            update(window, shared);
        }
    });
}

fn update(window: &DetailsWindow, shared: &Arc<Mutex<WindowState>>) {
    let Ok(state) = shared.lock() else { return; };
    let lang = state.appearance.language.resolve();
    let light = state.theme == ResolvedTheme::Light;
    window.set_light_theme(light);
    window.invoke_apply_theme(light);
    window.set_app_version(format!("v{}", state.snapshot.version).into());
    window.set_tr(WindowStrings {
        subtitle: lang.t("app_subtitle").into(),
        no_devices: lang.t("no_devices").into(),
        usb_access_title: lang.t("usb_access_title").into(),
        usb_access_body: lang.t("usb_access_body").into(),
        refresh: lang.t("refresh_readings").into(),
        forget: lang.t("forget_device").into(),
    });
    let rows: Vec<_> = state
        .snapshot
        .visible_devices()
        .map(|d| DeviceRow {
            id: d.id.clone().into(),
            name: lang.device_name(&d.name).into(),
            value: d.label(lang).into(),
            detail: lang.message(&d.detail).into(),
            source: if let Some(reading_time) = d.reading_time() {
                format!("{} · {reading_time}", d.source)
            } else {
                d.source.clone()
            }
            .into(),
            percent: d.percent.unwrap_or_default() as f32,
            has_percent: d.percent.is_some(),
            stale: matches!(d.state, State::Stale | State::Offline),
            can_forget: d.state == State::Offline,
        })
        .collect();
    window.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
    let status = if state.snapshot.warnings.is_empty() {
        lang.t("status_auto").to_owned()
    } else {
        let translated_warnings: Vec<_> = state.snapshot.warnings.iter().map(|w| lang.message(w)).collect();
        format!("{} {}", lang.t("status_auto_short"), translated_warnings.join(" · "))
    };
    window.set_status(SharedString::from(status));
}
