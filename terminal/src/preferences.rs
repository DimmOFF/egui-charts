//! The application settings window: the General and Tabs panes of TradingView's settings.

use super::Terminal;
use super::layout::Region;
use egui::{Align2, FontId, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use egui_charts::localization as l10n;
use egui_charts::services::{DataProviders, TabTitlePart, default_tab_title};
use egui_charts::theme::{Theme, ThemeExt};
use egui_charts::ui_kit::checkbox::checkbox;
use egui_charts::ui_kit::dialog::{DialogFooter, DialogFrame, dialog_header};
use egui_charts::ui_kit::modal::Modal;
use egui_charts::ui_kit::sidebar_layout::{SidebarLayout, SidebarTab};

/// The pane of the window on show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    General,
    Tabs,
    DataProviders,
}

/// The parts of a tab title in the order a document that lacks them gets them.
const PARTS: [TabTitlePart; 5] = [
    TabTitlePart::Ticker,
    TabTitlePart::ChangeIcon,
    TabTitlePart::LastPrice,
    TabTitlePart::ChangePercent,
    TabTitlePart::LayoutName,
];

/// The data providers the settings gate, as their switches and the symbol search name them.
/// The first four keep the positions the catalogues already use.
pub const DATA_PROVIDERS: [&str; 9] = [
    "Deriv",
    "Binance",
    "MT5 Bridge",
    "Capital.com",
    "OANDA",
    "Bybit",
    "OKX",
    "Alpaca",
    "FXCM",
];

pub(super) struct State {
    pub(super) open: bool,
    pane: Pane,
    /// Every part of the tab title, in title order, with whether the title shows it.
    title: Vec<(TabTitlePart, bool)>,
    /// Whether the tabs open at exit come back on start.
    auto_restore: bool,
    /// The quote providers the user left on, staged until Ok.
    providers: DataProviders,
    /// Whether 2h, 4h and 7h bars align to New York session hours, staged until Ok.
    align_intraday: bool,
    /// Whether the Capital.com login dialog is open.
    capital_dialog: bool,
    /// The login the dialog is entering.
    capital_login: super::CapitalLogin,
    /// Why the last login attempt failed, or that it is running.
    capital_status: Option<String>,
    /// Whether the Capital.com login succeeded.
    capital_connected: bool,
    /// The login result the connector is still validating.
    capital_pending: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            pane: Pane::default(),
            title: default_tab_title()
                .into_iter()
                .map(|part| (part, true))
                .collect(),
            auto_restore: true,
            providers: DataProviders::default(),
            align_intraday: false,
            capital_dialog: false,
            capital_login: Default::default(),
            capital_status: None,
            capital_connected: false,
            capital_pending: None,
        }
    }
}

impl Terminal {
    /// Opens the application settings at their first pane, staging the current choices.
    pub(super) fn preferences_open(&mut self) {
        self.preferences.open = true;
        self.preferences.pane = Pane::General;
        self.preferences.auto_restore = self.layouts.auto_restore;
        self.preferences.providers = self.data_providers.clone();
        self.preferences.align_intraday = self.align_intraday;
        self.preferences.capital_connected = self
            .services
            .capital_connect
            .as_ref()
            .is_some_and(|service| service.connected());
        let title = &mut self.preferences.title;
        title.clear();
        for part in &self.layouts.title_parts {
            if !title.iter().any(|(seen, _)| seen == part) {
                title.push((*part, true));
            }
        }
        for part in &self.layouts.title_hidden {
            if !title.iter().any(|(seen, _)| seen == part) {
                title.push((*part, false));
            }
        }
        // A part the title does not mention at all is offered hidden.
        for part in PARTS {
            if !title.iter().any(|(seen, _)| *seen == part) {
                title.push((part, false));
            }
        }
    }

    /// Opens the application settings on the Tabs pane, where the tab title is set up.
    pub(super) fn preferences_open_tabs(&mut self) {
        self.preferences_open();
        self.preferences.pane = Pane::Tabs;
    }

    pub(super) fn preferences_show(&mut self, ui: &mut Ui, region: Region) {
        if region != Region::Windows || !self.preferences.open {
            return;
        }
        let ctx = ui.ctx().clone();
        // The login dialog floats above the settings modal. Drawing it first lets its keys win,
        // so Escape and Enter close or confirm it instead of the settings behind it.
        let mut capital_layer = None;
        if self.preferences.capital_dialog {
            capital_layer = self.capital_dialog_show(&ctx);
        }
        let mut open = self.preferences.open;
        let mut pane = self.preferences.pane;
        let mut reset = false;
        let mut apply = false;
        Modal::new("app_settings", "App Settings")
            .width(720.0)
            .height(480.0)
            .dim_background(false)
            .show(&ctx, &mut open, |ui| {
                let height = (ui.available_height() - 68.0).max(0.0);
                ui.allocate_ui(Vec2::new(ui.available_width(), height), |ui| {
                    let sidebar = 160.0_f32.min(ui.available_width() * 0.4);
                    let shown = pane;
                    SidebarLayout::new(sidebar).show(
                        ui,
                        |ui| {
                            for (candidate, label) in [
                                (Pane::General, "General"),
                                (Pane::Tabs, "Tabs"),
                                (Pane::DataProviders, "Data Providers"),
                            ] {
                                if SidebarTab::new(label, shown == candidate).show(ui) {
                                    pane = candidate;
                                }
                            }
                        },
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("app_settings_content")
                                .auto_shrink([false, false])
                                .show(ui, |ui| match shown {
                                    Pane::General => self.preferences_general(ui),
                                    Pane::Tabs => self.preferences_tabs(ui),
                                    Pane::DataProviders => self.preferences_providers(ui),
                                });
                        },
                    );
                });
                let (ok, _) = DialogFooter::new("Ok").show_with_left(ui, |ui| {
                    if ui
                        .button(l10n::text(ui.ctx(), "Reset to default"))
                        .clicked()
                    {
                        reset = true;
                    }
                });
                apply = ok;
            });
        self.preferences.open = open && !apply;
        self.preferences.pane = pane;
        // A click on the settings raises their modal above the login dialog, so put the dialog
        // back on top to keep its buttons reachable.
        if let Some(layer) = capital_layer {
            if self.preferences.capital_dialog {
                ctx.move_to_top(layer);
            }
        }
        if reset {
            self.theme_choice = None;
            self.update_theme(&ctx);
            self.preferences.auto_restore = true;
            self.preferences.providers = DataProviders::default();
            self.preferences.align_intraday = false;
            let defaults = default_tab_title();
            let title = &mut self.preferences.title;
            title.clear();
            for part in PARTS {
                title.push((part, defaults.contains(&part)));
            }
        }
        if apply {
            self.apply_preferences();
        }
        if !self.preferences.open {
            self.preferences.capital_dialog = false;
        }
    }

    /// Takes the Capital.com login result once the connector finished validating it.
    pub(super) fn preferences_poll(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.preferences.capital_pending.as_ref() else {
            return;
        };
        match pending.try_recv() {
            Ok(Ok(())) => {
                self.preferences.capital_pending = None;
                self.preferences.capital_connected = true;
                self.preferences.capital_status = None;
                self.preferences.capital_dialog = false;
                self.preferences.providers.capital = true;
                ctx.request_repaint();
            }
            Ok(Err(error)) => {
                self.preferences.capital_pending = None;
                self.preferences.capital_status = Some(error);
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.preferences.capital_pending = None;
                self.preferences.capital_status =
                    Some("The connection attempt stopped".to_owned());
                ctx.request_repaint();
            }
        }
    }

    /// Validates the entered login off the UI thread, so a slow reply does not freeze a frame.
    fn start_capital_connect(&mut self, ctx: &egui::Context) {
        let Some(service) = self.services.capital_connect.clone() else {
            return;
        };
        let login = self.preferences.capital_login.clone();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(service.connect(login));
        });
        self.preferences.capital_pending = Some(receive);
        self.preferences.capital_status = Some("Connecting…".to_owned());
        ctx.request_repaint();
    }

    /// The Capital.com login dialog, floating above the settings so it can be closed without
    /// closing them and blocks nothing else.
    fn capital_dialog_show(&mut self, ctx: &egui::Context) -> Option<egui::LayerId> {
        let theme = ctx.active_theme().clone();
        let busy = self.preferences.capital_pending.is_some();
        let mut connect = false;
        let mut cancel = false;
        let layer = DialogFrame::with_width("capital_connect", 420.0)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                cancel = dialog_header(ui, "Capital.com");
                ui.label(
                    RichText::new(l10n::text(
                        ui.ctx(),
                        "Enter the API key and the account login from Capital.com. The password \
                         is the one set for the API key, not the account password. The login is \
                         saved to config/capital.json.",
                    ))
                    .size(theme.text.small)
                    .color(theme.ui.text_muted),
                );
                ui.add_space(theme.spacing.md);
                egui::Grid::new("capital_login")
                    .num_columns(2)
                    .spacing([theme.spacing.md, theme.spacing.sm])
                    .show(ui, |ui| {
                        let login = &mut self.preferences.capital_login;
                        for (label, value, password) in [
                            ("API key", &mut login.api_key, false),
                            ("Email", &mut login.identifier, false),
                            ("API key password", &mut login.password, true),
                        ] {
                            ui.label(
                                RichText::new(l10n::text(ui.ctx(), label))
                                    .size(theme.text.body)
                                    .color(theme.ui.text),
                            );
                            ui.add(
                                egui::TextEdit::singleline(value)
                                    .password(password)
                                    .desired_width(240.0),
                            );
                            ui.end_row();
                        }
                    });
                if let Some(status) = &self.preferences.capital_status {
                    ui.add_space(theme.spacing.sm);
                    ui.label(
                        RichText::new(l10n::text(ui.ctx(), status))
                            .size(theme.text.small)
                            .color(theme.ui.text_muted),
                    );
                }
                let (ok, no) = DialogFooter::new("Connect")
                    .secondary("Cancel")
                    .primary_enabled(!busy)
                    .show(ui);
                connect = ok;
                cancel |= no;
            });
        if cancel {
            self.preferences.capital_dialog = false;
            // Cancelling without a login leaves the provider off, as enabling it needs one.
            if !self.preferences.capital_connected {
                self.preferences.providers.capital = false;
            }
        }
        if connect {
            self.start_capital_connect(ctx);
        }
        layer
    }

    /// Writes the staged choices into the terminal, which the settings keep.
    fn apply_preferences(&mut self) {
        let title = &self.preferences.title;
        self.layouts.title_parts = title
            .iter()
            .filter(|(_, shown)| *shown)
            .map(|(part, _)| *part)
            .collect();
        self.layouts.title_hidden = title
            .iter()
            .filter(|(_, shown)| !*shown)
            .map(|(part, _)| *part)
            .collect();
        self.layouts.auto_restore = self.preferences.auto_restore;
        self.data_providers = self.preferences.providers.clone();
        self.align_intraday = self.preferences.align_intraday;
    }

    fn preferences_general(&mut self, ui: &mut Ui) {
        let theme = ui.active_theme().clone();
        ui.label(
            RichText::new(l10n::text(ui.ctx(), "Theme"))
                .size(theme.text.heading)
                .color(theme.ui.text),
        );
        ui.add_space(theme.spacing.md);
        let (dark, light) = (Theme::dark(), Theme::light());
        let mut choice = self.theme_choice;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme.spacing.lg;
            if theme_card(ui, "System", choice.is_none(), &[&dark, &light]).clicked() {
                choice = None;
            }
            if theme_card(ui, "Dark", choice == Some(true), &[&dark]).clicked() {
                choice = Some(true);
            }
            if theme_card(ui, "Light", choice == Some(false), &[&light]).clicked() {
                choice = Some(false);
            }
        });
        if choice != self.theme_choice {
            self.theme_choice = choice;
            self.update_theme(ui.ctx());
        }
        ui.add_space(theme.spacing.xl);
        checkbox(
            ui,
            &mut self.preferences.align_intraday,
            l10n::text(ui.ctx(), "Align 2h, 4h and 7h bars to New York hours"),
        );
        ui.label(
            RichText::new(l10n::text(
                ui.ctx(),
                "Starts 2h bars on even hours, 4h bars at 02:00 and 7h bars at 01:00 New York time.",
            ))
            .size(theme.text.small)
            .color(theme.ui.text_muted),
        );
    }

    fn preferences_providers(&mut self, ui: &mut Ui) {
        let theme = ui.active_theme().clone();
        ui.label(
            RichText::new(l10n::text(ui.ctx(), "Data Providers"))
                .size(theme.text.heading)
                .color(theme.ui.text),
        );
        ui.add_space(theme.spacing.md);
        ui.label(
            RichText::new(l10n::text(
                ui.ctx(),
                "Turn off a provider to stop using its market data.",
            ))
            .size(theme.text.small)
            .color(theme.ui.text_muted),
        );
        ui.add_space(theme.spacing.lg);
        let connectable = self.services.capital_connect.is_some();
        let connected = self.preferences.capital_connected;
        let mut providers = self.preferences.providers.clone();
        let capital_before = providers.capital;
        let mut open_form = false;

        provider_group(ui, &theme, "Crypto");
        checkbox(ui, &mut providers.binance, DATA_PROVIDERS[1]);
        ui.add_space(theme.spacing.sm);
        checkbox(ui, &mut providers.bybit, DATA_PROVIDERS[5]);
        ui.add_space(theme.spacing.sm);
        checkbox(ui, &mut providers.okx, DATA_PROVIDERS[6]);

        provider_group(ui, &theme, "Local (MT5)");
        checkbox(ui, &mut providers.mt5, DATA_PROVIDERS[2]);
        ui.add_space(theme.spacing.sm);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(l10n::text(ui.ctx(), "Server time"))
                    .size(theme.text.body)
                    .color(theme.ui.text),
            );
            let mut choice = providers.mt5_utc_offset_minutes;
            egui::ComboBox::from_id_salt("mt5_server_time")
                .selected_text(utc_offset_label(choice))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, None, "Auto");
                    for hours in -12..=14 {
                        let minutes = hours * 60;
                        ui.selectable_value(
                            &mut choice,
                            Some(minutes),
                            utc_offset_label(Some(minutes)),
                        );
                    }
                });
            providers.mt5_utc_offset_minutes = choice;
        });
        ui.label(
            RichText::new(l10n::text(
                ui.ctx(),
                "Used until live quotes measure the broker's clock.",
            ))
            .size(theme.text.small)
            .color(theme.ui.text_muted),
        );

        provider_group(ui, &theme, "Brokers");
        checkbox(ui, &mut providers.deriv, DATA_PROVIDERS[0]);
        ui.add_space(theme.spacing.sm);
        ui.horizontal(|ui| {
            checkbox(ui, &mut providers.capital, DATA_PROVIDERS[3]);
            if connectable {
                if connected {
                    ui.label(
                        RichText::new(l10n::text(ui.ctx(), "Connected"))
                            .size(theme.text.body)
                            .color(theme.ui.accent),
                    );
                } else if ui.button(l10n::text(ui.ctx(), "Connect")).clicked() {
                    open_form = true;
                }
            }
        });
        // Turning the provider on without a saved login asks for one; with a saved login it just
        // starts using it.
        if !capital_before && providers.capital && !connected {
            open_form = true;
        }
        if !providers.capital {
            self.preferences.capital_dialog = false;
        }
        ui.add_space(theme.spacing.sm);
        checkbox(ui, &mut providers.oanda, DATA_PROVIDERS[4]);
        ui.add_space(theme.spacing.sm);
        checkbox(ui, &mut providers.alpaca, DATA_PROVIDERS[7]);
        ui.add_space(theme.spacing.sm);
        checkbox(ui, &mut providers.fxcm, DATA_PROVIDERS[8]);
        ui.add_space(theme.spacing.sm);
        ui.label(
            RichText::new(l10n::text(
                ui.ctx(),
                "OANDA, Alpaca and FXCM read their login from config/ or the environment.",
            ))
            .size(theme.text.small)
            .color(theme.ui.text_muted),
        );
        self.preferences.providers = providers;
        if open_form {
            self.preferences.capital_dialog = true;
            self.preferences.capital_status = None;
        }
    }

    fn preferences_tabs(&mut self, ui: &mut Ui) {
        let theme = ui.active_theme().clone();
        ui.label(
            RichText::new(l10n::text(ui.ctx(), "Tabs"))
                .size(theme.text.heading)
                .color(theme.ui.text),
        );
        ui.add_space(theme.spacing.md);
        checkbox(
            ui,
            &mut self.preferences.auto_restore,
            l10n::text(ui.ctx(), "Restore tabs on start"),
        );
        ui.add_space(theme.spacing.xl);
        ui.label(
            RichText::new(l10n::text(ui.ctx(), "Tab title"))
                .size(theme.text.title)
                .color(theme.ui.text),
        );
        ui.label(
            RichText::new(l10n::text(ui.ctx(), "Drag a part to reorder it"))
                .size(theme.text.small)
                .color(theme.ui.text_muted),
        );
        ui.add_space(theme.spacing.sm);
        let mut from = None;
        let mut to = None;
        let title = &mut self.preferences.title;
        for index in 0..title.len() {
            let handle_id = ui.scope_id().with(("tab_title_handle", index));
            let (part, shown) = &mut title[index];
            let row = ui.horizontal(|ui| {
                ui.set_width(ui.available_width());
                checkbox(ui, shown, l10n::text(ui.ctx(), part_label(*part)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Only the dots drag the part, so the checkbox keeps its clicks.
                    ui.dnd_drag_source(handle_id, index, |ui| {
                        ui.label(RichText::new("⠿").color(theme.ui.text_muted))
                    })
                    .response
                    .on_hover_text(l10n::text(ui.ctx(), "Drag to reorder"));
                })
            });
            let rect = row.response.rect;
            if row.response.dnd_hover_payload::<usize>().is_some() {
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    Stroke::new(2.0, theme.ui.accent),
                );
            }
            if let Some(payload) = row.response.dnd_release_payload::<usize>() {
                from = Some(*payload);
                to = Some(index);
            }
        }
        if let (Some(from), Some(to)) = (from, to)
            && from != to
        {
            let part = title.remove(from);
            title.insert(to, part);
        }
    }
}

/// The label of a part of a tab title.
fn part_label(part: TabTitlePart) -> &'static str {
    match part {
        TabTitlePart::Ticker => "Ticker",
        TabTitlePart::ChangeIcon => "Change icon",
        TabTitlePart::LastPrice => "Last price",
        TabTitlePart::ChangePercent => "Change %",
        TabTitlePart::LayoutName => "Layout name",
        _ => "Unknown",
    }
}

/// A heading over a group of provider switches.
fn provider_group(ui: &mut Ui, theme: &Theme, label: &str) {
    ui.add_space(theme.spacing.md);
    ui.label(
        RichText::new(l10n::text(ui.ctx(), label))
            .size(theme.text.title)
            .color(theme.ui.text),
    );
    ui.add_space(theme.spacing.sm);
}

/// An MT5 clock offset in minutes as a UTC label, or `Auto` when it is measured.
fn utc_offset_label(offset: Option<i32>) -> String {
    match offset {
        None => "Auto".to_owned(),
        Some(0) => "UTC".to_owned(),
        Some(minutes) => format!("UTC{:+}", minutes / 60),
    }
}

/// A theme card: a preview of the chart surface with its name under it, framed in accent when
/// chosen. Each preview fills a column, so System shows both appearances.
fn theme_card(ui: &mut Ui, label: &str, selected: bool, previews: &[&Theme]) -> Response {
    let theme = ui.active_theme().clone();
    let size = Vec2::new(112.0, 76.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let preview = egui::Rect::from_min_size(rect.min, Vec2::new(size.x, size.y - 20.0));
    let painter = ui.painter();
    let radius = theme.radius.sm as u8;
    let column_width = preview.width() / previews.len().max(1) as f32;
    for (index, shelf) in previews.iter().enumerate() {
        let column = egui::Rect::from_min_size(
            egui::pos2(preview.left() + column_width * index as f32, preview.top()),
            Vec2::new(column_width, preview.height()),
        );
        let mut corners = egui::CornerRadius::ZERO;
        if index == 0 {
            corners.nw = radius;
            corners.sw = radius;
        }
        if index + 1 == previews.len() {
            corners.ne = radius;
            corners.se = radius;
        }
        painter.rect_filled(column, corners, shelf.chart.bg);
        for step in 0..3 {
            let x = column.left() + column.width() * (0.28 + 0.22 * step as f32);
            let color = if step == 1 {
                shelf.chart.candle_down
            } else {
                shelf.chart.candle_up
            };
            painter.line_segment(
                [
                    egui::pos2(x, column.top() + column.height() * 0.2),
                    egui::pos2(x, column.top() + column.height() * 0.8),
                ],
                Stroke::new(1.0, color),
            );
            painter.rect_filled(
                egui::Rect::from_center_size(
                    egui::pos2(x, column.center().y),
                    Vec2::new(column.width() * 0.16, column.height() * 0.26),
                ),
                1.0,
                color,
            );
        }
    }
    let border = if selected || response.has_focus() {
        Stroke::new(2.0, theme.ui.accent)
    } else if response.hovered() {
        Stroke::new(1.0, theme.ui.text_muted)
    } else {
        Stroke::new(1.0, theme.ui.border)
    };
    painter.rect_stroke(preview, theme.radius.sm, border, StrokeKind::Inside);
    painter.text(
        rect.center_bottom(),
        Align2::CENTER_BOTTOM,
        l10n::text(ui.ctx(), label),
        FontId::proportional(theme.text.body),
        if selected {
            theme.ui.text
        } else {
            theme.ui.text_secondary
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, label)
    });
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{SIZE, TestFeed, click, frame};
    use std::sync::Arc;

    #[test]
    fn the_tabs_pane_keeps_the_order_and_visibility_of_title_parts() {
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        terminal.layouts.title_parts = vec![TabTitlePart::LastPrice, TabTitlePart::Ticker];
        terminal.layouts.title_hidden = vec![TabTitlePart::LayoutName];
        terminal.layouts.auto_restore = false;
        terminal.preferences_open();
        assert_eq!(
            terminal.preferences.title,
            [
                (TabTitlePart::LastPrice, true),
                (TabTitlePart::Ticker, true),
                (TabTitlePart::LayoutName, false),
                (TabTitlePart::ChangeIcon, false),
                (TabTitlePart::ChangePercent, false),
            ],
            "the pane stages the order and hides the parts the title leaves out"
        );
        terminal.preferences.title = vec![
            (TabTitlePart::Ticker, true),
            (TabTitlePart::LayoutName, true),
            (TabTitlePart::LastPrice, false),
        ];
        terminal.preferences.auto_restore = true;
        terminal.apply_preferences();
        assert_eq!(
            terminal.layouts.title_parts,
            [TabTitlePart::Ticker, TabTitlePart::LayoutName]
        );
        assert_eq!(terminal.layouts.title_hidden, [TabTitlePart::LastPrice]);
        assert!(terminal.layouts.auto_restore);
    }

    #[test]
    fn the_general_pane_stages_the_intraday_alignment_until_ok() {
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        frame(&mut terminal, SIZE, vec![]);
        terminal.preferences_open();
        assert!(!terminal.preferences.align_intraday);
        terminal.preferences.align_intraday = true;
        assert!(!terminal.align_intraday, "staged until Ok");
        terminal.apply_preferences();
        assert!(terminal.align_intraday);
        assert!(terminal.user_settings().align_intraday);
    }

    struct TestConnect(Result<(), String>);

    impl crate::CapitalConnect for TestConnect {
        fn connect(&self, _login: crate::CapitalLogin) -> Result<(), String> {
            self.0.clone()
        }
    }

    fn wait_for_connect(terminal: &mut Terminal) {
        let ctx = egui::Context::default();
        for _ in 0..200 {
            terminal.preferences_poll(&ctx);
            if terminal.preferences.capital_pending.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the connector did not answer");
    }

    #[test]
    fn a_capital_login_replaces_the_connect_button_with_connected() {
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        terminal.services.capital_connect = Some(Arc::new(TestConnect(Ok(()))));
        terminal.preferences.capital_dialog = true;
        terminal.preferences.capital_login = crate::CapitalLogin {
            api_key: "key".into(),
            identifier: "email".into(),
            password: "secret".into(),
        };
        terminal.start_capital_connect(&egui::Context::default());
        assert!(terminal.preferences.capital_status.is_some());
        wait_for_connect(&mut terminal);
        assert!(terminal.preferences.capital_connected);
        assert!(!terminal.preferences.capital_dialog, "the dialog closes on success");
        assert!(terminal.preferences.capital_status.is_none());
        assert!(
            terminal.preferences.providers.capital,
            "a successful login turns the provider on"
        );
    }

    #[test]
    fn a_saved_capital_login_opens_the_settings_as_connected() {
        struct Saved;
        impl crate::CapitalConnect for Saved {
            fn connect(&self, _login: crate::CapitalLogin) -> Result<(), String> {
                Ok(())
            }
            fn connected(&self) -> bool {
                true
            }
        }
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        terminal.services.capital_connect = Some(Arc::new(Saved));
        terminal.preferences_open();
        assert!(terminal.preferences.capital_connected);
    }

    #[test]
    fn enabling_capital_asks_for_a_login_in_a_dialog_that_leaves_the_settings_usable() {
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        terminal.services.capital_connect = Some(Arc::new(TestConnect(Ok(()))));
        frame(&mut terminal, SIZE, vec![]);
        terminal.preferences_open();
        terminal.preferences.pane = Pane::DataProviders;
        frame(&mut terminal, SIZE, vec![]);
        let screen = frame(&mut terminal, SIZE, vec![]);
        click(
            &mut terminal,
            SIZE,
            screen
                .text_at("Capital.com")
                .expect("the provider checkbox"),
        );
        assert!(
            terminal.preferences.providers.capital,
            "the click toggled the provider"
        );
        assert!(
            terminal.preferences.capital_dialog,
            "checking the provider without a login asks for one"
        );
        // The floating window takes a frame to lay out before it is shown.
        frame(&mut terminal, SIZE, vec![]);
        let screen = frame(&mut terminal, SIZE, vec![]);
        assert!(
            screen.text_at("capital_connect").is_some(),
            "the login dialog is shown"
        );
        click(
            &mut terminal,
            SIZE,
            screen.text_at("Cancel").expect("the dialog's Cancel"),
        );
        frame(&mut terminal, SIZE, vec![]);
        assert!(!terminal.preferences.capital_dialog, "Cancel closes it");
        assert!(
            !terminal.preferences.providers.capital,
            "cancelling without a login leaves the provider off"
        );
        // The dialog floats above the settings, so the settings behind it stay clickable.
        terminal.preferences.capital_dialog = true;
        terminal.preferences.providers.capital = true;
        frame(&mut terminal, SIZE, vec![]);
        let screen = frame(&mut terminal, SIZE, vec![]);
        click(
            &mut terminal,
            SIZE,
            screen.text_at("General").expect("the settings sidebar"),
        );
        assert_eq!(
            terminal.preferences.pane,
            Pane::General,
            "the sidebar click reached the settings behind the dialog"
        );
        assert!(
            frame(&mut terminal, SIZE, vec![])
                .text_at("capital_connect")
                .is_some(),
            "the dialog stayed open"
        );
    }

    #[test]
    fn a_rejected_capital_login_keeps_the_dialog_with_the_reason() {
        let mut terminal = Terminal::new(Arc::new(TestFeed));
        terminal.services.capital_connect =
            Some(Arc::new(TestConnect(Err("Wrong password".into()))));
        terminal.preferences.capital_dialog = true;
        terminal.start_capital_connect(&egui::Context::default());
        wait_for_connect(&mut terminal);
        assert!(!terminal.preferences.capital_connected);
        assert!(terminal.preferences.capital_dialog);
        assert_eq!(
            terminal.preferences.capital_status.as_deref(),
            Some("Wrong password")
        );
    }
}
