use crate::{
    Command, Event, Snapshot,
    analytics::{self, DeviceAnalytics},
    i18n::Language,
    model::State,
    theme::{ResolvedTheme, ThemePreference},
    tray_icon::{Appearance, Orientation, POLL_INTERVAL_OPTIONS, Style, THRESHOLD_OPTIONS},
};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::{cell::Cell, collections::BTreeMap, rc::Rc, sync::mpsc};

slint::slint! {
    #[edition = "1.19"]
    import { Button, CheckBox, Palette, ScrollView } from "std-widgets.slint";
    component SelectBox inherits Rectangle {
        in property <[string]> model;
        in-out property <int> current-index: 0;
        in property <bool> light-theme: false;
        in property <int> max-visible-items: 7;
        callback selected(int);
        callback popup-open-changed(bool);

        property <bool> popup-open: popup.is-open;
        changed popup-open => {
            root.popup-open-changed(self.popup-open);
        }

        property <int> visible-items: min(root.max-visible-items, root.model.length);
        property <length> item-height: 32px;
        property <length> popup-padding: 4px;
        property <length> popup-scroll-y: -max(0, root.current-index - root.visible-items + 1) * root.item-height;

        function select-index(index: int) {
            if (index >= 0 && index < root.model.length) {
                root.current-index = index;
                root.selected(index);
            }
        }

        min-height: 32px;
        horizontal-stretch: 1;
        vertical-stretch: 0;
        border-radius: 4px;
        border-width: 1px;
        border-color: box-fs.has-focus
            ? Palette.accent-background
            : touch.has-hover
                ? (root.light-theme ? #aeb9c6 : #6b7886)
                : (root.light-theme ? #cfd7e0 : #4b5764);
        background: touch.pressed
            ? (root.light-theme ? #e8edf2 : #26303b)
            : touch.has-hover
                ? (root.light-theme ? #f8fafc : #313d49)
                : (root.light-theme ? #ffffff : #2a3540);
        forward-focus: box-fs;

        box-fs := FocusScope {
            key-pressed(event) => {
                if (event.text == Key.Return || event.text == " ") {
                    popup.show();
                    return accept;
                }
                return reject;
            }
            touch := TouchArea {
                clicked => {
                    popup.show();
                }
            }
        }

        HorizontalLayout {
            padding-left: 11px;
            padding-right: 11px;
            spacing: 8px;
            Text {
                horizontal-stretch: 1;
                min-width: 0px;
                text: (root.current-index >= 0 && root.current-index < root.model.length) ? root.model[root.current-index] : "";
                color: root.light-theme ? #1b2430 : #f2f5f8;
                vertical-alignment: center;
                overflow: elide;
            }
            Text {
                width: 12px;
                horizontal-stretch: 0;
                text: "▾";
                font-size: 12px;
                color: root.light-theme ? #4a5968 : #bcc8d2;
                horizontal-alignment: center;
                vertical-alignment: center;
            }
        }

        popup := PopupWindow {
            x: 0px;
            y: -4px;
            width: root.width;
            height: max(1, root.visible-items) * root.item-height + 2 * root.popup-padding;
            close-policy: close-on-click-outside;
            forward-focus: inner-fs;

            inner-fs := FocusScope {
                key-pressed(event) => {
                    if (event.text == Key.UpArrow && root.current-index > 0) {
                        root.select-index(root.current-index - 1);
                        return accept;
                    }
                    if (event.text == Key.DownArrow && root.current-index + 1 < root.model.length) {
                        root.select-index(root.current-index + 1);
                        return accept;
                    }
                    if (event.text == Key.Return || event.text == Key.Escape) {
                        popup.close();
                        return accept;
                    }
                    return reject;
                }

                Rectangle {
                    border-radius: 7px;
                    background: root.light-theme ? #f4f6f9 : #25303b;
                    border-width: 1px;
                    border-color: root.light-theme ? #c5cfd9 : #5a6673;
                    drop-shadow-blur: 14px;
                    drop-shadow-offset-y: 6px;
                    drop-shadow-color: root.light-theme ? #00000024 : #00000055;

                    ScrollView {
                        width: 100%;
                        height: 100%;
                        content-y: root.popup-scroll-y;
                        vertical-scrollbar-policy: root.model.length > root.visible-items
                            ? ScrollBarPolicy.as-needed
                            : ScrollBarPolicy.always-off;
                        horizontal-scrollbar-policy: ScrollBarPolicy.always-off;

                        VerticalLayout {
                            alignment: start;
                            padding-top: root.popup-padding;
                            padding-bottom: root.popup-padding;
                            padding-left: root.popup-padding;
                            padding-right: root.model.length > root.visible-items ? 14px : root.popup-padding;

                            for value[index] in root.model: Rectangle {
                                height: root.item-height;
                                border-radius: 4px;
                                background: item-touch.pressed
                                    ? (root.light-theme ? #d8e2ec : #3d4e5e)
                                    : (item-touch.has-hover || index == root.current-index)
                                        ? (root.light-theme ? #e4ebf2 : #354452)
                                        : transparent;

                                if index == root.current-index: Rectangle {
                                    x: 2px;
                                    y: (parent.height - self.height) / 2;
                                    width: 3px;
                                    height: 16px;
                                    border-radius: 2px;
                                    background: Palette.accent-background;
                                }

                                HorizontalLayout {
                                    padding-left: 12px;
                                    padding-right: 10px;
                                    Text {
                                        text: value;
                                        color: root.light-theme ? #1b2430 : #f2f5f8;
                                        vertical-alignment: center;
                                        overflow: elide;
                                    }
                                }

                                item-touch := TouchArea {
                                    clicked => {
                                        root.select-index(index);
                                        popup.close();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    export struct PanelRow {
        id: string,
        name: string,
        value: string,
        eta: string,
        detail: string,
        source: string,
        muted: bool,
        can-forget: bool,
        can-hide: bool,
        low: bool,
    }
    export struct PanelStrings {
        settings: string,
        back: string,
        quit: string,
        no-devices: string,
        icon-orientation: string,
        icon-style: string,
        theme: string,
        language: string,
        alert-threshold: string,
        poll-interval: string,
        notification-sound: string,
        autostart: string,
        restore-hidden: string,
        test-notification: string,
        open-window: string,
        mute-device: string,
        unmute-device: string,
        hide-device: string,
        forget-device: string,
    }
    export component TrayPanel inherits Window {
        background: transparent;
        in property <[PanelRow]> rows;
        in property <PanelStrings> tr;
        in property <[string]> orientation-options;
        in property <[string]> style-options;
        in property <[string]> theme-options;
        in property <[string]> language-options;
        in property <[string]> threshold-options;
        in property <[string]> poll-interval-options;
        in property <length> panel-x;
        in property <length> panel-y;
        in property <length> panel-width: 288px;
        in property <length> panel-height: 440px;
        in property <int> orientation;
        in property <int> icon-style;
        in property <int> theme-index;
        in property <int> language-index;
        in property <int> threshold-index;
        in property <int> poll-interval-index;
        in property <bool> notification-sound: true;
        in property <bool> autostart: false;
        in property <int> hidden-count: 0;
        in property <bool> light-theme: false;
        in property <string> app-version;
        in-out property <bool> exit-menu: false;
        out property <length> desired-height: root.exit-menu ? 58px : root.settings ? panel-body.preferred-height : min(560px, 102px + max(1, root.rows.length) * 44px + (root.expanded-id != "" ? 132px : 0px));
        in-out property <bool> settings: false;
        in-out property <bool> dropdown-open: false;
        in-out property <string> expanded-id;
        public function apply-theme(light: bool) {
            Palette.color-scheme = light ? ColorScheme.light : ColorScheme.dark;
        }
        callback dismiss();
        callback quit();
        callback refresh();
        callback open-details();
        callback test-notification();
        callback set-language(int);
        callback set-orientation(int);
        callback set-style(int);
        callback set-theme(int);
        callback set-threshold(int);
        callback set-poll-interval(int);
        callback set-sound(bool);
        callback set-autostart(bool);
        callback toggle-mute(string);
        callback hide-device(string);
        callback restore-hidden();
        callback forget-device(string);

        property <color> surface-bg: root.light-theme ? #f4f6f9 : #202831;
        property <color> surface-border: root.light-theme ? #c5cfd9 : #5a6673;
        property <color> card-bg: root.light-theme ? #e6ecf2 : #2a3540;
        property <color> card-hover: root.light-theme ? #dae3ec : #354452;
        property <color> text-primary: root.light-theme ? #1b2430 : #f2f5f8;
        property <color> text-secondary: root.light-theme ? #4a5968 : #bcc8d2;
        property <color> text-muted: root.light-theme ? #637384 : #9fafbd;
        property <color> accent-ok: root.light-theme ? #1f7a5a : #b7d9c9;
        property <color> accent-low: root.light-theme ? #b35a12 : #f4bd5a;

        TouchArea { clicked => { root.dismiss(); } }
        Rectangle {
            x: root.panel-x;
            y: root.panel-y;
            width: root.panel-width;
            height: root.panel-height;
            background: root.surface-bg;
            border-radius: 10px;
            border-width: 1px;
            border-color: root.surface-border;
            // Consume background clicks so only clicks outside this panel dismiss it.
            TouchArea {}
            if root.exit-menu: Rectangle {
                x: 8px;
                y: 8px;
                width: parent.width - 16px;
                height: parent.height - 16px;
                border-radius: 6px;
                background: quit-target.has-hover ? root.card-hover : root.card-bg;
                Text {
                    text: root.tr.quit;
                    color: root.text-primary;
                    font-size: 14px;
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
                quit-target := TouchArea { clicked => { root.quit(); root.dismiss(); } }
            }
            panel-body := VerticalLayout {
                visible: !root.exit-menu;
                padding: 14px;
                spacing: 8px;
                if !root.exit-menu: HorizontalLayout {
                    spacing: 6px;
                    Text {
                        text: root.settings ? root.tr.settings : "Battery Life";
                        min-width: 0px;
                        horizontal-stretch: 1;
                        color: root.text-primary;
                        font-size: 15px;
                        font-weight: 600;
                        overflow: elide;
                        vertical-alignment: center;
                    }
                    if !root.settings: Button {
                        text: "↻";
                        max-width: 28px;
                        horizontal-stretch: 0;
                        clicked => { root.refresh(); }
                    }
                    Button {
                        horizontal-stretch: 0;
                        text: root.settings ? root.tr.back : root.tr.settings;
                        clicked => { root.settings = !root.settings; }
                    }
                    Button { text: "×"; max-width: 28px; horizontal-stretch: 0; clicked => { root.dismiss(); } }
                }
                if !root.exit-menu && !root.settings: ScrollView {
                    vertical-stretch: 1;
                    VerticalLayout {
                        padding-right: root.rows.length > 9 ? 12px : 0px;
                        spacing: 6px;
                        alignment: start;
                        if root.rows.length == 0: Text {
                            text: root.tr.no-devices;
                            color: root.text-secondary;
                            wrap: word-wrap;
                        }
                        for row[index] in root.rows: Rectangle {
                            height: content.preferred-height;
                            border-radius: 6px;
                            background: target.has-hover ? root.card-hover : root.card-bg;
                            target := TouchArea {
                                clicked => { root.expanded-id = root.expanded-id == row.id ? "" : row.id; }
                            }
                            VerticalLayout {
                                content := VerticalLayout {
                                    padding: 9px;
                                    spacing: 6px;
                                    HorizontalLayout {
                                        spacing: 14px;
                                        Text {
                                            text: row.name;
                                            min-width: 0px;
                                            horizontal-stretch: 1;
                                            color: root.text-primary;
                                            font-size: 14px;
                                            overflow: elide;
                                        }
                                        Text {
                                            text: row.value;
                                            horizontal-stretch: 0;
                                            color: row.low ? root.accent-low : root.accent-ok;
                                            font-size: 14px;
                                            horizontal-alignment: right;
                                        }
                                    }
                                    if root.expanded-id == row.id && row.eta != "": Text {
                                        text: row.eta;
                                        color: root.accent-ok;
                                        font-size: 12px;
                                        wrap: word-wrap;
                                    }
                                    if root.expanded-id == row.id: Text {
                                        text: row.detail;
                                        color: root.text-secondary;
                                        font-size: 12px;
                                        wrap: word-wrap;
                                    }
                                    if root.expanded-id == row.id: Text {
                                        text: row.source;
                                        color: root.text-muted;
                                        font-size: 11px;
                                        wrap: word-wrap;
                                    }
                                    if root.expanded-id == row.id: HorizontalLayout {
                                        spacing: 6px;
                                        Button {
                                            text: row.muted ? root.tr.unmute-device : root.tr.mute-device;
                                            clicked => { root.toggle-mute(row.id); }
                                        }
                                        if row.can-forget: Button {
                                            text: root.tr.forget-device;
                                            clicked => {
                                                root.expanded-id = "";
                                                root.forget-device(row.id);
                                            }
                                        }
                                        if row.can-hide: Button {
                                            text: root.tr.hide-device;
                                            clicked => {
                                                root.expanded-id = "";
                                                root.hide-device(row.id);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !root.exit-menu && root.settings: VerticalLayout {
                    spacing: 6px;
                    alignment: start;
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.icon-orientation; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.orientation-options;
                            current-index: root.orientation;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-orientation(index); }
                        }
                    }
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.icon-style; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.style-options;
                            current-index: root.icon-style;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-style(index); }
                        }
                    }
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.theme; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.theme-options;
                            current-index: root.theme-index;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-theme(index); }
                        }
                    }
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.language; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.language-options;
                            current-index: root.language-index;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-language(index); }
                        }
                    }
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.alert-threshold; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.threshold-options;
                            current-index: root.threshold-index;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-threshold(index); }
                        }
                    }
                    VerticalLayout {
                        spacing: 3px;
                        Text { text: root.tr.poll-interval; color: root.text-primary; }
                        SelectBox {
                            light-theme: root.light-theme;
                            model: root.poll-interval-options;
                            current-index: root.poll-interval-index;
                            popup-open-changed(open) => { root.dropdown-open = open; }
                            selected(index) => { root.set-poll-interval(index); }
                        }
                    }
                    CheckBox {
                        text: root.tr.notification-sound;
                        checked: root.notification-sound;
                        toggled => { root.set-sound(self.checked); }
                    }
                    CheckBox {
                        text: root.tr.autostart;
                        checked: root.autostart;
                        toggled => { root.set-autostart(self.checked); }
                    }
                    if root.hidden-count > 0: Button {
                        text: root.tr.restore-hidden;
                        clicked => { root.restore-hidden(); }
                    }
                    Button {
                        text: root.tr.test-notification;
                        clicked => { root.test-notification(); }
                    }
                    Button {
                        text: root.tr.open-window;
                        clicked => { root.open-details(); root.dismiss(); }
                    }
                }
                if !root.exit-menu: Text {
                    text: root.app-version;
                    color: root.text-muted;
                    font-size: 11px;
                    horizontal-alignment: right;
                }
            }
        }
    }
}

pub fn create(tx: mpsc::Sender<Event>, dismiss: Rc<Cell<bool>>) -> anyhow::Result<TrayPanel> {
    let panel = TrayPanel::new()?;
    panel.set_app_version(format!("v{}", env!("CARGO_PKG_VERSION")).into());
    panel.on_dismiss(move || dismiss.set(true));

    let sender = tx.clone();
    panel.on_quit(move || {
        let _ = sender.send(Event::Command(Command::Quit));
    });
    let sender = tx.clone();
    panel.on_refresh(move || {
        let _ = sender.send(Event::Command(Command::Refresh));
    });
    let sender = tx.clone();
    panel.on_open_details(move || {
        let _ = sender.send(Event::Command(Command::OpenWindow));
    });
    let sender = tx.clone();
    panel.on_test_notification(move || {
        let _ = sender.send(Event::Command(Command::TestNotification));
    });

    let sender = tx.clone();
    panel.on_set_orientation(move |index| {
        if let Some(orientation) = usize::try_from(index)
            .ok()
            .and_then(|i| Orientation::OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetOrientation(*orientation)));
        }
    });
    let sender = tx.clone();
    panel.on_set_style(move |index| {
        if let Some(style) = usize::try_from(index)
            .ok()
            .and_then(|i| Style::OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetStyle(*style)));
        }
    });
    let sender = tx.clone();
    panel.on_set_theme(move |index| {
        if let Some(theme) = usize::try_from(index)
            .ok()
            .and_then(|i| ThemePreference::OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetTheme(*theme)));
        }
    });
    let sender = tx.clone();
    panel.on_set_language(move |index| {
        if let Some(language) = usize::try_from(index)
            .ok()
            .and_then(|i| Language::OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetLanguage(*language)));
        }
    });
    let sender = tx.clone();
    panel.on_set_threshold(move |index| {
        if let Some(&threshold) = usize::try_from(index)
            .ok()
            .and_then(|i| THRESHOLD_OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetThreshold(threshold)));
        }
    });
    let sender = tx.clone();
    panel.on_set_poll_interval(move |index| {
        if let Some(&seconds) = usize::try_from(index)
            .ok()
            .and_then(|i| POLL_INTERVAL_OPTIONS.get(i))
        {
            let _ = sender.send(Event::Command(Command::SetPollInterval(seconds)));
        }
    });
    let sender = tx.clone();
    panel.on_set_sound(move |enabled| {
        let _ = sender.send(Event::Command(Command::SetSound(enabled)));
    });
    let sender = tx.clone();
    panel.on_set_autostart(move |enabled| {
        let _ = sender.send(Event::Command(Command::SetAutostart(enabled)));
    });
    let sender = tx.clone();
    panel.on_toggle_mute(move |id| {
        let _ = sender.send(Event::Command(Command::ToggleMute(id.into())));
    });
    let sender = tx.clone();
    panel.on_hide_device(move |id| {
        let _ = sender.send(Event::Command(Command::HideDevice(id.into())));
    });
    let sender = tx.clone();
    panel.on_restore_hidden(move || {
        let _ = sender.send(Event::Command(Command::RestoreHiddenDevices));
    });
    panel.on_forget_device(move |id| {
        let _ = tx.send(Event::Command(Command::ForgetDevice(id.into())));
    });
    Ok(panel)
}

fn string_model(values: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::from(Rc::new(VecModel::from(
        values
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    )))
}

pub fn update(
    panel: &TrayPanel,
    snapshot: &Snapshot,
    appearance: &Appearance,
    analytics_map: &BTreeMap<String, DeviceAnalytics>,
    theme: ResolvedTheme,
    autostart: bool,
) {
    let lang = appearance.language.resolve();
    let low_threshold = appearance.visual_low_threshold();
    let hidden_count = appearance.hidden_devices.len();
    let light = theme == ResolvedTheme::Light;
    panel.set_light_theme(light);
    panel.invoke_apply_theme(light);
    panel.set_app_version(format!("v{}", snapshot.version).into());
    panel.set_tr(PanelStrings {
        settings: lang.t("settings").into(),
        back: lang.t("back").into(),
        quit: lang.t("quit").into(),
        no_devices: lang.t("no_devices").into(),
        icon_orientation: lang.t("icon_orientation").into(),
        icon_style: lang.t("icon_style").into(),
        theme: lang.t("theme").into(),
        language: lang.t("language").into(),
        alert_threshold: lang.t("notification_threshold").into(),
        poll_interval: lang.t("poll_interval").into(),
        notification_sound: lang.t("notification_sound").into(),
        autostart: lang.t("autostart").into(),
        restore_hidden: lang
            .t_fmt("restore_hidden", &[("count", hidden_count.to_string())])
            .into(),
        test_notification: lang.t("test_notification").into(),
        open_window: lang.t("open_window").into(),
        mute_device: lang.t("mute_device").into(),
        unmute_device: lang.t("unmute_device").into(),
        hide_device: lang.t("hide_device").into(),
        forget_device: lang.t("forget_device").into(),
    });
    panel.set_orientation_options(string_model([
        lang.t("orientation_default").into(),
        lang.t("orientation_left").into(),
        lang.t("orientation_right").into(),
        lang.t("orientation_upside_down").into(),
    ]));
    panel.set_style_options(string_model([
        lang.t("style_color").into(),
        lang.t("style_monochrome").into(),
    ]));
    panel.set_theme_options(string_model([
        lang.t("theme_system").into(),
        lang.t("theme_light").into(),
        lang.t("theme_dark").into(),
    ]));
    panel.set_language_options(string_model([
        lang.t("language_system").into(),
        "English".into(),
        "Русский".into(),
    ]));
    panel.set_threshold_options(string_model(THRESHOLD_OPTIONS.iter().map(|&value| {
        if value == 0 {
            lang.t("threshold_off").to_owned()
        } else {
            format!("{value}%")
        }
    })));
    panel.set_poll_interval_options(string_model(
        POLL_INTERVAL_OPTIONS
            .iter()
            .map(|&secs| lang.format_interval(secs)),
    ));
    let rows = snapshot
        .visible_devices(appearance)
        .map(|device| {
            let eta = analytics_map
                .get(&device.id)
                .and_then(|info| info.eta_secs)
                .map(|secs| {
                    lang.t_fmt(
                        "eta_remaining",
                        &[("eta", analytics::format_eta(secs, lang))],
                    )
                })
                .unwrap_or_default();
            PanelRow {
                id: device.id.clone().into(),
                name: appearance.display_name(device, lang).into(),
                value: device.label_at(lang, low_threshold).into(),
                eta: eta.into(),
                detail: lang.message(&device.detail).into(),
                source: device.source_label(lang).into(),
                muted: appearance.muted_devices.contains(&device.id),
                can_forget: device.state == State::Offline,
                can_hide: device.state != State::Offline,
                low: device.is_low_battery_at(low_threshold),
            }
        })
        .collect::<Vec<_>>();
    let expanded = panel.get_expanded_id();
    if !expanded.is_empty() && !rows.iter().any(|row| row.id == expanded) {
        panel.set_expanded_id("".into());
    }
    sync_panel_rows(&panel.get_rows(), rows, |model| panel.set_rows(model));
    panel.set_orientation(
        Orientation::OPTIONS
            .iter()
            .position(|v| *v == appearance.orientation)
            .unwrap_or_default() as i32,
    );
    panel.set_icon_style(
        Style::OPTIONS
            .iter()
            .position(|v| *v == appearance.style)
            .unwrap_or_default() as i32,
    );
    panel.set_theme_index(
        ThemePreference::OPTIONS
            .iter()
            .position(|v| *v == appearance.theme)
            .unwrap_or_default() as i32,
    );
    panel.set_language_index(
        Language::OPTIONS
            .iter()
            .position(|v| *v == appearance.language)
            .unwrap_or_default() as i32,
    );
    panel.set_threshold_index(
        THRESHOLD_OPTIONS
            .iter()
            .position(|v| *v == appearance.notification_threshold)
            .unwrap_or(4) as i32,
    );
    panel.set_poll_interval_index(
        POLL_INTERVAL_OPTIONS
            .iter()
            .position(|v| *v == appearance.poll_interval_secs)
            .unwrap_or(1) as i32,
    );
    panel.set_notification_sound(appearance.notification_sound);
    panel.set_autostart(autostart);
    panel.set_hidden_count(hidden_count as i32);
}

fn sync_panel_rows(
    current: &ModelRc<PanelRow>,
    next: Vec<PanelRow>,
    set_model: impl FnOnce(ModelRc<PanelRow>),
) {
    let Some(model) = current.as_any().downcast_ref::<VecModel<PanelRow>>() else {
        set_model(ModelRc::from(Rc::new(VecModel::from(next))));
        return;
    };
    let common = model.row_count().min(next.len());
    for (idx, item) in next.iter().take(common).enumerate() {
        if model.row_data(idx).as_ref() != Some(item) {
            model.set_row_data(idx, item.clone());
        }
    }
    while model.row_count() > next.len() {
        model.remove(model.row_count() - 1);
    }
    for item in next.into_iter().skip(common) {
        model.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{
        ComponentHandle, LogicalPosition, PhysicalSize,
        platform::{
            Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        },
    };

    struct TestPlatform(Rc<MinimalSoftwareWindow>);
    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn panel_keeps_details_and_settings_inside_one_surface() {
        let surface = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(TestPlatform(surface.clone()))).unwrap();
        surface.set_size(PhysicalSize::new(800, 700));
        let (sender, commands) = mpsc::channel();
        let dismiss = Rc::new(Cell::new(false));
        let panel = create(sender, dismiss.clone()).unwrap();
        panel.set_panel_x(20.0);
        panel.set_panel_y(20.0);
        panel.set_panel_width(288.0);
        panel.set_panel_height(480.0);
        let mut device = crate::model::Device::new("probe", "ZAOPIN Z2 Max", "");
        device.reading(Some(45), None, Some(false), true, "USB HID · Compx");
        let snapshot = Snapshot {
            version: "test",
            checked_at: 0,
            devices: vec![device],
            warnings: vec![],
        };
        let russian = Appearance {
            language: Language::Russian,
            ..Appearance::default()
        };
        let mut analytics_map = BTreeMap::new();
        analytics_map.insert(
            "probe".into(),
            DeviceAnalytics {
                eta_secs: Some(14 * 3600),
                last_charged_at: None,
                bars: vec![60, 45],
            },
        );
        update(
            &panel,
            &snapshot,
            &russian,
            &analytics_map,
            ResolvedTheme::Dark,
            false,
        );
        panel.show().unwrap();
        let mut pixels = vec![PremultipliedRgbaColor::default(); 800 * 700];
        let mut render = || {
            slint::platform::update_timers_and_animations();
            surface.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 800);
            });
        };
        render();
        let click = |x, y| {
            let position = LogicalPosition::new(x, y);
            surface.dispatch_event(WindowEvent::PointerMoved { position });
            surface.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            surface.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
        };
        click(100.0, 100.0);
        assert_eq!(panel.get_expanded_id(), "probe");
        render();
        click(230.0, 50.0);
        assert!(panel.get_settings());
        render();
        panel.invoke_test_notification();
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::TestNotification))
        ));
        assert!(!dismiss.get());
        assert!(panel.get_settings());
        panel.invoke_set_orientation(1);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetOrientation(Orientation::Left)))
        ));
        panel.invoke_set_style(0);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetStyle(Style::Color)))
        ));
        panel.invoke_set_theme(1);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetTheme(ThemePreference::Light)))
        ));
        panel.invoke_set_language(1);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetLanguage(Language::English)))
        ));
        panel.invoke_set_threshold(3);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetThreshold(20)))
        ));
        panel.invoke_set_poll_interval(2);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetPollInterval(60)))
        ));
        panel.invoke_set_sound(false);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetSound(false)))
        ));
        panel.invoke_set_autostart(true);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetAutostart(true)))
        ));
        panel.invoke_refresh();
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::Refresh))
        ));
        panel.invoke_toggle_mute("probe".into());
        assert!(
            matches!(commands.try_recv(), Ok(Event::Command(Command::ToggleMute(ref id))) if id == "probe")
        );
        panel.invoke_hide_device("probe".into());
        assert!(
            matches!(commands.try_recv(), Ok(Event::Command(Command::HideDevice(ref id))) if id == "probe")
        );
        panel.invoke_restore_hidden();
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::RestoreHiddenDevices))
        ));
        panel.invoke_forget_device("probe".into());
        assert!(
            matches!(commands.try_recv(), Ok(Event::Command(Command::ForgetDevice(ref id))) if id == "probe")
        );

        let english = Appearance {
            language: Language::English,
            ..Appearance::default()
        };
        update(
            &panel,
            &snapshot,
            &english,
            &analytics_map,
            ResolvedTheme::Light,
            true,
        );
        assert!(panel.get_light_theme());
        assert_eq!(panel.get_tr().settings, "Settings");
        assert_eq!(panel.get_app_version(), "vtest");

        // Hiding the expanded device removes it from rows and clears expanded_id.
        panel.set_expanded_id("probe".into());
        let mut hidden = english.clone();
        hidden.hidden_devices.insert("probe".into());
        update(
            &panel,
            &snapshot,
            &hidden,
            &analytics_map,
            ResolvedTheme::Light,
            true,
        );
        assert_eq!(panel.get_expanded_id(), "");
        assert_eq!(panel.get_hidden_count(), 1);
        render();
        let settings_height_with_hidden = panel.get_desired_height();
        update(
            &panel,
            &snapshot,
            &english,
            &analytics_map,
            ResolvedTheme::Light,
            true,
        );
        assert_eq!(panel.get_hidden_count(), 0);
        render();
        let settings_height_base = panel.get_desired_height();
        assert!(
            settings_height_with_hidden > settings_height_base,
            "with_hidden={settings_height_with_hidden}, base={settings_height_base}"
        );
        assert!(settings_height_base > 500.0, "base={settings_height_base}");
        panel.set_panel_height(settings_height_base);
        render();

        // Clicking the alert-threshold dropdown opens all 7 items; Escape closes only the dropdown.
        let threshold_box_x = 140.0;
        let threshold_box_y = 335.0;
        assert!(!panel.get_dropdown_open());
        click(threshold_box_x, threshold_box_y);
        render();
        assert!(panel.get_dropdown_open());
        surface.dispatch_event(WindowEvent::KeyPressed {
            text: slint::platform::Key::Escape.into(),
        });
        render();
        assert!(!panel.get_dropdown_open());
        assert!(!dismiss.get());

        // Re-open and click the 7th row (index 6 = 40%) inside the open popup.
        click(threshold_box_x, threshold_box_y);
        render();
        assert!(panel.get_dropdown_open());
        click(
            threshold_box_x,
            threshold_box_y - 16.0 + 4.0 + 6.0 * 32.0 + 16.0,
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetThreshold(40)))
        ));
        render();
        assert!(!panel.get_dropdown_open());
        // Mouse wheel over the closed dropdown must not change its value.
        for delta_y in [40.0_f32, -40.0_f32] {
            let position = LogicalPosition::new(threshold_box_x, threshold_box_y);
            surface.dispatch_event(WindowEvent::PointerMoved { position });
            surface.dispatch_event(WindowEvent::PointerScrolled {
                position,
                delta_x: 0.0,
                delta_y,
            });
        }
        render();
        assert!(commands.try_recv().is_err());

        // When a dropdown has more items than max-visible-items, wheel scrolling moves the open popup list.
        panel.set_threshold_options(string_model((0..9).map(|i| format!("opt-{i}"))));
        panel.set_threshold_index(0);
        render();
        click(threshold_box_x, threshold_box_y);
        render();
        let popup_pos = LogicalPosition::new(threshold_box_x, threshold_box_y + 40.0);
        surface.dispatch_event(WindowEvent::PointerMoved {
            position: popup_pos,
        });
        surface.dispatch_event(WindowEvent::PointerScrolled {
            position: popup_pos,
            delta_x: 0.0,
            delta_y: -64.0,
        });
        render();
        // After scrolling down 64px (2 rows), the 5th visible slot (row 4) maps to index 6 (40%).
        click(
            threshold_box_x,
            threshold_box_y - 16.0 + 4.0 + 4.0 * 32.0 + 16.0,
        );
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::SetThreshold(40)))
        ));
        render();

        click(500.0, 100.0);
        assert!(dismiss.take());
        panel.set_exit_menu(true);
        panel.set_panel_width(144.0);
        panel.set_panel_height(58.0);
        assert_eq!(panel.get_desired_height(), 58.0);
        render();
        click(80.0, 48.0);
        assert!(matches!(
            commands.try_recv(),
            Ok(Event::Command(Command::Quit))
        ));
        assert!(dismiss.take());
    }

    #[test]
    fn scanline_render_matches_full_buffer_for_pages_themes_and_scales() {
        let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(TestPlatform(surface.clone()))).unwrap();
        let (sender, _) = mpsc::channel();
        let dismiss = Rc::new(Cell::new(false));
        let panel = create(sender, dismiss).unwrap();
        let mut device = crate::model::Device::new("probe", "ZAOPIN Z2 Max", "");
        device.reading(Some(45), None, Some(false), true, "USB HID · Compx");
        let snapshot = Snapshot {
            version: "test",
            checked_at: 0,
            devices: vec![device],
            warnings: vec![],
        };
        panel.show().unwrap();
        for theme in [ResolvedTheme::Dark, ResolvedTheme::Light] {
            for language in [Language::Russian, Language::English] {
                let appearance = Appearance {
                    language,
                    ..Appearance::default()
                };
                update(
                    &panel,
                    &snapshot,
                    &appearance,
                    &BTreeMap::new(),
                    theme,
                    false,
                );
                for scale in [1.0_f32, 1.25, 2.0] {
                    surface.dispatch_event(WindowEvent::ScaleFactorChanged {
                        scale_factor: scale,
                    });
                    for page in ["devices", "expanded", "settings", "quit"] {
                        panel.set_settings(page == "settings");
                        panel.set_exit_menu(page == "quit");
                        panel.set_expanded_id(if page == "expanded" {
                            "probe".into()
                        } else {
                            "".into()
                        });
                        let width = if page == "quit" { 144.0 } else { 288.0 };
                        let height = panel.get_desired_height();
                        panel.set_panel_width(width);
                        panel.set_panel_height(height);
                        let (w, h) = (
                            (width * scale).round() as usize,
                            (height * scale).round() as usize,
                        );
                        surface.set_size(PhysicalSize::new(w as u32, h as u32));
                        panel.window().request_redraw();
                        slint::platform::update_timers_and_animations();
                        assert!(surface.draw_if_needed(|renderer| {
                            let mut full = vec![PremultipliedRgbaColor::default(); w * h];
                            renderer.render(&mut full, w);
                            let mut streamed = vec![0; w * h * 4];
                            crate::panel::render_argb(renderer, &mut streamed, w);
                            for (index, (pixel, actual)) in
                                full.iter().zip(streamed.as_chunks::<4>().0).enumerate()
                            {
                                assert_eq!(
                                    &[pixel.blue, pixel.green, pixel.red, pixel.alpha],
                                    actual,
                                    "page={page}, scale={scale}, theme={theme:?}, pixel={index}"
                                );
                            }
                        }));
                    }
                }
            }
        }
    }
}
