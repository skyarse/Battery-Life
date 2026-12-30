use crate::{
    Command, Event, Snapshot,
    analytics::{self, DeviceAnalytics},
    model::State,
    theme::ResolvedTheme,
    tray_icon::Appearance,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
};

pub struct WindowState {
    pub snapshot: Snapshot,
    pub appearance: Appearance,
    pub analytics: BTreeMap<String, DeviceAnalytics>,
    pub theme: ResolvedTheme,
}

slint::slint! {
    #[edition = "1.19"]
    import { Button, LineEdit, Palette, ScrollView } from "std-widgets.slint";
    export struct DeviceRow {
        id: string,
        name: string,
        has-custom-name: bool,
        value: string,
        eta-summary: string,
        detail: string,
        source: string,
        percent: float,
        has-percent: bool,
        chart-bars: [float],
        stale: bool,
        low: bool,
        muted: bool,
        can-forget: bool,
        can-hide: bool,
    }
    export struct WindowStrings {
        subtitle: string,
        no-devices: string,
        usb-access-title: string,
        usb-access-body: string,
        refresh: string,
        quit: string,
        mute: string,
        unmute: string,
        rename: string,
        rename-placeholder: string,
        save: string,
        reset: string,
        cancel: string,
        hide: string,
        forget: string,
        restore-hidden: string,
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
        in property <bool> show-usb-help: false;
        in property <int> hidden-count: 0;
        in property <float> low-threshold: 25;
        in property <string> app-version;
        in property <string> status;
        in-out property <string> editing-id;
        in-out property <string> editing-text;
        callback refresh();
        callback quit();
        callback toggle-mute(string);
        callback hide-device(string);
        callback restore-hidden();
        callback rename-device(string, string);
        callback forget-device(string);
        public function apply-theme(light: bool) {
            Palette.color-scheme = light ? ColorScheme.light : ColorScheme.dark;
        }

        property <color> card-bg: root.light-theme ? #ffffff : #222e3b;
        property <color> text-primary: root.light-theme ? #1b2430 : #f2f5f8;
        property <color> text-secondary: root.light-theme ? #4a5968 : #b4c1cf;
        property <color> text-muted: root.light-theme ? #637384 : #8496a9;
        property <color> bar-track: root.light-theme ? #d8e0e9 : #384657;
        property <color> chart-bg: root.light-theme ? #eef2f6 : #1b2530;
        property <color> accent-ok: root.light-theme ? #1f7a5a : #83d6bb;
        property <color> accent-bar: root.light-theme ? #2c9670 : #65c4a2;
        property <color> accent-low: root.light-theme ? #b35a12 : #f4bd5a;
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
                    alignment: start;
                    if root.rows.length == 0: Text {
                        text: root.tr.no-devices;
                        color: root.text-secondary;
                    }
                    for row in root.rows: Rectangle {
                        height: card-content.preferred-height;
                        background: root.card-bg;
                        border-radius: 8px;
                        card-content := VerticalLayout {
                            padding: 12px;
                            spacing: 6px;
                            HorizontalLayout {
                                spacing: 10px;
                                Text {
                                    text: row.name;
                                    min-width: 0px;
                                    horizontal-stretch: 1;
                                    color: root.text-primary;
                                    font-size: 15px;
                                    font-weight: 600;
                                    overflow: elide;
                                }
                                Text {
                                    text: row.value;
                                    horizontal-stretch: 0;
                                    color: row.low ? root.accent-low : row.stale ? root.accent-stale : root.accent-ok;
                                    horizontal-alignment: right;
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
                                    background: row.low ? root.accent-low : row.stale ? root.accent-stale : root.accent-bar;
                                    border-radius: 2px;
                                }
                            }
                            if row.chart-bars.length >= 2: Rectangle {
                                height: 30px;
                                background: root.chart-bg;
                                border-radius: 4px;
                                HorizontalLayout {
                                    padding: 4px;
                                    spacing: 2px;
                                    for level in row.chart-bars: Rectangle {
                                        horizontal-stretch: 1;
                                        background: transparent;
                                        Rectangle {
                                            x: 0px;
                                            y: parent.height - self.height;
                                            width: parent.width;
                                            height: max(2px, parent.height * level / 100);
                                            border-radius: 1.5px;
                                            background: level <= root.low-threshold ? root.accent-low : root.accent-bar;
                                        }
                                    }
                                }
                            }
                            if row.eta-summary != "": Text {
                                text: row.eta-summary;
                                color: root.text-secondary;
                                font-size: 12px;
                                wrap: word-wrap;
                            }
                            Text { text: row.detail; color: root.text-secondary; font-size: 12px; wrap: word-wrap; }
                            Text { text: row.source; color: root.text-muted; font-size: 11px; }
                            if root.editing-id == row.id: HorizontalLayout {
                                spacing: 6px;
                                LineEdit {
                                    horizontal-stretch: 1;
                                    text <=> root.editing-text;
                                    placeholder-text: root.tr.rename-placeholder;
                                    accepted => {
                                        root.rename-device(row.id, root.editing-text);
                                        root.editing-id = "";
                                    }
                                }
                                Button {
                                    horizontal-stretch: 0;
                                    text: root.tr.save;
                                    clicked => {
                                        root.rename-device(row.id, root.editing-text);
                                        root.editing-id = "";
                                    }
                                }
                                if row.has-custom-name: Button {
                                    horizontal-stretch: 0;
                                    text: root.tr.reset;
                                    clicked => {
                                        root.rename-device(row.id, "");
                                        root.editing-id = "";
                                    }
                                }
                                Button {
                                    horizontal-stretch: 0;
                                    text: root.tr.cancel;
                                    clicked => { root.editing-id = ""; }
                                }
                            }
                            if root.editing-id != row.id: HorizontalLayout {
                                spacing: 6px;
                                alignment: start;
                                Button {
                                    text: row.muted ? root.tr.unmute : root.tr.mute;
                                    clicked => { root.toggle-mute(row.id); }
                                }
                                Button {
                                    text: root.tr.rename;
                                    clicked => {
                                        root.editing-id = row.id;
                                        root.editing-text = row.name;
                                    }
                                }
                                if row.can-forget: Button {
                                    text: root.tr.forget;
                                    clicked => { root.forget-device(row.id); }
                                }
                                if row.can-hide: Button {
                                    text: root.tr.hide;
                                    clicked => { root.hide-device(row.id); }
                                }
                            }
                        }
                    }
                }
            }
            Text { text: root.status; color: root.text-muted; font-size: 11px; wrap: word-wrap; }
            if root.show-usb-help: Rectangle {
                background: root.card-bg;
                border-radius: 8px;
                height: usb-content.preferred-height;
                usb-content := VerticalLayout {
                    padding: 12px;
                    spacing: 5px;
                    Text { text: root.tr.usb-access-title; color: root.text-primary; font-weight: 600; }
                    Text { text: root.tr.usb-access-body; color: root.text-secondary; font-size: 12px; wrap: word-wrap; }
                }
            }
            HorizontalLayout {
                spacing: 8px;
                Button { horizontal-stretch: 1; text: root.tr.refresh; clicked => { root.refresh(); } }
                Button { text: root.tr.quit; clicked => { root.quit(); } }
                if root.hidden-count > 0: Button {
                    horizontal-stretch: 0;
                    text: root.tr.restore-hidden;
                    clicked => { root.restore-hidden(); }
                }
            }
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
            let sender = tx.clone();
            window.on_quit(move || {
                let _ = sender.send(Event::Command(Command::Quit));
            });
            let sender = tx.clone();
            window.on_refresh(move || {
                let _ = sender.send(Event::Command(Command::Refresh));
            });
            let sender = tx.clone();
            window.on_toggle_mute(move |id| {
                let _ = sender.send(Event::Command(Command::ToggleMute(id.into())));
            });
            let sender = tx.clone();
            window.on_hide_device(move |id| {
                let _ = sender.send(Event::Command(Command::HideDevice(id.into())));
            });
            let sender = tx.clone();
            window.on_restore_hidden(move || {
                let _ = sender.send(Event::Command(Command::RestoreHiddenDevices));
            });
            let sender = tx.clone();
            window.on_rename_device(move |id, name| {
                let _ = sender.send(Event::Command(Command::RenameDevice(
                    id.into(),
                    name.into(),
                )));
            });
            window.on_forget_device(move |id| {
                let _ = tx.send(Event::Command(Command::ForgetDevice(id.into())));
            });
            window
                .window()
                .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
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
    let Ok(state) = shared.lock() else {
        return;
    };
    let lang = state.appearance.language.resolve();
    let low_threshold = state.appearance.visual_low_threshold();
    let hidden_count = state.appearance.hidden_devices.len();
    let light = state.theme == ResolvedTheme::Light;
    window.set_light_theme(light);
    window.invoke_apply_theme(light);
    window.set_low_threshold(f32::from(low_threshold));
    window.set_app_version(format!("v{}", state.snapshot.version).into());
    window.set_tr(WindowStrings {
        subtitle: lang.t("app_subtitle").into(),
        no_devices: lang.t("no_devices").into(),
        usb_access_title: lang.t("usb_access_title").into(),
        usb_access_body: lang.t("usb_access_body").into(),
        refresh: lang.t("refresh_readings").into(),
        quit: lang.t("quit").into(),
        mute: lang.t("mute_device").into(),
        unmute: lang.t("unmute_device").into(),
        rename: lang.t("rename_device").into(),
        rename_placeholder: lang.t("rename_placeholder").into(),
        save: lang.t("save").into(),
        reset: lang.t("reset").into(),
        cancel: lang.t("cancel").into(),
        hide: lang.t("hide_device").into(),
        forget: lang.t("forget_device").into(),
        restore_hidden: lang
            .t_fmt("restore_hidden", &[("count", hidden_count.to_string())])
            .into(),
    });
    let mut has_access_issue = false;
    let rows: Vec<_> = state
        .snapshot
        .visible_devices(&state.appearance)
        .map(|d| {
            has_access_issue |= matches!(d.state, State::PermissionDenied | State::Unavailable);
            let info = state.analytics.get(&d.id);
            let mut meta_parts = Vec::new();
            if let Some(secs) = info.and_then(|i| i.eta_secs) {
                meta_parts.push(lang.t_fmt(
                    "eta_remaining",
                    &[("eta", analytics::format_eta(secs, lang))],
                ));
            }
            if let Some(time) = info
                .and_then(|i| i.last_charged_at)
                .and_then(analytics::format_charged_time)
            {
                meta_parts.push(lang.t_fmt("last_charged", &[("time", time)]));
            }
            let bars: Vec<f32> = info
                .map(|i| i.bars.iter().map(|&v| f32::from(v)).collect())
                .unwrap_or_default();
            DeviceRow {
                id: d.id.clone().into(),
                name: state.appearance.display_name(d, lang).into(),
                has_custom_name: state.appearance.custom_names.contains_key(&d.id),
                value: d.label_at(lang, low_threshold).into(),
                eta_summary: meta_parts.join(" · ").into(),
                detail: lang.message(&d.detail).into(),
                source: d.source_label(lang).into(),
                percent: d.percent.unwrap_or_default() as f32,
                has_percent: d.percent.is_some(),
                chart_bars: ModelRc::from(Rc::new(VecModel::from(bars))),
                stale: matches!(d.state, State::Stale | State::Offline),
                low: d.is_low_battery_at(low_threshold),
                muted: state.appearance.muted_devices.contains(&d.id),
                can_forget: d.state == State::Offline,
                can_hide: d.state != State::Offline,
            }
        })
        .collect();
    let editing = window.get_editing_id();
    if !editing.is_empty() && !rows.iter().any(|row| row.id == editing) {
        window.set_editing_id("".into());
    }
    window.set_show_usb_help(rows.is_empty() || has_access_issue);
    window.set_hidden_count(hidden_count as i32);
    sync_device_rows(&window.get_rows(), rows, |model| window.set_rows(model));
    let interval = lang.format_interval(state.appearance.poll_interval_secs);
    let status = if state.snapshot.warnings.is_empty() {
        lang.t_fmt("status_auto", &[("interval", interval)])
    } else {
        let translated_warnings: Vec<_> = state
            .snapshot
            .warnings
            .iter()
            .map(|w| lang.message(w))
            .collect();
        format!(
            "{} {}",
            lang.t_fmt("status_auto_short", &[("interval", interval)]),
            translated_warnings.join(" · ")
        )
    };
    window.set_status(SharedString::from(status));
}

fn sync_device_rows(
    current: &ModelRc<DeviceRow>,
    next: Vec<DeviceRow>,
    set_model: impl FnOnce(ModelRc<DeviceRow>),
) {
    let Some(model) = current.as_any().downcast_ref::<VecModel<DeviceRow>>() else {
        set_model(ModelRc::from(Rc::new(VecModel::from(next))));
        return;
    };
    let common = model.row_count().min(next.len());
    for (idx, mut item) in next.iter().take(common).cloned().enumerate() {
        if let Some(existing) = model.row_data(idx) {
            let same_bars = existing.chart_bars.row_count() == item.chart_bars.row_count()
                && (0..existing.chart_bars.row_count())
                    .all(|i| existing.chart_bars.row_data(i) == item.chart_bars.row_data(i));
            if same_bars {
                item.chart_bars = existing.chart_bars.clone();
            }
            if existing == item {
                continue;
            }
        }
        model.set_row_data(idx, item);
    }
    while model.row_count() > next.len() {
        model.remove(model.row_count() - 1);
    }
    for item in next.into_iter().skip(common) {
        model.push(item);
    }
}
