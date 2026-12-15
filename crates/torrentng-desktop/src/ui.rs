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

pub fn show(app: &mut App, ctx: &egui::Context) {
    app.tools.show(ctx);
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
            .show(ctx, |ui| setup_card(app, ui, &p));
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
            Conn::Connecting => notice(ui, &p, "Connecting…", None, true),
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
    review_dialog(app, ctx);
    rates_dialog(app, ctx);
    remove_dialog(app, ctx);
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
        cfg: app.cfg.clone(),
    });
}

// ---- toolbar ------------------------------------------------------------

fn toolbar(app: &mut App, ctx: &egui::Context, p: &Palette) {
    egui::TopBottomPanel::top("toolbar")
        .frame(panel_frame(p.surface, p))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let online = app.conn == Conn::Online;
                if ui
                    .add_enabled(
                        online,
                        egui::Button::new(RichText::new("+ Add").color(p.accent_text))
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
                    .add_enabled(online, egui::Button::new("Speed…"))
                    .clicked()
                {
                    app.send(Command::ReadRates);
                }
                let has = online && !app.selected.is_empty();
                ui.add_enabled_ui(has, |ui| {
                    if ui.button("▶ Start").clicked() {
                        app.act("start");
                    }
                    if ui.button("⏹ Stop").clicked() {
                        app.act("stop");
                    }
                    ui.menu_button("Queue", |ui| {
                        for (name, direction) in [
                            ("Move to top", "top"),
                            ("Move up", "up"),
                            ("Move down", "down"),
                            ("Move to bottom", "bottom"),
                        ] {
                            if ui.button(name).clicked() {
                                app.send(Command::Order(app.selected_hashes(), direction));
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Recheck").clicked() {
                        app.act("recheck");
                    }
                    if ui.button("Reannounce").clicked() {
                        app.act("reannounce");
                    }
                    if ui
                        .button(RichText::new("Remove…").color(p.danger))
                        .clicked()
                    {
                        app.ask_remove();
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("⚙").on_hover_text("Settings").clicked() {
                        open_settings(app);
                    }
                    if ui
                        .button("Tools…")
                        .on_hover_text("Library, server and recovery tools")
                        .clicked()
                    {
                        app.tools.open(
                            &app.cfg,
                            app.selected.first().filter(|_| app.selected.len() == 1),
                        );
                    }
                    let mut d = app.cfg.show_detail;
                    if ui
                        .toggle_value(&mut d, "Details")
                        .on_hover_text("Show or hide the detail dock")
                        .changed()
                    {
                        app.cfg.show_detail = d;
                        app.save_config();
                    }
                    let mut s = app.cfg.show_sidebar;
                    if ui
                        .toggle_value(&mut s, "Filters")
                        .on_hover_text("Show or hide the status filters")
                        .changed()
                    {
                        app.cfg.show_sidebar = s;
                        app.save_config();
                    }
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut app.search)
                            .hint_text("Search name or hash…  (Ctrl+F)")
                            .desired_width(172.0),
                    );
                    if std::mem::take(&mut app.focus_search) {
                        resp.request_focus();
                    }
                });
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
    egui::SidePanel::left("sidebar")
        .resizable(true)
        .default_width(176.0)
        .width_range(130.0..=320.0)
        .frame(panel_frame(p.panel, p))
        .show(ctx, |ui| {
            ui.label(RichText::new("STATUS").small().strong().color(p.faint));
            ui.add_space(4.0);
            let current = app.view.spec.status.clone();
            for (label, key) in STATUS_FILTERS {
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
    if app.view.loaded && app.view.total == 0 {
        let filtered = !app.view.spec.status.is_empty() || !app.view.spec.filter.trim().is_empty();
        if filtered {
            notice(ui, p, "No torrents match the current filters.", None, false);
        } else {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 3.0).max(12.0));
                ui.heading("Start your first download");
                ui.label("Drop a torrent file here, or paste a link in Add.");
                if ui.button("Open a torrent or paste a magnet…").clicked() {
                    app.add = Some(AddDialog {
                        start: true,
                        ..Default::default()
                    });
                }
                ui.label("Finished downloads can keep sharing until you stop them.");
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
                        "Name",
                        Some(SortKey::Name),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| header_cell(ui, "Status", None, spec, &mut sort_click, p.accent));
                h.col(|ui| {
                    header_cell(
                        ui,
                        "Size",
                        Some(SortKey::Size),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        "Progress",
                        Some(SortKey::Progress),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| header_cell(ui, "Down", None, spec, &mut sort_click, p.accent));
                h.col(|ui| header_cell(ui, "Up", None, spec, &mut sort_click, p.accent));
                h.col(|ui| header_cell(ui, "ETA", None, spec, &mut sort_click, p.accent));
                h.col(|ui| header_cell(ui, "Seeds", None, spec, &mut sort_click, p.accent));
                h.col(|ui| header_cell(ui, "Peers", None, spec, &mut sort_click, p.accent));
                h.col(|ui| {
                    header_cell(
                        ui,
                        "Ratio",
                        Some(SortKey::Ratio),
                        spec,
                        &mut sort_click,
                        p.accent,
                    )
                });
                h.col(|ui| {
                    header_cell(
                        ui,
                        "Added",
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
                        &mut menu,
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
                            ("Start", MenuAction::Start),
                            ("Stop", MenuAction::Stop),
                            ("Recheck", MenuAction::Recheck),
                            ("Reannounce", MenuAction::Reannounce),
                            ("Copy info hash", MenuAction::CopyHash),
                            ("Remove…", MenuAction::Remove),
                        ] {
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
    _menu: &mut Option<MenuAction>,
) {
    let t = &r.t;
    let st = model::status(t);
    row.set_selected(is_selected);
    row.col(|ui| {
        let mut checked = is_selected;
        if ui.checkbox(&mut checked, "").changed() {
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
        let text = RichText::new(st.label()).color(status_color(st, p));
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
    egui::TopBottomPanel::bottom("detail")
        .resizable(true)
        .default_height(240.0)
        .height_range(110.0..=600.0)
        .frame(panel_frame(p.panel, p))
        .show(ctx, |ui| {
            // Panels size to content; keep the dock usable when it only says "select a torrent".
            ui.set_min_height(200.0);
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (DetailTab::General, "General"),
                    (DetailTab::Files, "Files"),
                    (DetailTab::Trackers, "Trackers"),
                ] {
                    ui.selectable_value(&mut app.detail_tab, tab, label);
                }
                if let Some(detail) = app.detail.as_ref().filter(|d| {
                    app.selected.len() == 1 && app.selected.contains(&d.summary.info_hash)
                }) {
                    if ui.button("Edit…").clicked() {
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
                    ui.label(RichText::new("Loading…").color(p.faint));
                });
                return;
            };
            match app.detail_tab {
                DetailTab::General => {
                    if app.is_local() && ui.button("Open download folder").clicked() {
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
                        if ui.button("Copy location").clicked() {
                            ctx.copy_text(d.summary.save_path.clone());
                        }
                        if !d.is_private && ui.button("Copy public magnet").clicked() {
                            let hash = &d.summary.info_hash;
                            let topic = if hash.len() == 64 {
                                format!("btmh:1220{hash}")
                            } else {
                                format!("btih:{hash}")
                            };
                            ctx.copy_text(format!("magnet:?xt=urn:{topic}"));
                        }
                        if ui.button("Check transfer").clicked() {
                            app.send(Command::Diagnose(d.summary.info_hash.clone()));
                        }
                    });
                    if let Some(message) = &app.diagnosis {
                        ui.label(message);
                    }
                    detail_general(ui, &d, p);
                }
                DetailTab::Files => detail_files(ui, &d, p, app),
                DetailTab::Trackers => detail_trackers(ui, &d, p),
            }
        });
}

fn kv(ui: &mut egui::Ui, p: &Palette, k: &str, v: impl Into<String>) {
    ui.label(RichText::new(k).color(p.faint));
    ui.label(v.into());
    ui.end_row();
}

fn detail_general(ui: &mut egui::Ui, d: &model::TorrentDetail, p: &Palette) {
    let s = &d.summary;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("general")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    kv(ui, p, "Name", s.name.clone());
                    kv(ui, p, "Info hash", s.info_hash.clone());
                    let selected = model::selection_progress(&d.files);
                    let status = model::status(s);
                    let partial = selected
                        .as_ref()
                        .is_some_and(|p| p.verified.is_some_and(|done| done < p.total));
                    kv(
                        ui,
                        p,
                        "Status",
                        if status == model::Status::Seeding && partial {
                            "Sharing selected files"
                        } else {
                            status.label()
                        },
                    );
                    if let Some(files) = selected {
                        let fraction = |done: Option<i64>, size| {
                            format!(
                                "{} of {}",
                                done.map(fmt::size).unwrap_or_else(|| "Unknown".into()),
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
                        kv(ui, p, "Size", fmt::size(s.total_length));
                        kv(
                            ui,
                            p,
                            "Progress",
                            format!("{:.2}%", model::progress(s) * 100.0),
                        );
                    }
                    kv(ui, p, "Remaining", fmt::size(s.amount_left));
                    kv(ui, p, "Uploaded", fmt::size(s.uploaded));
                    kv(ui, p, "Ratio", format!("{:.3}", s.ratio));
                    kv(
                        ui,
                        p,
                        "Peers / seeds",
                        format!("{} / {}", s.num_peers, s.num_seeds),
                    );
                    kv(ui, p, "Save path", s.save_path.clone());
                    kv(
                        ui,
                        p,
                        "Category",
                        s.category.clone().unwrap_or_else(|| "—".into()),
                    );
                    kv(
                        ui,
                        p,
                        "Tags",
                        if s.tags.is_empty() {
                            "—".into()
                        } else {
                            s.tags.join(", ")
                        },
                    );
                    kv(ui, p, "Added", fmt::date(s.added_at));
                    kv(
                        ui,
                        p,
                        "Completed",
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
                            "Finalizing",
                            "Waiting for storage to confirm the data is on disk",
                        );
                    }
                });
        });
}

fn detail_files(ui: &mut egui::Ui, d: &model::TorrentDetail, p: &Palette, app: &App) {
    TableBuilder::new(ui)
        .striped(true)
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(Column::exact(96.0))
        .column(Column::exact(76.0))
        .column(Column::exact(100.0))
        .header(22.0, |mut h| {
            h.col(|ui| {
                ui.label(RichText::new("Path").strong());
            });
            h.col(|ui| {
                ui.label(RichText::new("Size").strong());
            });
            h.col(|ui| {
                ui.label(RichText::new("Verified").strong());
            });
            h.col(|ui| {
                ui.label(RichText::new("Priority").strong());
            });
        })
        .body(|body| {
            body.rows(20.0, d.files.len(), |mut row| {
                let f = &d.files[row.index()];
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
                    let mut priority = f.priority;
                    egui::ComboBox::from_id_salt((&d.summary.info_hash, f.file_index))
                        .width(88.0)
                        .selected_text(match priority {
                            0 => "Skip",
                            2 => "High",
                            _ => "Normal",
                        })
                        .show_ui(ui, |ui| {
                            for (value, label) in [(0, "Skip"), (1, "Normal"), (2, "High")] {
                                ui.selectable_value(&mut priority, value, label);
                            }
                        });
                    if priority != f.priority {
                        app.send(Command::FilePriority {
                            hash: d.summary.info_hash.clone(),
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
    egui::TopBottomPanel::bottom("status")
        .frame(panel_frame(p.surface, p))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (color, text) = match &app.conn {
                    Conn::Online => (
                        p.success,
                        if app.is_local() {
                            "Local engine"
                        } else {
                            "TorrentNG server authenticated"
                        }
                        .to_owned(),
                    ),
                    Conn::Starting | Conn::Connecting => (p.warning, "Connecting…".to_owned()),
                    Conn::Offline(_) => (p.warning, "Offline — retrying".to_owned()),
                    Conn::AuthFailed => (p.danger, "Authentication failed".to_owned()),
                    Conn::Failed(_) | Conn::Setup => (p.danger, "Not connected".to_owned()),
                };
                let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, color);
                ui.label(RichText::new(text).color(p.muted));
                if app.conn == Conn::Online
                    && app.is_local()
                    && ui.small_button("Stop engine").clicked()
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
    let Some(mut dlg) = app.add.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new("Add torrent")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(460.0)
        .show(ctx, |ui| {
            ui.label("Magnet links or torrent URLs (one per line)");
            ui.add(
                egui::TextEdit::multiline(&mut dlg.text)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("magnet:?xt=urn:btih:…"),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Choose .torrent files…").clicked() {
                    app.open_add_file_picker(ctx);
                }
                ui.label(format!("{} files staged", dlg.files.len()));
            });
            egui::ScrollArea::vertical()
                .max_height(135.0)
                .show(ui, |ui| {
                    dlg.files.retain(|(name, bytes)| {
                        !ui.horizontal(|ui| {
                            let remove = ui.small_button("Remove").clicked();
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
                ui.label("Save to (on the engine's machine)");
                if app.is_local() && ui.button("Browse…").clicked() {
                    app.choose_folder(ctx);
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut dlg.save_path)
                    .desired_width(f32::INFINITY)
                    .hint_text("engine default"),
            );
            ui.checkbox(&mut dlg.start, "Start immediately");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let can = app.conn == Conn::Online
                    && (!dlg.text.trim().is_empty() || !dlg.files.is_empty());
                if ui
                    .add_enabled(can, egui::Button::new("Add").fill(p.accent_soft))
                    .clicked()
                {
                    flow = Flow::Submit;
                }
                let count =
                    dlg.files.len() + dlg.text.lines().filter(|s| !s.trim().is_empty()).count();
                if can && count == 1 && app.review.is_none() && ui.button("Choose files…").clicked()
                {
                    let source = match dlg.files.pop() {
                        Some((name, bytes)) => crate::api::AddSource::File { name, bytes },
                        None => crate::api::AddSource::Magnet(dlg.text.trim().to_owned()),
                    };
                    app.send(Command::Stage(source, dlg.save_path.clone(), dlg.start));
                    flow = Flow::Cancel;
                }
                if ui.button("Cancel").clicked() {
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
    let Some(mut dlg) = app.remove.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new("Remove torrents")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(format!(
                "Remove {} torrent(s) from the engine?",
                dlg.hashes.len()
            ));
            egui::ScrollArea::vertical().max_height(110.0).show(ui,|ui|{
                for name in &dlg.names{ ui.add(egui::Label::new(name).wrap()); }
            });
            if let Some(deadline)=dlg.deadline{
                let left=deadline.saturating_duration_since(std::time::Instant::now());
                ui.label(format!("Keeping files. Removing entries in {} s.",left.as_secs_f32().ceil()));
                if ui.button("Undo").clicked() || app.conn!=Conn::Online {flow=Flow::Cancel;}
                else if left.is_zero(){flow=Flow::Submit;}
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            let allowed=dlg.impact.as_ref().is_some_and(|i|i.can_delete());
            if dlg.checking {ui.label("Checking file ownership…");}
            else if let Some(impact)=&dlg.impact{
                if !allowed {ui.label("Shared files protected. Only the library entries can be removed.");}
                else if let Some(bytes)=impact.estimated_reclaim_bytes{
                    ui.label(format!("Estimated space recovered if deleted: {}",fmt::size(bytes.min(i64::MAX as u64) as i64)));
                    ui.small(format!("Excludes {} hardlinked and {} unmeasured files. Snapshots may reduce savings.",impact.linked_files,impact.unmeasured_files));
                }else{ui.label("Space recovered is unknown on this file system.");}
            }else{ui.label("Ownership check unavailable. Files will stay on disk.");}
            ui.add_enabled(allowed,egui::Checkbox::new(&mut dlg.delete_files,"Also permanently delete downloaded files"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(app.conn==Conn::Online,egui::Button::new(if dlg.delete_files{"Delete files permanently"}else{"Remove and keep files"})).clicked(){
                    if dlg.delete_files&&allowed{flow=Flow::Submit;}
                    else {dlg.delete_files=false;dlg.deadline=Some(std::time::Instant::now()+std::time::Duration::from_secs(8));}
                }
                if ui.button("Cancel").clicked() {flow=Flow::Cancel;}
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
    let Some(mut draft) = app.settings.take() else {
        return;
    };
    let mut flow = Flow::Keep;
    egui::Window::new("Settings")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(480.0)
        .show(ctx, |ui| {
            ui.label(format!("TorrentNG Desktop {}", rt_api_model::BUILD_VERSION));
            connection_form(ui, &mut draft.cfg, true);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Theme");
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
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    flow = Flow::Submit;
                }
                if ui.button("Cancel").clicked() {
                    flow = Flow::Cancel;
                }
            });
        });
    match flow {
        Flow::Keep => app.settings = Some(draft),
        Flow::Submit => {
            let reconnect = draft.cfg.mode != app.cfg.mode
                || draft.cfg.local != app.cfg.local
                || draft.cfg.remote != app.cfg.remote;
            app.cfg = draft.cfg;
            app.cfg.setup_done = true;
            app.save_config();
            theme::apply(ctx, app.cfg.theme);
            if reconnect {
                app.connect(ctx);
            }
        }
        Flow::Cancel => theme::apply(ctx, app.cfg.theme),
    }
}

/// Connection fields shared by first-run setup and Settings.
fn connection_form(ui: &mut egui::Ui, cfg: &mut crate::config::Config, advanced: bool) {
    ui.label(RichText::new("Backend").strong());
    ui.radio_value(
        &mut cfg.mode,
        BackendMode::Local,
        "This computer — run the bundled TorrentNG engine",
    );
    ui.radio_value(
        &mut cfg.mode,
        BackendMode::Remote,
        "Another machine — connect to a TorrentNG server",
    );
    ui.add_space(6.0);
    match cfg.mode {
        BackendMode::Local => {
            if !advanced {
                ui.label(
                    RichText::new(format!(
                        "Finished downloads stay on this computer. The local engine will save them to {}.",
                        if cfg.local.download_dir.trim().is_empty() {
                            crate::config::default_download_dir().display().to_string()
                        } else {
                            cfg.local.download_dir.trim().to_owned()
                        }
                    ))
                    .color(ui.visuals().weak_text_color()),
                );
            }
            egui::Grid::new("local")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Download folder");
                    ui.add(
                        egui::TextEdit::singleline(&mut cfg.local.download_dir)
                            .hint_text(crate::config::default_download_dir().display().to_string())
                            .desired_width(280.0),
                    );
                    ui.end_row();
                    if advanced {
                        ui.label("Peer port");
                        ui.add(egui::DragValue::new(&mut cfg.local.listen_port).range(1..=65535));
                        ui.end_row();
                        ui.label("Engine memory cap (MB)");
                        ui.add(
                            egui::DragValue::new(&mut cfg.local.memory_cap_mb).range(64..=16384),
                        );
                        ui.end_row();
                        ui.label("Engine binary");
                        ui.add(
                            egui::TextEdit::singleline(&mut cfg.local.binary)
                                .hint_text("auto-detect")
                                .desired_width(280.0),
                        );
                        ui.end_row();
                    }
                });
            if advanced {
                ui.checkbox(
                    &mut cfg.local.autostart,
                    "Start the engine when the app opens",
                );
            } else {
                ui.label(RichText::new("Port, memory, engine detection, and autostart use their defaults. You can change them later in Settings.").small());
            }
        }
        BackendMode::Remote => {
            if !advanced {
                ui.label(
                    RichText::new("The remote TorrentNG server owns its transfers, storage, and files. Use its reachable HTTPS address and API token.")
                        .color(ui.visuals().weak_text_color()),
                );
            }
            egui::Grid::new("remote")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Server URL");
                    ui.add(
                        egui::TextEdit::singleline(&mut cfg.remote.url)
                            .hint_text("https://nas:8080")
                            .desired_width(280.0),
                    );
                    ui.end_row();
                    ui.label("API token");
                    ui.add(
                        egui::TextEdit::singleline(&mut cfg.remote.token)
                            .password(true)
                            .desired_width(280.0),
                    );
                    ui.end_row();
                });
        }
    }
}

fn setup_card(app: &mut App, ui: &mut egui::Ui, p: &Palette) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.12);
        Frame::new()
            .fill(p.panel)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(10)
            .inner_margin(Margin::same(24))
            .show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(
                    RichText::new("Welcome to TorrentNG")
                        .heading()
                        .color(p.text),
                );
                ui.label(RichText::new("Choose whether this app runs its bundled engine or connects to a TorrentNG server.").color(p.faint));
                ui.add_space(12.0);
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    let mut cfg = app.cfg.clone();
                    connection_form(ui, &mut cfg, false);
                    if ui.button("Try a practice download…").clicked(){
                        app.tools.open(&cfg,None);
                    }
                    app.cfg = cfg;
                    ui.add_space(12.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Continue").color(p.accent_text))
                                .fill(p.accent_soft),
                        )
                        .clicked()
                    {
                        app.cfg.setup_done = true;
                        app.save_config();
                        app.connect(ui.ctx());
                    }
                });
            });
    });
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
    let Some(mut rates) = app.rates.take() else {
        return;
    };
    let mut close = false;
    egui::Window::new("Speed limits")
        .collapsible(false)
        .show(ctx, |ui| {
            ui.checkbox(
                &mut rates.speed_limits_mode,
                "Use custom limits for all transfers",
            );
            for (label, rate) in [
                ("Download", &mut rates.download_limit),
                ("Upload", &mut rates.upload_limit),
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
                if ui.button("Save limits").clicked() {
                    app.send(Command::SetRates(rates));
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
    if !close {
        app.rates = Some(rates);
    }
}

fn review_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mut review) = app.review.take() else {
        return;
    };
    let mut close = false;
    let mut save = false;
    egui::Window::new("Choose files")
        .collapsible(false)
        .default_width(510.0)
        .show(ctx, |ui| {
            ui.label("Added paused. Closing this dialog leaves the torrent in your library.");
            if review.files.is_empty() {
                ui.label("Waiting for file names. No payload will start automatically.");
                if std::time::Instant::now() >= review.next_poll && app.conn == Conn::Online {
                    app.send(Command::Review(review.hash.clone()));
                    review.next_poll =
                        std::time::Instant::now() + std::time::Duration::from_secs(2);
                }
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            } else {
                ui.add(egui::TextEdit::singleline(&mut review.filter).hint_text("Filter files"));
                let filter = review.filter.to_lowercase();
                let visible = review
                    .files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| {
                        filter.is_empty() || file.path.to_lowercase().contains(&filter)
                    })
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                ui.horizontal(|ui| {
                    for (label, priority) in [("Select matches", 1), ("Skip matches", 0)] {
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
                                    if ui.checkbox(&mut wanted, fmt::size(file.length)).changed() {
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
                            "Start selected"
                        } else {
                            "Save selection"
                        }),
                    )
                    .clicked()
                {
                    save = true;
                }
            }
            if ui.button("Leave paused").clicked() {
                close = true;
            }
        });
    if save {
        app.send(Command::ApplySelection(
            review.hash,
            review.files,
            review.start,
        ));
    } else if !close {
        app.review = Some(review);
    }
}
