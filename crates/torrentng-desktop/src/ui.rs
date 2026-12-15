//! Panels. Layout mirrors the WebUI: toolbar, status sidebar, virtualized
//! table, detail dock and status bar.

use eframe::egui::{self, Align, Color32, Frame, Layout, Margin, RichText, Sense, Stroke};
use egui_extras::{Column, TableBuilder};

use crate::app::{AddDialog, App, Conn, DetailTab};
use crate::config::BackendMode;
use crate::fmt;
use crate::model::{self, Row, SortKey, Status};
use crate::sync::Command;
use crate::theme::{self, Palette, ThemeChoice};

const ROW_HEIGHT: f32 = 36.0;

// Keep keyboard navigation visible when the scaled form exceeds the viewport.
fn follow_focus(response: egui::Response) -> egui::Response {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

// Placeholder text vanishes on input. Keep the accessible name stable even
// for password fields, compact checkboxes and filtered virtual lists.
pub(crate) fn named(response: egui::Response, label: &str) -> egui::Response {
    #[cfg(any(
        feature = "linux-accessibility",
        target_os = "macos",
        target_os = "windows"
    ))]
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_label(label.to_owned()));
    #[cfg(not(any(
        feature = "linux-accessibility",
        target_os = "macos",
        target_os = "windows"
    )))]
    let _ = label;
    follow_focus(response)
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let lang = app.cfg.language;
    app.tools.show(ctx);
    app.schedule.show(ctx);
    crate::history::show(app, ctx);
    if let Some(mut editor) = app.editor.take() {
        let (keep, save) = editor.show(ctx);
        if save {
            app.send(Command::ApplyEdit(editor));
        } else if keep {
            app.editor = Some(editor);
        }
    }
    let p = theme::palette(ctx);
    if app.conn == Conn::Setup {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| setup_card(app, ui, &p));
            });
        toasts(app, ctx, &p);
        return;
    }
    toolbar(app, ctx, &p);
    status_bar(app, ctx, &p);
    if app.cfg.show_detail && app.conn == Conn::Online {
        detail_dock(app, ctx, &p);
    }
    if app.cfg.show_sidebar {
        sidebar(app, ctx, &p);
    }
    egui::CentralPanel::default()
        .frame(Frame::new().fill(p.bg))
        .show(ctx, |ui| match app.conn.clone() {
            Conn::Online => table(app, ui, &p),
            Conn::Starting => notice(ui, &p, "Starting the TorrentNG engine…", None, true),
            Conn::Connecting => notice(ui, &p, lang.text("Connecting…"), None, true),
            Conn::Offline(m) => notice(ui, &p, "Server unreachable — retrying", Some(&m), true),
            Conn::AuthFailed => {
                connection_failure(app, ui, &p, "The TorrentNG server rejected the API token.");
            }
            Conn::Failed(m) => {
                let safe_message =
                    if app.cfg.mode == BackendMode::Remote && !app.cfg.remote.token.is_empty() {
                        m.replace(&app.cfg.remote.token, "••••••")
                    } else {
                        m
                    };
                connection_failure(app, ui, &p, &safe_message);
            }
            Conn::Setup => {}
        });
    add_dialog(app, ctx, &p);
    activity(app, ctx);
    review_dialog(app, ctx);
    rates_dialog(app, ctx);
    remove_dialog(app, ctx);
    if let Some(mut dialog) = app.rotation.take() {
        if dialog.show(app, ctx) {
            app.rotation = Some(dialog);
        }
    }
    settings_dialog(app, ctx);
    toasts(app, ctx, &p);
}

fn panel_frame(fill: Color32, p: &Palette) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, p.border))
        .inner_margin(Margin::symmetric(10, 6))
}

fn open_settings(app: &mut App) {
    app.settings = Some(crate::app::SettingsDraft {
        profiles: Default::default(),
        cfg: app.cfg.clone(),
    });
}

// ---- toolbar ------------------------------------------------------------

fn toolbar(app: &mut App, ctx: &egui::Context, p: &Palette) {
    let lang = app.cfg.language;
    egui::TopBottomPanel::top("toolbar")
        .frame(panel_frame(p.surface, p))
        .show(ctx, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("actions")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let access = app.transfer.access;
                        if !access.full() {
                            ui.strong(lang.text(if access.controls() {
                                "Operator access"
                            } else {
                                "View only"
                            }));
                        }
                        let online = app.conn == Conn::Online;
                        if access.full() {
                            if ui
                                .add_enabled(
                                    online,
                                    egui::Button::new(
                                        RichText::new(lang.text("+ Add")).color(p.accent_text),
                                    )
                                    .fill(p.accent_soft),
                                )
                                .clicked()
                            {
                                app.add = Some(AddDialog {
                                    start: true,
                                    ..Default::default()
                                });
                            }
                            ui.separator();
                            if ui
                                .add_enabled(online, egui::Button::new(lang.text("Speed…")))
                                .clicked()
                            {
                                app.send(Command::ReadRates);
                            }
                        }
                        let has = online && !app.selected.is_empty();
                        if access.controls() {
                            ui.add_enabled_ui(has, |ui| {
                                if ui.button(lang.text("▶ Start")).clicked() {
                                    app.act("start");
                                }
                                if ui.button(lang.text("⏹ Stop")).clicked() {
                                    app.act("stop");
                                }
                                if access.full() {
                                    ui.menu_button(lang.text("Queue"), |ui| {
                                        for (name, direction) in [
                                            (lang.text("Move to top"), "top"),
                                            (lang.text("Move up"), "up"),
                                            (lang.text("Move down"), "down"),
                                            (lang.text("Move to bottom"), "bottom"),
                                        ] {
                                            if ui.button(lang.text(name)).clicked() {
                                                app.send(Command::Order(
                                                    app.selected_hashes(),
                                                    direction,
                                                ));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                if ui.button(lang.text("Recheck")).clicked() {
                                    app.act("recheck");
                                }
                                if ui.button(lang.text("Reannounce")).clicked() {
                                    app.act("reannounce");
                                }
                                if !access.full() {
                                    return;
                                }
                                if ui
                                    .add_enabled(
                                        app.selected.len() <= 256,
                                        egui::Button::new(lang.text("Private trackers")),
                                    )
                                    .on_disabled_hover_text(lang.text("Select up to 256 torrents."))
                                    .clicked()
                                {
                                    app.rotation =
                                        Some(crate::rotation::Dialog::new(app.selected_hashes()));
                                }
                                if ui
                                    .button(RichText::new(lang.text("Remove…")).color(p.danger))
                                    .clicked()
                                {
                                    app.ask_remove();
                                }
                            });
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .button(lang.text("Settings"))
                                .on_hover_text(lang.text("Settings"))
                                .clicked()
                            {
                                open_settings(app);
                            }
                            if ui
                                .button(lang.text("Tools…"))
                                .on_hover_text("Library, server and recovery tools")
                                .clicked()
                            {
                                app.tools.open(
                                    &app.cfg,
                                    app.selected.first().filter(|_| app.selected.len() == 1),
                                );
                            }
                            if access.full() {
                                if ui
                                    .add_enabled(
                                        online,
                                        egui::Button::new(lang.text("Recent completions")),
                                    )
                                    .clicked()
                                {
                                    app.send(Command::History);
                                }
                                if ui
                                    .add_enabled(online, egui::Button::new("Reviews & jobs"))
                                    .clicked()
                                {
                                    app.activity = true;
                                }
                                if app.is_local() && ui.button("Automation").clicked() {
                                    app.schedule.open(&app.cfg.local);
                                }
                            }
                            let mut d = app.cfg.show_detail;
                            if ui
                                .toggle_value(&mut d, lang.text("Details"))
                                .on_hover_text("Show or hide the detail dock")
                                .changed()
                            {
                                app.cfg.show_detail = d;
                                app.save_config();
                            }
                            let mut s = app.cfg.show_sidebar;
                            if ui
                                .toggle_value(&mut s, lang.text("Filters"))
                                .on_hover_text("Show or hide the status filters")
                                .changed()
                            {
                                app.cfg.show_sidebar = s;
                                app.save_config();
                            }
                            let resp = named(
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.search)
                                        .hint_text(lang.text("Search name or hash…  (Ctrl+F)"))
                                        .desired_width(172.0),
                                ),
                                lang.text("Search name or hash…  (Ctrl+F)"),
                            );
                            if std::mem::take(&mut app.focus_search) {
                                resp.request_focus();
                            }
                        });
                    })
                });
        });
}

// ---- sidebar ------------------------------------------------------------

const STATUS_FILTERS: [(&str, &str); 9] = [
    ("All", ""),
    ("Downloading", "downloading"),
    ("Seeding", "seeding"),
    ("Completed", "completed"),
    ("Incomplete", "incomplete"),
    ("Active", "active"),
    ("Inactive", "inactive"),
    ("Stopped", "stopped"),
    ("Error", "error"),
];

fn sidebar(app: &mut App, ctx: &egui::Context, p: &Palette) {
    let lang = app.cfg.language;
    egui::SidePanel::left("sidebar")
        .resizable(true)
        .default_width(176.0)
        .width_range(130.0..=320.0)
        .frame(panel_frame(p.panel, p))
        .show(ctx, |ui| {
            ui.label(
                RichText::new(lang.text("STATUS"))
                    .small()
                    .strong()
                    .color(p.faint),
            );
            ui.add_space(4.0);
            let current = app.view.spec.status.clone();
            for (label, key) in STATUS_FILTERS {
                let label = lang.text(label);
                let count = if key.is_empty() {
                    None
                } else {
                    app.status_counts_label(key)
                };
                let text = match count {
                    Some(n) => format!("{label}  ·  {n}"),
                    None => label.to_owned(),
                };
                let selected = current == key;
                let resp = ui.add_sized(
                    [ui.available_width(), 26.0],
                    egui::Button::selectable(selected, text),
                );
                if resp.clicked() && !selected {
                    app.set_status_filter(key);
                }
            }
        });
}

// ---- table --------------------------------------------------------------

fn status_color(s: Status, p: &Palette) -> Color32 {
    match s {
        Status::Downloading => p.accent,
        Status::Seeding => p.success,
        Status::Stopped => p.faint,
        Status::Checking | Status::Finalizing => p.warning,
        Status::Error => p.danger,
        Status::Queued | Status::Metadata => p.muted,
    }
}

#[derive(Clone, Copy)]
enum MenuAction {
    Start,
    Stop,
    Recheck,
    Reannounce,
    Remove,
    CopyHash,
}

fn header_cell(
    ui: &mut egui::Ui,
    label: &str,
    key: Option<SortKey>,
    spec: &model::ViewSpec,
    out: &mut Option<SortKey>,
    accent: Color32,
) {
    let Some(k) = key else {
        ui.label(RichText::new(label).strong());
        return;
    };
    let resp = ui
        .add(egui::Label::new(RichText::new(label).strong()).sense(Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if spec.sort == k {
        // Drawn, not a glyph: egui's bundled fonts have no sort arrows.
        let c = egui::pos2(resp.rect.right() + 9.0, resp.rect.center().y);
        let d = if spec.descending { 1.0 } else { -1.0 };
        let pts = vec![
            c + egui::vec2(-4.0, -2.5 * d),
            c + egui::vec2(4.0, -2.5 * d),
            c + egui::vec2(0.0, 3.0 * d),
        ];
        ui.painter()
            .add(egui::Shape::convex_polygon(pts, accent, Stroke::NONE));
    }
    if resp.clicked() {
        *out = Some(k);
    }
}

fn table(app: &mut App, ui: &mut egui::Ui, p: &Palette) {
    let lang = app.cfg.language;
    if app.view.loaded && app.view.total == 0 {
        let filtered = !app.view.spec.status.is_empty() || !app.view.spec.filter.trim().is_empty();
        if !filtered && !app.transfer.access.full() {
            notice(ui, p, lang.text("This library is empty."), None, false);
        } else if filtered {
            notice(ui, p, "No torrents match the current filters.", None, false);
        } else {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 3.0).max(12.0));
                ui.heading(lang.text("Start your first download"));
                ui.label(lang.text("Drop a torrent file here, or paste a link in Add."));
                if ui
                    .button(lang.text("Open a torrent or paste a magnet…"))
                    .clicked()
                {
                    app.add = Some(AddDialog {
                        start: true,
                        ..Default::default()
                    });
                }
                ui.label(lang.text("Finished downloads can keep sharing until you stop them."));
            });
        }
        return;
    }

    let total = app.view.total;
    let mut sort_click: Option<SortKey> = None;
    let mut clicked: Option<(usize, egui::Modifiers)> = None;
    let mut context: Option<usize> = None;
    let mut menu: Option<MenuAction> = None;
    let (mut vis_min, mut vis_max) = (usize::MAX, 0usize);
    let mods = ui.input(|i| i.modifiers);

    {
        let view = &app.view;
        let selected = &app.selected;
        let spec = &view.spec;
        TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(26.0))
            .column(Column::remainder().at_least(180.0).clip(true))
            .column(Column::initial(84.0).at_least(64.0))
            .column(Column::initial(76.0).at_least(56.0))
            .column(Column::initial(112.0).at_least(80.0))
            .column(Column::initial(84.0).at_least(60.0))
            .column(Column::initial(84.0).at_least(60.0))
            .column(Column::initial(66.0).at_least(50.0))
            .column(Column::initial(50.0).at_least(40.0))
            .column(Column::initial(50.0).at_least(40.0))
            .column(Column::initial(56.0).at_least(40.0))
            .column(Column::initial(88.0).at_least(70.0))
            .header(28.0, |mut h| {
                h.col(|_| {});
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Name"),
                        Some(SortKey::Name),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Status"),
                        None,
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Size"),
                        Some(SortKey::Size),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Progress"),
                        Some(SortKey::Progress),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(ui, lang.text("Down"), None, spec, &mut sort_click, p.accent)
                });
                h.col(|ui| header_cell(ui, lang.text("Up"), None, spec, &mut sort_click, p.accent));
                h.col(|ui| {
                    header_cell(ui, lang.text("ETA"), None, spec, &mut sort_click, p.accent)
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Seeds"),
                        None,
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Peers"),
                        None,
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Ratio"),
                        Some(SortKey::Ratio),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        lang.text("Added"),
                        Some(SortKey::Added),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, total, |mut row| {
                    let idx = row.index();
                    vis_min = vis_min.min(idx);
                    vis_max = vis_max.max(idx);
                    let Some(r) = view.row(idx) else {
                        for _ in 0..12 {
                            row.col(|ui| {
                                ui.label(RichText::new("…").color(p.faint));
                            });
                        }
                        return;
                    };
                    row_cells(
                        &mut row,
                        r,
                        selected.contains(&r.t.info_hash),
                        p,
                        &mut clicked,
                        idx,
                        lang,
                    );
                    let resp = row.response();
                    if resp.clicked() {
                        clicked = Some((idx, mods));
                    }
                    if resp.secondary_clicked() {
                        context = Some(idx);
                    }
                    resp.context_menu(|ui| {
                        for (label, act) in [
                            (lang.text("Start"), MenuAction::Start),
                            (lang.text("Stop"), MenuAction::Stop),
                            (lang.text("Recheck"), MenuAction::Recheck),
                            (lang.text("Reannounce"), MenuAction::Reannounce),
                            (lang.text("Copy info hash"), MenuAction::CopyHash),
                            (lang.text("Remove…"), MenuAction::Remove),
                        ] {
                            if match act {
                                MenuAction::CopyHash => false,
                                MenuAction::Remove => !app.transfer.access.full(),
                                _ => !app.transfer.access.controls(),
                            } {
                                continue;
                            }
                            if ui.button(label).clicked() {
                                menu = Some(act);
                                ui.close();
                            }
                        }
                    });
                });
            });
    }

    if vis_min != usize::MAX {
        app.viewport_rows(vis_min, vis_max);
    }
    if let Some(k) = sort_click {
        app.toggle_sort(k);
    }
    if let Some((i, m)) = clicked {
        app.click_row(i, m);
    }
    if let Some(i) = context {
        app.context_row(i);
    }
    match menu {
        Some(MenuAction::Start) => app.act("start"),
        Some(MenuAction::Stop) => app.act("stop"),
        Some(MenuAction::Recheck) => app.act("recheck"),
        Some(MenuAction::Reannounce) => app.act("reannounce"),
        Some(MenuAction::Remove) => app.ask_remove(),
        Some(MenuAction::CopyHash) => {
            if let Some(h) = app.selected.iter().next() {
                ui.ctx().copy_text(h.clone());
            }
        }
        None => {}
    }
}

fn row_cells(
    row: &mut egui_extras::TableRow<'_, '_>,
    r: &Row,
    is_selected: bool,
    p: &Palette,
    clicked: &mut Option<(usize, egui::Modifiers)>,
    idx: usize,
    lang: crate::locale::Language,
) {
    let t = &r.t;
    let st = model::status(t);
    row.set_selected(is_selected);
    row.col(|ui| {
        let mut checked = is_selected;
        if named(ui.checkbox(&mut checked, ""), &t.name).changed() {
            // Checkbox toggles like ctrl-click: usable without a keyboard.
            *clicked = Some((
                idx,
                egui::Modifiers {
                    command: true,
                    ..Default::default()
                },
            ));
        }
    });
    row.col(|ui| {
        ui.add(egui::Label::new(&t.name).truncate())
            .on_hover_text(format!("{}\n{}", t.name, t.save_path));
    });
    row.col(|ui| {
        let text = RichText::new(lang.text(st.label())).color(status_color(st, p));
        let resp = ui.label(text);
        if let Some(m) = t
            .tracker_message
            .as_deref()
            .filter(|m| !m.trim().is_empty())
        {
            resp.on_hover_text(format!("Tracker: {m}"));
        }
    });
    row.col(|ui| {
        ui.label(RichText::new(fmt::size(t.total_length)).color(p.muted));
    });
    row.col(|ui| {
        let prog = model::progress(t);
        let color = if model::is_complete(t) {
            p.success
        } else {
            p.accent
        };
        ui.add(
            egui::ProgressBar::new(prog)
                .desired_height(14.0)
                .fill(color)
                .text(RichText::new(format!("{:.1}%", prog * 100.0)).small()),
        );
    });
    row.col(|ui| {
        let c = if r.down_rate > 0 { p.accent } else { p.faint };
        ui.label(RichText::new(fmt::speed(r.down_rate)).color(c));
    });
    row.col(|ui| {
        let c = if r.up_rate > 0 { p.success } else { p.faint };
        ui.label(RichText::new(fmt::speed(r.up_rate)).color(c));
    });
    row.col(|ui| {
        ui.label(RichText::new(fmt::eta(r.eta_secs())).color(p.muted));
    });
    row.col(|ui| {
        let c = if t.num_seeds > 0 { p.success } else { p.faint };
        ui.label(RichText::new(t.num_seeds.to_string()).color(c));
    });
    row.col(|ui| {
        ui.label(RichText::new(t.num_peers.to_string()).color(p.muted));
    });
    row.col(|ui| {
        let c = if t.ratio >= 1.0 { p.success } else { p.muted };
        ui.label(RichText::new(format!("{:.2}", t.ratio)).color(c));
    });
    row.col(|ui| {
        ui.label(RichText::new(fmt::date(t.added_at)).color(p.muted));
    });
}

// ---- detail dock --------------------------------------------------------

fn detail_dock(app: &mut App, ctx: &egui::Context, p: &Palette) {
    let lang = app.cfg.language;
    egui::TopBottomPanel::bottom("detail")
        .resizable(true)
        .default_height(240.0)
        .height_range(110.0..=600.0)
        .frame(panel_frame(p.panel, p))
        .show(ctx, |ui| {
            // Panels size to content; keep the dock usable when it only says "select a torrent".
            ui.set_min_height(200.0);
            if !app.transfer.access.full() {
                if let Some(hash) = app.selected.first().filter(|_| app.selected.len() == 1) {
                    ui.horizontal(|ui| {
                        ui.strong(lang.text("Files"));
                        if ui.button(lang.text("Refresh")).clicked() {
                            app.send(Command::Detail(hash.clone()));
                        }
                    });
                    match &app.scoped_files {
                        Some(Ok(files)) => detail_files(ui, hash, files, p, app),
                        Some(Err(message)) => {
                            ui.label(lang.text(message));
                        }
                        None => {
                            ui.label(lang.text("Loading…"));
                        }
                    }
                } else {
                    ui.label(lang.text("Select a torrent to see its files."));
                }
                return;
            }
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (DetailTab::General, lang.text("General")),
                    (DetailTab::Files, lang.text("Files")),
                    (DetailTab::Trackers, lang.text("Trackers")),
                ] {
                    ui.selectable_value(&mut app.detail_tab, tab, label);
                }
                if let Some(detail) = app.detail.as_ref().filter(|d| {
                    app.selected.len() == 1 && app.selected.contains(&d.summary.info_hash)
                }) {
                    if ui.button(lang.text("Edit…")).clicked() {
                        app.send(Command::OpenEditor(detail.summary.info_hash.clone()));
                    }
                }
            });
            ui.separator();
            ui.style_mut().interaction.selectable_labels = true;
            if app.selected.len() != 1 {
                ui.label(
                    RichText::new(if app.selected.is_empty() {
                        "Select a torrent to see its details."
                    } else {
                        "Select a single torrent to see its details."
                    })
                    .color(p.faint),
                );
                return;
            }
            let Some(d) = app.detail.clone() else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(lang.text("Loading…")).color(p.faint));
                });
                return;
            };
            match app.detail_tab {
                DetailTab::General => {
                    if app.is_local() && ui.button(lang.text("Open download folder")).clicked() {
                        let path = std::path::PathBuf::from(&d.summary.save_path);
                        if path.is_absolute() && path.is_dir() {
                            let opener = if cfg!(target_os = "windows") {
                                "explorer.exe"
                            } else if cfg!(target_os = "macos") {
                                "open"
                            } else {
                                "xdg-open"
                            };
                            app.rt.spawn(async move {
                                let _ = tokio::process::Command::new(opener)
                                    .arg(path)
                                    .status()
                                    .await;
                            });
                        } else {
                            app.toast("Download folder unavailable");
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.button(lang.text("Copy location")).clicked() {
                            ctx.copy_text(d.summary.save_path.clone());
                        }
                        if !d.is_private && ui.button(lang.text("Copy public magnet")).clicked() {
                            let hash = &d.summary.info_hash;
                            let topic = if hash.len() == 64 {
                                format!("btmh:1220{hash}")
                            } else {
                                format!("btih:{hash}")
                            };
                            ctx.copy_text(format!("magnet:?xt=urn:{topic}"));
                        }
                        if ui.button(lang.text("Check transfer")).clicked() {
                            app.diagnosis = None;
                            app.send(Command::Diagnose(d.summary.info_hash.clone()));
                        }
                    });
                    match &app.diagnosis {
                        Some(Ok(report)) => {
                            let rate = app
                                .view
                                .rows
                                .iter()
                                .find(|r| r.t.info_hash == d.summary.info_hash)
                                .map_or(0, |r| r.down_rate);
                            ui.label(report.explain(&d, rate));
                        }
                        Some(Err(error)) => {
                            ui.label(error);
                        }
                        None => {}
                    }
                    detail_general(ui, &d, p, lang);
                }
                DetailTab::Files => detail_files(ui, &d.summary.info_hash, &d.files, p, app),
                DetailTab::Trackers => detail_trackers(ui, &d, p),
            }
        });
}

fn kv(ui: &mut egui::Ui, p: &Palette, k: &str, v: impl Into<String>) {
    ui.label(RichText::new(k).color(p.faint));
    ui.label(v.into());
    ui.end_row();
}

fn detail_general(
    ui: &mut egui::Ui,
    d: &model::TorrentDetail,
    p: &Palette,
    lang: crate::locale::Language,
) {
    let s = &d.summary;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("general")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    kv(ui, p, lang.text("Name"), s.name.clone());
                    kv(ui, p, lang.text("Info hash"), s.info_hash.clone());
                    let selected = model::selection_progress(&d.files);
                    let status = model::status(s);
                    let partial = selected
                        .as_ref()
                        .is_some_and(|p| p.verified.is_some_and(|done| done < p.total));
                    kv(
                        ui,
                        p,
                        lang.text("Status"),
                        if status == model::Status::Seeding && partial {
                            "Sharing selected files"
                        } else {
                            lang.text(status.label())
                        },
                    );
                    if let Some(files) = selected {
                        let fraction = |done: Option<i64>, size| {
                            format!(
                                "{} of {}",
                                done.map(fmt::size)
                                    .unwrap_or_else(|| lang.text("Unknown").into()),
                                fmt::size(size)
                            )
                        };
                        kv(
                            ui,
                            p,
                            "Selected files verified",
                            fraction(files.selected_verified, files.wanted),
                        );
                        kv(
                            ui,
                            p,
                            "Entire torrent verified",
                            fraction(files.verified, files.total),
                        );
                    } else {
                        kv(ui, p, lang.text("Size"), fmt::size(s.total_length));
                        kv(
                            ui,
                            p,
                            lang.text("Progress"),
                            format!("{:.2}%", model::progress(s) * 100.0),
                        );
                    }
                    kv(ui, p, lang.text("Remaining"), fmt::size(s.amount_left));
                    kv(ui, p, lang.text("Uploaded"), fmt::size(s.uploaded));
                    kv(ui, p, lang.text("Ratio"), format!("{:.3}", s.ratio));
                    kv(
                        ui,
                        p,
                        lang.text("Peers / seeds"),
                        format!("{} / {}", s.num_peers, s.num_seeds),
                    );
                    kv(ui, p, lang.text("Save path"), s.save_path.clone());
                    kv(
                        ui,
                        p,
                        lang.text("Category"),
                        s.category.clone().unwrap_or_else(|| "—".into()),
                    );
                    kv(
                        ui,
                        p,
                        lang.text("Tags"),
                        if s.tags.is_empty() {
                            "—".into()
                        } else {
                            s.tags.join(", ")
                        },
                    );
                    kv(ui, p, lang.text("Added"), fmt::date(s.added_at));
                    kv(
                        ui,
                        p,
                        lang.text("Completed"),
                        s.completed_at.map_or("—".into(), fmt::date),
                    );
                    kv(
                        ui,
                        p,
                        "Pieces",
                        format!("{} × {}", d.piece_count, fmt::size(d.piece_length)),
                    );
                    kv(ui, p, "Private", if d.is_private { "yes" } else { "no" });
                    if let Some(m) = s
                        .tracker_message
                        .as_deref()
                        .filter(|m| !m.trim().is_empty())
                    {
                        kv(ui, p, "Tracker message", m);
                    }
                    if s.finalizing {
                        kv(
                            ui,
                            p,
                            lang.text("Finalizing"),
                            "Waiting for storage to confirm the data is on disk",
                        );
                    }
                });
        });
}

fn detail_files(ui: &mut egui::Ui, hash: &str, files: &[model::FileInfo], p: &Palette, app: &App) {
    let lang = app.cfg.language;
    TableBuilder::new(ui)
        .striped(true)
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(Column::exact(96.0))
        .column(Column::exact(76.0))
        .column(Column::exact(100.0))
        .header(22.0, |mut h| {
            h.col(|ui| {
                ui.label(RichText::new(lang.text("Path")).strong());
            });
            h.col(|ui| {
                ui.label(RichText::new(lang.text("Size")).strong());
            });
            h.col(|ui| {
                ui.label(RichText::new(lang.text("Verified")).strong());
            });
            h.col(|ui| {
                ui.label(RichText::new(lang.text("Priority")).strong());
            });
        })
        .body(|body| {
            body.rows(20.0, files.len(), |mut row| {
                let f = &files[row.index()];
                row.col(|ui| {
                    ui.add(egui::Label::new(&f.path).truncate());
                });
                row.col(|ui| {
                    ui.label(RichText::new(fmt::size(f.length)).color(p.muted));
                });
                row.col(|ui| {
                    ui.label(f.verified_bytes.map_or_else(
                        || "—".into(),
                        |done| {
                            if f.length == 0 {
                                "100%".into()
                            } else {
                                format!("{:.1}%", 100.0 * done as f64 / f.length as f64)
                            }
                        },
                    ));
                });
                row.col(|ui| {
                    if !app.transfer.access.full() {
                        ui.label(lang.text(match f.priority {
                            0 => "Skip",
                            2 => "High",
                            _ => "Normal",
                        }));
                        return;
                    }
                    let mut priority = f.priority;
                    egui::ComboBox::from_id_salt((hash, f.file_index))
                        .width(88.0)
                        .selected_text(match priority {
                            0 => "Skip",
                            2 => "High",
                            _ => "Normal",
                        })
                        .show_ui(ui, |ui| {
                            for (value, label) in [(0, "Skip"), (1, "Normal"), (2, "High")] {
                                ui.selectable_value(&mut priority, value, lang.text(label));
                            }
                        });
                    if priority != f.priority {
                        app.send(Command::FilePriority {
                            hash: hash.to_owned(),
                            index: f.file_index,
                            priority,
                        });
                    }
                });
            });
        });
}

fn detail_trackers(ui: &mut egui::Ui, d: &model::TorrentDetail, p: &Palette) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if d.trackers.is_empty() {
                ui.label(
                    RichText::new(if d.is_private {
                        "No trackers. Private discovery is restricted."
                    } else {
                        "No trackers."
                    })
                    .color(p.faint),
                );
            }
            for t in &d.trackers {
                ui.label(crate::editor::endpoint(t));
            }
        });
}

// ---- status bar ---------------------------------------------------------

fn status_bar(app: &mut App, ctx: &egui::Context, p: &Palette) {
    let lang = app.cfg.language;
    egui::TopBottomPanel::bottom("status")
        .frame(panel_frame(p.surface, p))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (color, text) = match &app.conn {
                    Conn::Online => (
                        p.success,
                        if app.is_local() {
                            lang.text("Local engine")
                        } else {
                            "TorrentNG server authenticated"
                        }
                        .to_owned(),
                    ),
                    Conn::Starting | Conn::Connecting => {
                        (p.warning, lang.text("Connecting…").to_owned())
                    }
                    Conn::Offline(_) => (p.warning, "Offline — retrying".to_owned()),
                    Conn::AuthFailed => (p.danger, lang.text("Authentication failed").to_owned()),
                    Conn::Failed(_) | Conn::Setup => {
                        (p.danger, lang.text("Not connected").to_owned())
                    }
                };
                let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, color);
                ui.label(RichText::new(text).color(p.muted));
                if app.conn == Conn::Online
                    && app.is_local()
                    && ui.small_button(lang.text("Stop engine")).clicked()
                {
                    app.stop_engine();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if app.conn == Conn::Online {
                        ui.label(
                            RichText::new(format!("{} torrents", app.view.total)).color(p.muted),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!("DHT {}", app.transfer.dht_nodes)).color(p.muted),
                        );
                        ui.separator();
                        ui.label(
                            RichText::new(format!("Up {}", fmt::speed(app.transfer.up_info_speed)))
                                .color(p.success),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Down {}",
                                fmt::speed(app.transfer.dl_info_speed)
                            ))
                            .color(p.accent),
                        );
                    }
                });
            });
        });
}

// ---- central notices ----------------------------------------------------

fn notice(ui: &mut egui::Ui, p: &Palette, title: &str, detail: Option<&str>, spinner: bool) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            if spinner {
                ui.spinner();
            }
            ui.label(RichText::new(title).heading().color(p.text));
            if let Some(d) = detail {
                ui.label(RichText::new(d).color(p.faint));
            }
        });
    });
}

// ---- dialogs ------------------------------------------------------------

enum Flow {
    Keep,
    Submit,
    Cancel,
}

fn add_dialog(app: &mut App, ctx: &egui::Context, p: &Palette) {
    let lang = app.cfg.language;
    let Some(mut dlg) = app.add.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new(lang.text("Add torrent"))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(460.0)
        .show(ctx, |ui| {
            ui.label(lang.text("Magnet links or torrent URLs (one per line)"));
            named(
                ui.add(
                    egui::TextEdit::multiline(&mut dlg.text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .hint_text("magnet:?xt=urn:btih:…"),
                ),
                lang.text("Magnet links or torrent URLs (one per line)"),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(lang.text("Choose .torrent files…")).clicked() {
                    app.open_add_file_picker(ctx);
                }
                ui.label(format!("{} files staged", dlg.files.len()));
            });
            egui::ScrollArea::vertical()
                .max_height(135.0)
                .show(ui, |ui| {
                    dlg.files.retain(|(name, bytes)| {
                        !ui.horizontal(|ui| {
                            let remove = ui.small_button(lang.text("Remove")).clicked();
                            ui.label(
                                RichText::new(format!(
                                    "{name} ({})",
                                    fmt::size(bytes.len() as i64)
                                ))
                                .color(p.success),
                            );
                            remove
                        })
                        .inner
                    });
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(lang.text("Save to (on the engine's machine)"));
                if app.is_local() && ui.button(lang.text("Browse…")).clicked() {
                    app.choose_folder(ctx);
                }
            });
            named(
                ui.add(
                    egui::TextEdit::singleline(&mut dlg.save_path)
                        .desired_width(f32::INFINITY)
                        .hint_text(lang.text("engine default")),
                ),
                lang.text("Save to (on the engine's machine)"),
            );
            ui.checkbox(&mut dlg.start, lang.text("Start immediately"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let can = app.conn == Conn::Online
                    && (!dlg.text.trim().is_empty() || !dlg.files.is_empty());
                if ui
                    .add_enabled(can, egui::Button::new(lang.text("Add")).fill(p.accent_soft))
                    .clicked()
                {
                    flow = Flow::Submit;
                }
                if can && app.review.is_none() && ui.button(lang.text("Choose files…")).clicked()
                {
                    let sources = dlg
                        .files
                        .drain(..)
                        .map(|(name, bytes)| crate::api::AddSource::File { name, bytes })
                        .chain(
                            dlg.text
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(|s| crate::api::AddSource::Magnet(s.to_owned())),
                        );
                    app.source_results.clear();
                    for (i, source) in sources.enumerate() {
                        app.send(Command::Stage(
                            source,
                            dlg.save_path.clone(),
                            dlg.start,
                            i + 1,
                        ));
                    }
                    flow = Flow::Cancel;
                }
                if ui.button(lang.text("Cancel")).clicked() {
                    flow = Flow::Cancel;
                }
            });
        });
    // A file picked while the dialog is open arrives through the event queue.
    match flow {
        Flow::Keep => app.add = Some(dlg),
        Flow::Submit => {
            app.add = Some(dlg);
            app.submit_add();
        }
        Flow::Cancel => {}
    }
}

fn remove_dialog(app: &mut App, ctx: &egui::Context) {
    let lang = app.cfg.language;
    let Some(mut dlg) = app.remove.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new(lang.text("Remove torrents")).vscroll(true)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(lang.text("Remove {} torrent(s) from the engine?").replace("{}",&dlg.hashes.len().to_string()));
            egui::ScrollArea::vertical().max_height(110.0).show(ui,|ui|{
                for name in &dlg.names{ ui.add(egui::Label::new(name).wrap()); }
            });
            if let Some(deadline)=dlg.deadline{
                let left=deadline.saturating_duration_since(std::time::Instant::now());
                ui.label(lang.text("Keeping files. Removing entries in {} s.").replace("{}",&left.as_secs_f32().ceil().to_string()));
                if ui.button(lang.text("Undo")).clicked() || app.conn!=Conn::Online {flow=Flow::Cancel;}
                else if left.is_zero(){flow=Flow::Submit;}
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            let allowed=dlg.impact.as_ref().is_some_and(|i|i.can_delete());
            if dlg.checking {ui.label(lang.text("Checking file ownership…"));}
            else if let Some(impact)=&dlg.impact{
                if !allowed {ui.label(lang.text("Shared files protected. Only the library entries can be removed."));}
                else if let Some(bytes)=impact.estimated_reclaim_bytes{
                    ui.label(lang.text("Estimated space recovered if deleted: {}").replace("{}",&fmt::size(bytes.min(i64::MAX as u64) as i64)));
                    ui.small(lang.text("Excludes {} hardlinked and {} unmeasured files. Snapshots may reduce savings.").replacen("{}",&impact.linked_files.to_string(),1).replace("{}",&impact.unmeasured_files.to_string()));
                }else{ui.label(lang.text("Space recovered is unknown on this file system."));}
            }else{ui.label(lang.text("Ownership check unavailable. Files will stay on disk."));}
            ui.add_enabled(allowed,egui::Checkbox::new(&mut dlg.delete_files,lang.text("Also permanently delete downloaded files")));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(app.conn==Conn::Online,egui::Button::new(if dlg.delete_files{lang.text("Delete files permanently")}else{lang.text("Remove and keep files")})).clicked(){
                    if dlg.delete_files&&allowed{flow=Flow::Submit;}
                    else {dlg.delete_files=false;dlg.deadline=Some(std::time::Instant::now()+std::time::Duration::from_secs(8));}
                }
                if ui.button(lang.text("Cancel")).clicked() {flow=Flow::Cancel;}
            });
        });
    match flow {
        Flow::Keep => app.remove = Some(dlg),
        Flow::Submit => {
            app.send(Command::Remove {
                hashes: dlg.hashes,
                delete_files: dlg.delete_files,
            });
            app.selected.clear();
            app.detail = None;
        }
        Flow::Cancel => {}
    }
}

fn settings_dialog(app: &mut App, ctx: &egui::Context) {
    let lang = app.cfg.language;
    let Some(mut draft) = app.settings.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new(lang.text("Settings"))
        .vscroll(true)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(480.0)
        .max_width((ctx.content_rect().width() - 28.0).max(180.0))
        .show(ctx, |ui| {
            ui.label(format!("TorrentNG Desktop {}", rt_api_model::BUILD_VERSION));
            connection_form(ui, &mut draft.cfg, true);
            if draft.cfg.mode == BackendMode::Remote {
                draft.profiles.show(ui, &mut draft.cfg.remote);
            }
            ui.checkbox(
                &mut draft.cfg.completion_alerts,
                lang.text("Alert me when selected files are ready"),
            );
            ui.small(
                lang.text("Checks every 30 seconds, even when minimized. Alerts omit file names."),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(lang.text("Interface size"));
                ui.selectable_value(&mut draft.cfg.zoom_percent, None, lang.text("Default"));
                for scale in [100, 125, 150, 175, 200] {
                    ui.selectable_value(
                        &mut draft.cfg.zoom_percent,
                        Some(scale),
                        format!("{scale}%"),
                    );
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(lang.text("Theme"));
                for c in ThemeChoice::ALL {
                    if ui
                        .selectable_value(&mut draft.cfg.theme, c, c.label())
                        .clicked()
                    {
                        theme::apply(ctx, c);
                    }
                }
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if follow_focus(ui.button(lang.text("Apply"))).clicked() {
                    flow = Flow::Submit;
                }
                if follow_focus(ui.button(lang.text("Cancel"))).clicked() {
                    flow = Flow::Cancel;
                }
            });
        });
    match flow {
        Flow::Keep => app.settings = Some(draft),
        Flow::Submit => {
            let reconnect = draft.cfg.mode != app.cfg.mode
                || draft.cfg.local != app.cfg.local
                || draft.cfg.remote != app.cfg.remote
                || (draft.cfg.mode == BackendMode::Remote && !draft.cfg.remote.profile.is_empty());
            if app.cfg.zoom_percent != draft.cfg.zoom_percent {
                ctx.set_zoom_factor(
                    f32::from(draft.cfg.zoom_percent.unwrap_or(100).clamp(80, 200)) / 100.,
                );
            }
            app.cfg = draft.cfg;
            app.cfg.setup_done = true;
            app.save_config();
            theme::apply(ctx, app.cfg.theme);
            if reconnect {
                app.connect(ctx);
            } else {
                app.send(Command::Alerts(
                    app.cfg.completion_alerts.then_some(app.cfg.language),
                ));
            }
        }
        Flow::Cancel => theme::apply(ctx, app.cfg.theme),
    }
}

/// Connection fields shared by first-run setup and Settings.
fn connection_form(ui: &mut egui::Ui, cfg: &mut crate::config::Config, advanced: bool) {
    let language_choice = egui::ComboBox::from_label(cfg.language.text("Language"))
        .selected_text(cfg.language.name())
        .show_ui(ui, |ui| {
            for language in crate::locale::Language::ALL {
                ui.selectable_value(&mut cfg.language, language, language.name());
            }
        });
    follow_focus(language_choice.response);
    let lang = cfg.language;
    // Grid columns otherwise retain the widest translation even after
    // a resize. Use separate sizing state for each layout.
    let available = ui.available_width();
    let stacked = available < 480.;
    let field_width = (available - 16.).clamp(96., 280.);
    let label = |ui: &mut egui::Ui, text: &str| {
        ui.label(text);
        if stacked {
            ui.end_row();
        }
    };
    ui.label(RichText::new(lang.text("Backend")).strong());
    let local = lang.text("This computer — run the bundled TorrentNG engine");
    let remote = lang.text("Another machine — connect to a TorrentNG server");
    named(
        ui.radio_value(&mut cfg.mode, BackendMode::Local, local),
        local,
    );
    named(
        ui.radio_value(&mut cfg.mode, BackendMode::Remote, remote),
        remote,
    );
    ui.add_space(6.0);
    match cfg.mode {
        BackendMode::Local => {
            if !advanced {
                ui.label(
                    RichText::new(lang.text("Finished downloads stay on this computer. The local engine will save them to {}.").replace("{}", &
                        if cfg.local.download_dir.trim().is_empty() {
                            crate::config::default_download_dir().display().to_string()
                        } else {
                            cfg.local.download_dir.trim().to_owned()
                        }
                    ))
                    .color(ui.visuals().weak_text_color()),
                );
            }
            egui::Grid::new(("local", stacked))
                .num_columns(if stacked { 1 } else { 2 })
                .max_col_width(available)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    label(ui, lang.text("Download folder"));
                    named(
                        ui.add(
                            egui::TextEdit::singleline(&mut cfg.local.download_dir)
                                .hint_text(
                                    crate::config::default_download_dir().display().to_string(),
                                )
                                .desired_width(field_width),
                        ),
                        lang.text("Download folder"),
                    );
                    ui.end_row();
                    if advanced {
                        let setting = |ui: &mut egui::Ui, name: &str, value: &mut String| {
                            let name = lang.text(name);
                            label(ui, name);
                            named(
                                ui.add(
                                    egui::TextEdit::singleline(value).desired_width(field_width),
                                ),
                                name,
                            );
                            ui.end_row();
                        };
                        setting(ui, "Incomplete folder", &mut cfg.local.incomplete_dir);
                        setting(ui, "Playback marker file", &mut cfg.local.playback_marker);
                        if cfg!(windows)
                            || !cfg.local.vpn_interface.is_empty()
                            || !cfg.local.vpn_dns_https.is_empty()
                        {
                            setting(ui, "VPN adapter", &mut cfg.local.vpn_interface);
                            setting(ui, "HTTPS DNS address", &mut cfg.local.vpn_dns_https);
                        }
                        label(ui, lang.text("Peer port"));
                        named(
                            ui.add(
                                egui::DragValue::new(&mut cfg.local.listen_port).range(1..=65535),
                            ),
                            lang.text("Peer port"),
                        );
                        ui.end_row();
                        label(ui, lang.text("Engine memory cap (MB)"));
                        named(
                            ui.add(
                                egui::DragValue::new(&mut cfg.local.memory_cap_mb)
                                    .range(64..=16384),
                            ),
                            lang.text("Engine memory cap (MB)"),
                        );
                        ui.end_row();
                        label(ui, lang.text("Engine binary"));
                        named(
                            ui.add(
                                egui::TextEdit::singleline(&mut cfg.local.binary)
                                    .hint_text(lang.text("auto-detect"))
                                    .desired_width(field_width),
                            ),
                            lang.text("Engine binary"),
                        );
                        ui.end_row();
                    }
                });
            if advanced {
                ui.weak(lang.text("Leave optional paths blank to disable them. Finish staged downloads before changing folders."));
                if cfg!(target_os = "linux") {
                    ui.checkbox(
                        &mut cfg.local.playback_audio,
                        lang.text("Prioritize playback when ALSA audio is active"),
                    );
                }
                if cfg!(windows) {
                    ui.weak(lang.text("Install VPN rules first. Both the adapter and an IP-based HTTPS DNS URL are required for protection."));
                }
                ui.checkbox(
                    &mut cfg.local.autostart,
                    lang.text("Start the engine when the app opens"),
                );
                ui.checkbox(
                    &mut cfg.local.automation,
                    "Run the saved local automation schedule",
                );
                ui.label("Create and validate the schedule in Automation before enabling it.");
            } else {
                ui.label(RichText::new(lang.text("Port, memory, engine detection, and autostart use their defaults. You can change them later in Settings.")).small());
            }
        }
        BackendMode::Remote => {
            if !advanced {
                ui.label(
                    RichText::new(lang.text("The remote TorrentNG server owns its transfers, storage, and files. Use its reachable HTTPS address and API token."))
                        .color(ui.visuals().weak_text_color()),
                );
            }
            if !cfg.remote.profile.is_empty() {
                ui.label(format!("{} · {}", cfg.remote.profile, cfg.remote.url));
                if ui.button("Use manual connection").clicked() {
                    cfg.remote.profile.clear();
                    cfg.remote.token.clear();
                }
                return;
            }
            egui::Grid::new(("remote", stacked))
                .num_columns(if stacked { 1 } else { 2 })
                .max_col_width(available)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    label(ui, lang.text("Server URL"));
                    named(
                        ui.add(
                            egui::TextEdit::singleline(&mut cfg.remote.url)
                                .hint_text("https://nas:8080")
                                .desired_width(field_width),
                        ),
                        lang.text("Server URL"),
                    );
                    ui.end_row();
                    label(ui, lang.text("API token"));
                    named(
                        ui.add(
                            egui::TextEdit::singleline(&mut cfg.remote.token)
                                .password(true)
                                .desired_width(field_width),
                        ),
                        lang.text("API token"),
                    );
                    ui.end_row();
                });
        }
    }
}

enum SetupAction {
    Practice,
    Continue,
}

fn setup_card(app: &mut App, ui: &mut egui::Ui, p: &Palette) {
    match setup_contents(&mut app.cfg, ui, p) {
        Some(SetupAction::Practice) => app.tools.practice(&app.cfg, ui.ctx()),
        Some(SetupAction::Continue) => {
            app.cfg.setup_done = true;
            app.save_config();
            app.connect(ui.ctx());
        }
        None => {}
    }
}

fn setup_contents(
    cfg: &mut crate::config::Config,
    ui: &mut egui::Ui,
    p: &Palette,
) -> Option<SetupAction> {
    let lang = cfg.language;
    let mut action = None;
    let narrow = ui.available_width() < 580.;
    let margin = if narrow { 10 } else { 24 };
    let width = (ui.available_width() - f32::from(margin) * 2. - 6.).clamp(150., 520.);
    ui.vertical_centered(|ui| {
        ui.add_space(if narrow || ui.available_height() < 480. {6.} else {ui.available_height()*0.12});
        Frame::new()
            .fill(p.panel)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(10)
            .inner_margin(Margin::same(margin))
            .show(ui, |ui| {
                ui.set_max_width(width);
                ui.label(
                    RichText::new(lang.text("Welcome to TorrentNG"))
                        .heading()
                        .color(p.text),
                );
                ui.label(RichText::new(lang.text("Choose whether this app runs its bundled engine or connects to a TorrentNG server.")).color(p.faint));
                ui.add_space(12.0);
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    connection_form(ui,cfg,false);
                    if follow_focus(ui.button(lang.text("Try a practice download…"))).clicked(){
                        action=Some(SetupAction::Practice);
                    }
                    ui.add_space(12.0);
                    if follow_focus(ui.add(
                        egui::Button::new(RichText::new(lang.text("Continue")).color(p.accent_text))
                            .fill(p.accent_soft),
                    )).clicked() {
                        action=Some(SetupAction::Continue);
                    }
                });
            });
    });
    action
}

fn connection_failure(app: &mut App, ui: &mut egui::Ui, p: &Palette, detail: &str) {
    let (title, settings_label) = if app.is_local() {
        (
            "Local TorrentNG engine did not start",
            "Open local engine settings",
        )
    } else {
        (
            "Could not connect to TorrentNG server",
            "Open server connection settings",
        )
    };
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.28);
            ui.label(RichText::new(title).heading().color(p.text));
            ui.add_space(6.0);
            ui.label(RichText::new(detail).color(p.faint));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(settings_label).clicked() {
                    open_settings(app);
                }
                if ui
                    .button(if app.is_local() {
                        "Start engine again"
                    } else {
                        "Retry connection"
                    })
                    .clicked()
                {
                    app.connect(ui.ctx());
                }
            });
        });
    });
}

fn toasts(app: &mut App, ctx: &egui::Context, p: &Palette) {
    if app.toasts.is_empty() {
        return;
    }
    egui::Area::new("toasts".into())
        .anchor(egui::Align2::RIGHT_BOTTOM, [-14.0, -40.0])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            for (msg, _) in &app.toasts {
                Frame::new()
                    .fill(p.surface2)
                    .stroke(Stroke::new(1.0_f32, p.border_strong))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(360.0);
                        ui.label(RichText::new(msg).color(p.text));
                    });
                ui.add_space(4.0);
            }
        });
}

fn rates_dialog(app: &mut App, ctx: &egui::Context) {
    let lang = app.cfg.language;
    let Some(mut rates) = app.rates.take() else {
        return;
    };
    let mut close = false;
    egui::Window::new(lang.text("Speed limits"))
        .collapsible(false)
        .show(ctx, |ui| {
            ui.checkbox(
                &mut rates.speed_limits_mode,
                lang.text("Use custom limits for all transfers"),
            );
            for (label, rate) in [
                (lang.text("Download"), &mut rates.download_limit),
                (lang.text("Upload"), &mut rates.upload_limit),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    let mut kib = *rate as f64 / 1024.0;
                    if ui
                        .add(
                            egui::DragValue::new(&mut kib)
                                .speed(8)
                                .range(0.0..=1e10)
                                .suffix(" KiB/s"),
                        )
                        .changed()
                    {
                        *rate = (kib * 1024.0).round() as i64;
                        rates.speed_limits_mode = true;
                    }
                });
            }
            ui.label("Zero follows server defaults. Individual limits still apply.");
            ui.horizontal(|ui| {
                if ui.button(lang.text("Save limits")).clicked() {
                    app.send(Command::SetRates(rates));
                    close = true;
                }
                if ui.button(lang.text("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if !close {
        app.rates = Some(rates);
    }
}

fn activity(app: &mut App, ctx: &egui::Context) {
    if !app.activity {
        return;
    }
    let mut open = true;
    egui::Window::new("Reviews & jobs").open(&mut open).default_width(500.).vscroll(true).show(ctx,|ui|{
        let state=app.journal.snapshot();
        ui.heading("Waiting for file selection");
        ui.label("Recovered items stay paused until you choose Start. Dismiss removes only this reminder.");
        if state.reviews.is_empty(){ui.label("No pending reviews.");}
        for h in state.reviews{
            ui.push_id(&h,|ui|ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(app.review.is_none(),egui::Button::new("Review")).clicked(){
                    app.open_review(h.clone());
                }
                if ui.add_enabled(app.review.is_none(),egui::Button::new("Dismiss")).clicked(){
                    if app.journal.update(|s|s.reviewed(&h)).is_err(){app.toast("Could not save progress.");}
                    app.review_start.remove(&h);
                }
                ui.label(&h);
            }));
        }
        for item in &app.source_results{ui.label(item);}
        ui.separator();
        ui.heading("Storage jobs");
        ui.label("Check an accepted move or removal before retrying. Only the last 100 job IDs are saved.");
        if state.jobs.is_empty(){ui.label("No receipts on this device.");}
        for id in state.jobs{
            ui.push_id(&id,|ui|ui.horizontal_wrapped(|ui|{
                if ui.button("Check status").clicked(){
                    app.job_states.insert(id.clone(),"Checking…".into());
                    app.send(Command::Job(id.clone()));
                }
                ui.monospace(&id);
                if let Some(s)=app.job_states.get(&id){ui.label(s);}
            }));
        }
    });
    app.activity = open;
}

fn review_dialog(app: &mut App, ctx: &egui::Context) {
    let lang = app.cfg.language;
    let Some(mut review) = app.review.take() else {
        return;
    };
    let mut close = false;
    let mut later = false;
    let mut save = false;
    egui::Window::new(lang.text("Choose files"))
        .collapsible(false)
        .default_width(510.0)
        .show(ctx, |ui| {
            ui.label(
                lang.text("Added paused. Closing this dialog leaves the torrent in your library."),
            );
            ui.label(format!(
                "{} pending · {}",
                app.journal.snapshot().reviews.len(),
                review.hash
            ));
            if review.files.is_empty() {
                ui.label(lang.text("Waiting for file names. No payload will start automatically."));
                if std::time::Instant::now() >= review.next_poll && app.conn == Conn::Online {
                    app.send(Command::Review(review.hash.clone()));
                    review.next_poll =
                        std::time::Instant::now() + std::time::Duration::from_secs(2);
                }
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            } else {
                named(
                    ui.add(
                        egui::TextEdit::singleline(&mut review.filter)
                            .hint_text(lang.text("Filter files")),
                    ),
                    lang.text("Filter files"),
                );
                let filter = review.filter.to_lowercase();
                let subfolders = crate::recovery::folders(&review.files, &review.folder, &filter);
                ui.horizontal_wrapped(|ui| {
                    if !review.folder.is_empty() && ui.button("Up one folder").clicked() {
                        review.folder = review
                            .folder
                            .trim_end_matches('/')
                            .rsplit_once('/')
                            .map_or_else(String::new, |(p, _)| format!("{p}/"));
                    }
                    egui::ComboBox::from_id_salt("folders")
                        .selected_text(if review.folder.is_empty() {
                            "All folders"
                        } else {
                            &review.folder
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut review.folder, String::new(), "All folders");
                            for (path, n) in subfolders {
                                ui.selectable_value(
                                    &mut review.folder,
                                    path.clone(),
                                    format!("{path} ({n})"),
                                );
                            }
                        });
                });
                let visible = review
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| {
                        crate::recovery::matches(&file.path, &review.folder, &filter)
                    })
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                ui.horizontal(|ui| {
                    for (label, priority) in [
                        (lang.text("Select matches"), 1),
                        (lang.text("Skip matches"), 0),
                    ] {
                        if ui.button(label).clicked() {
                            for &idx in &visible {
                                review.files[idx].priority = priority;
                            }
                        }
                    }
                });
                egui::ScrollArea::vertical().max_height(250.0).show_rows(
                    ui,
                    24.0,
                    visible.len(),
                    |ui, range| {
                        for &idx in &visible[range] {
                            let file = &mut review.files[idx];
                            ui.push_id(file.file_index, |ui| {
                                ui.horizontal(|ui| {
                                    let mut wanted = file.priority > 0;
                                    if named(
                                        ui.checkbox(&mut wanted, fmt::size(file.length)),
                                        &file.path,
                                    )
                                    .changed()
                                    {
                                        file.priority = u8::from(wanted);
                                    }
                                    ui.add(egui::Label::new(&file.path).truncate())
                                        .on_hover_text(&file.path);
                                });
                            });
                        }
                    },
                );
                let (count, size) = review
                    .files
                    .iter()
                    .filter(|f| f.priority > 0)
                    .fold((0usize, 0i64), |(n, s), f| {
                        (n + 1, s.saturating_add(f.length))
                    });
                ui.strong(format!("{count} selected · {}", fmt::size(size)));
                ui.label("Shared pieces can include some skipped bytes.");
                if ui
                    .add_enabled(
                        count > 0 && app.conn == Conn::Online,
                        egui::Button::new(if review.start {
                            lang.text("Start selected")
                        } else {
                            lang.text("Save selection")
                        }),
                    )
                    .clicked()
                {
                    save = true;
                }
            }
            if ui.button("Review later").clicked() {
                later = true;
            }
            if ui.button(lang.text("Leave paused")).clicked() {
                close = true;
            }
        });
    if save {
        app.send(Command::ApplySelection(
            review.hash,
            review.files,
            review.start,
        ));
    } else if close {
        app.finish_review(&review.hash);
    } else if !later {
        app.review = Some(review);
    }
}

#[cfg(test)]
mod language_tests {
    #[test]
    fn setup_traverses_both_directions_during_a_burst() {
        use egui::{Event, Key, Modifiers, RawInput};
        let ctx = egui::Context::default();
        let mut config = crate::config::Config {
            mode: BackendMode::Remote,
            ..Default::default()
        };
        let mut pending = crate::app::Navigation::default();
        let tab = |shift| Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
        };
        let mut frame = |events: Vec<Event>| {
            let mut input = RawInput {
                focused: true,
                events,
                ..Default::default()
            };
            pending.sequence_input(&mut input);
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    connection_form(ui, &mut config, false);
                    let _ = ui.button("practice");
                    let _ = ui.button("continue");
                });
            });
        };
        frame(vec![]);
        frame(vec![]);
        for _ in 0..5 {
            frame(vec![tab(false)]);
            frame(vec![]);
        }
        frame(vec![Event::Paste("private".into())]);
        frame(vec![
            tab(true),
            tab(false),
            tab(true),
            tab(false),
            tab(true),
        ]);
        for _ in 0..8 {
            frame(vec![]);
        }
        frame(vec![Event::Paste("address".into())]);
        assert_eq!(config.remote.token, "private");
        assert!(config.remote.url.contains("address"));
    }

    use super::*;

    #[test]
    #[cfg(any(
        feature = "linux-accessibility",
        target_os = "macos",
        target_os = "windows"
    ))]
    fn setup_exposes_named_fields_and_keeps_passwords_private() {
        use egui::accesskit::{Action, Role};
        for language in crate::locale::Language::ALL {
            for mode in [BackendMode::Local, BackendMode::Remote] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let mut config = crate::config::Config {
                    language,
                    mode,
                    ..Default::default()
                };
                config.remote.token = "secret-value-fixture".into();
                let mut render = || {
                    ctx.run(egui::RawInput::default(), |ctx| {
                        egui::CentralPanel::default()
                            .show(ctx, |ui| connection_form(ui, &mut config, true));
                    })
                };
                render();
                let tree = render().platform_output.accesskit_update.unwrap();
                assert!(!format!("{tree:?}").contains("secret-value-fixture"));
                for label in [
                    "This computer — run the bundled TorrentNG engine",
                    "Another machine — connect to a TorrentNG server",
                ] {
                    let radio = tree
                        .nodes
                        .iter()
                        .map(|(_, node)| node)
                        .find(|node| node.label() == Some(language.text(label)))
                        .expect("setup choice must have a stable accessible name");
                    assert_eq!(radio.role(), Role::RadioButton);
                    assert!(radio.supports_action(Action::Focus));
                }
                let expected = if mode == BackendMode::Remote {
                    ["Server URL", "API token"]
                } else {
                    ["Download folder", "Engine binary"]
                };
                for field in expected {
                    let node = tree
                        .nodes
                        .iter()
                        .map(|(_, n)| n)
                        .find(|n| n.label() == Some(language.text(field)))
                        .unwrap();
                    assert!(node.supports_action(Action::Focus));
                    assert_eq!(
                        node.role(),
                        if field == "API token" {
                            Role::PasswordInput
                        } else {
                            Role::TextInput
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn first_run_fits_narrow_screens_and_reveals_continue_with_tab() {
        for language in crate::locale::Language::ALL {
            for mode in [BackendMode::Local, BackendMode::Remote] {
                let ctx = egui::Context::default();
                let mut config = crate::config::Config {
                    language,
                    mode,
                    ..Default::default()
                };
                let mut frame = |key: Option<egui::Key>| {
                    let mut result = None;
                    let events = key
                        .map(|key| egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: Default::default(),
                        })
                        .into_iter()
                        .collect();
                    let _ = ctx.run(
                        egui::RawInput {
                            focused: true,
                            events,
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(320., 210.),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            ctx.style_mut(|style| {
                                style.scroll_animation = egui::style::ScrollAnimation::none()
                            });
                            let p = theme::palette(ctx);
                            egui::CentralPanel::default()
                                .frame(Frame::new())
                                .show(ctx, |ui| {
                                    let panel = egui::ScrollArea::vertical()
                                        .show(ui, |ui| setup_contents(&mut config, ui, &p));
                                    result = Some((
                                        panel.content_size,
                                        panel.inner_rect,
                                        panel.state.offset,
                                        panel.inner,
                                    ));
                                });
                        },
                    );
                    result.unwrap()
                };
                frame(None);
                frame(None);
                // The scroll region can itself participate in focus order.
                for _ in 0..12 {
                    frame(Some(egui::Key::Tab));
                    let (content, clip, offset, _) = frame(None);
                    if offset.y + clip.height() >= content.y - 16. {
                        break;
                    }
                }
                let (size, viewport, offset, _) = frame(None);
                assert!(
                    size.x <= viewport.width() + 1.,
                    "{language:?}/{mode:?}: {size:?} vs {viewport:?}"
                );
                assert!(
                    offset.y + viewport.height() >= size.y - 16.,
                    "{language:?}/{mode:?}: {offset:?} {size:?} {viewport:?}"
                );
                assert!(matches!(
                    frame(Some(egui::Key::Enter)).3,
                    Some(SetupAction::Continue)
                ));
            }
        }
    }

    #[test]
    fn connection_form_renders_at_large_scale_in_every_language() {
        for language in crate::locale::Language::ALL {
            for mode in [BackendMode::Local, BackendMode::Remote] {
                let ctx = egui::Context::default();
                ctx.set_zoom_factor(2.0);
                let mut config = crate::config::Config {
                    language,
                    mode,
                    ..Default::default()
                };
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(640., 480.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .show(ui, |ui| connection_form(ui, &mut config, true));
                        });
                    },
                );
                assert_eq!(config.mode, mode);
            }
        }
    }
}
