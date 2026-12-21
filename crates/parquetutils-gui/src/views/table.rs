use egui_extras::{Column, TableBuilder};
use parquetutils_core::viewer::TableWindow;

use crate::app::{MainTab, ParquetUtilsApp};
use crate::theme::{self, FontSettings, TLogTPalette};

#[derive(Debug, Clone)]
pub struct SelectedCell {
    pub col_name: String,
    pub row_global: u64,
    pub value: String,
}

pub fn show_data_viewer(ui: &mut egui::Ui, app: &mut ParquetUtilsApp) {
    let p = app.palette();
    let font_settings = app.font_settings;
    let Some(idx) = app.active_file_idx else {
        show_welcome_screen(ui, app, &p);
        return;
    };

    let mut trigger_fetch = false;
    let mut clear_filter = false;
    let clicked_sort: Option<String>;
    let selected_cell: Option<SelectedCell>;

    {
        let file = &mut app.files[idx];

        theme::card_frame(&p)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

                // Riga 1: filtro SQL
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Filtro SQL:")
                            .color(p.text_muted)
                            .strong(),
                    );
                    let has_reset = !file.filter_input.is_empty() || file.sort_col.is_some();
                    let btn_reserve = if has_reset { 170.0 } else { 100.0 };
                    let filter_w = (ui.available_width() - btn_reserve).clamp(180.0, 560.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut file.filter_input)
                            .hint_text("es. amount > 100 AND country = 'IT'")
                            .desired_width(filter_w),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        file.offset = 0;
                        trigger_fetch = true;
                    }
                    if ui.add(theme::primary_button("Applica", &p)).clicked() {
                        file.offset = 0;
                        trigger_fetch = true;
                    }
                    if has_reset && ui.button("Reset").clicked() {
                        clear_filter = true;
                    }
                });

                ui.add_space(4.0);

                // Riga 2: paginazione + righe/pagina a sinistra, riepilogo intervallo a destra
                let shown_end = file.window.offset + file.window.rows.len() as u64;
                let total_lbl = file
                    .window
                    .total_rows
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "?".into());
                let range_text = format!(
                    "{}..{} / {}{}",
                    if file.window.rows.is_empty() {
                        0
                    } else {
                        file.window.offset + 1
                    },
                    shown_end,
                    total_lbl,
                    if file.is_filtered {
                        " (filtrato/ordinato)"
                    } else {
                        ""
                    }
                );

                egui::Sides::new().shrink_right().show(
                    ui,
                    |ui| {
                        let can_prev = file.offset > 0;
                        let can_next = if let Some(total) = file.window.total_rows {
                            file.offset + (file.page_size as u64) < total
                        } else {
                            file.window.rows.len() == file.page_size
                        };

                        if ui
                            .add_enabled(can_prev, egui::Button::new("<<"))
                            .on_hover_text("Prima pagina")
                            .clicked()
                        {
                            file.offset = 0;
                            trigger_fetch = true;
                        }
                        if ui
                            .add_enabled(can_prev, egui::Button::new("<"))
                            .on_hover_text("Pagina precedente")
                            .clicked()
                        {
                            file.offset = file.offset.saturating_sub(file.page_size as u64);
                            trigger_fetch = true;
                        }

                        ui.label(egui::RichText::new("Riga:").color(p.text_muted));
                        let goto_resp = ui.add(
                            egui::TextEdit::singleline(&mut file.goto_row_input)
                                .desired_width(76.0),
                        );
                        if goto_resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && let Ok(target) = file.goto_row_input.trim().parse::<u64>()
                        {
                            file.offset = target;
                            trigger_fetch = true;
                        }
                        if ui.button("Vai").clicked()
                            && let Ok(target) = file.goto_row_input.trim().parse::<u64>()
                        {
                            file.offset = target;
                            trigger_fetch = true;
                        }

                        if ui
                            .add_enabled(can_next, egui::Button::new(">"))
                            .on_hover_text("Pagina successiva")
                            .clicked()
                        {
                            file.offset += file.page_size as u64;
                            trigger_fetch = true;
                        }
                        if let Some(total) = file.window.total_rows
                            && ui
                                .add_enabled(can_next, egui::Button::new(">>"))
                                .on_hover_text("Ultima pagina")
                                .clicked()
                        {
                            file.offset = total.saturating_sub(file.page_size as u64);
                            trigger_fetch = true;
                        }

                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        ui.label(egui::RichText::new("Righe/pag:").color(p.text_muted));
                        egui::ComboBox::from_id_salt("page_size_combo")
                            .width(72.0)
                            .selected_text(file.page_size.to_string())
                            .show_ui(ui, |ui| {
                                for sz in [100usize, 200, 500, 1000] {
                                    if ui
                                        .selectable_value(&mut file.page_size, sz, sz.to_string())
                                        .changed()
                                    {
                                        trigger_fetch = true;
                                    }
                                }
                            });
                    },
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&range_text).small().color(p.text_muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&range_text);
                    },
                );
            });

        if clear_filter {
            file.filter_input.clear();
            file.sort_col = None;
            file.offset = 0;
            trigger_fetch = true;
        }

        ui.add_space(6.0);

        let inspector_text_h = (font_settings.view_size * 4.5).max(68.0);
        let inspector_reserve = inspector_text_h + font_settings.ui_size * 2.4 + 34.0;
        let table_height = if file.selected_cell.is_some() {
            (ui.available_height() - inspector_reserve).max(160.0)
        } else {
            ui.available_height()
        };

        let sort_ref = file.sort_col.as_ref().map(|(c, a)| (c.as_str(), *a));
        let (sort_click, cell_click) = render_window_grid(
            ui,
            "data_viewer_grid",
            &file.window,
            table_height,
            sort_ref,
            &p,
            font_settings,
        );
        clicked_sort = sort_click;
        selected_cell = cell_click;
    }

    if let Some(col_name) = clicked_sort {
        let file = &mut app.files[idx];
        file.sort_col = match &file.sort_col {
            Some((prev, true)) if prev == &col_name => Some((col_name, false)),
            Some((prev, false)) if prev == &col_name => None,
            _ => Some((col_name, true)),
        };
        file.offset = 0;
        trigger_fetch = true;
    }

    if let Some(cell) = selected_cell {
        app.files[idx].selected_cell = Some(cell);
    }

    if let Some(cell) = app.files[idx].selected_cell.clone() {
        let inspector_text_h = (font_settings.view_size * 4.5).max(68.0);
        ui.add_space(6.0);
        theme::card_frame(&p)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                egui::Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "Ispettore cella — {} @ riga {}",
                                    cell.col_name, cell.row_global
                                ))
                                .color(p.brand_navy)
                                .strong(),
                            )
                            .truncate(),
                        );
                    },
                    |ui| {
                        if ui.button("Chiudi").clicked() {
                            app.files[idx].selected_cell = None;
                        }
                        if ui.button("Copia valore").clicked() {
                            ui.ctx().copy_text(cell.value.clone());
                        }
                    },
                );
                ui.add_space(4.0);
                let mut text = cell.value;
                egui::ScrollArea::vertical()
                    .id_salt("cell_inspector_scroll")
                    .max_height(inspector_text_h)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(3),
                        );
                    });
            });
    }

    if trigger_fetch {
        app.request_active_window();
    }
}

fn show_welcome_screen(ui: &mut egui::Ui, app: &mut ParquetUtilsApp, p: &TLogTPalette) {
    let avail = ui.available_size();
    let card_w = (app.font_settings.ui_size * 36.0).clamp(420.0, (avail.x - 24.0).max(280.0));
    let est_h = app.font_settings.ui_size * 11.5 + 80.0;
    let top_pad = ((avail.y - est_h) * 0.40).max(16.0);

    ui.add_space(top_pad);
    ui.vertical_centered(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(card_w, 0.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                theme::card_frame(p)
                    .inner_margin(egui::Margin::same(24))
                    .show(ui, |ui| {
                        ui.set_width((card_w - 48.0).max(220.0));
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("ParquetUtils")
                                    .color(p.brand_navy)
                                    .size(app.font_settings.ui_size + 8.0)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "Lettore ad alte prestazioni, Console SQL, Convertitore CSV ↔ Parquet e Merge multi-file",
                                )
                                .color(p.text_muted),
                            );
                            ui.add_space(16.0);

                            let row_id = ui.scope_id().with("welcome_btns_w");
                            let prev_w = ui.ctx().data(|d| d.get_temp::<f32>(row_id));
                            let left_pad = prev_w
                                .map(|w| ((ui.available_width() - w) * 0.5).max(0.0))
                                .unwrap_or(0.0);
                            ui.horizontal(|ui| {
                                if left_pad > 0.0 {
                                    ui.add_space(left_pad);
                                }
                                let start_x = ui.cursor().left();
                                if ui
                                    .add(theme::primary_button("+ Apri Parquet o CSV...", p))
                                    .clicked()
                                    && let Some(paths) = app.pick_multiple_files(
                                        "Apri file Parquet o CSV",
                                        &["parquet", "csv", "tsv"],
                                    )
                                {
                                    app.open_paths(paths);
                                }
                                if ui.button("Converti / Unisci").clicked() {
                                    app.active_tab = MainTab::Tools;
                                }
                                if ui.button("Console SQL").clicked() {
                                    app.active_tab = MainTab::Sql;
                                }
                                let used_w = (ui.cursor().left()
                                    - ui.spacing().item_spacing.x
                                    - start_x)
                                    .max(0.0);
                                ui.ctx().data_mut(|d| d.insert_temp(row_id, used_w));
                                if prev_w.is_none() {
                                    ui.ctx().request_repaint();
                                }
                            });

                            ui.add_space(10.0);
                            ui.label(
                                egui::RichText::new(
                                    "Suggerimento: puoi anche trascinare i file direttamente nella finestra.",
                                )
                                .small()
                                .color(p.text_muted),
                            );
                        });
                    });
            },
        );
    });
}

/// Shared virtualized table grid for both Data Viewer and SQL Console results.
/// Returns `(clicked_header_column_name, clicked_cell)`.
pub fn render_window_grid(
    ui: &mut egui::Ui,
    id_salt: &str,
    window: &TableWindow,
    max_height: f32,
    active_sort: Option<(&str, bool)>,
    p: &TLogTPalette,
    fonts: FontSettings,
) -> (Option<String>, Option<SelectedCell>) {
    let mut clicked_col = None;
    let mut clicked_cell = None;
    let num_cols = window.schema.fields().len();
    if num_cols == 0 {
        ui.label(egui::RichText::new("Nessuna colonna visibile.").color(p.text_muted));
        return (None, None);
    }

    let header_h = (fonts.ui_size * 1.85).max(24.0);
    let row_h = (fonts.view_size * 1.65).max(21.0);
    let body_scroll_h = (max_height - header_h - 28.0).max(80.0);

    theme::card_frame(p)
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt((id_salt, "hscroll"))
                .show(ui, |ui| {
                    let mut builder = TableBuilder::new(ui)
                        .id_salt((id_salt, "table"))
                        .striped(true)
                        .resizable(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .max_scroll_height(body_scroll_h)
                        .column(Column::initial(64.0).resizable(true).clip(true));

                    for _ in 0..num_cols {
                        builder = builder.column(Column::initial(150.0).resizable(true).clip(true));
                    }

                    builder
                        .header(header_h, |mut header| {
                            header.col(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("#").color(p.text_muted).strong(),
                                        );
                                    },
                                );
                            });
                            for field in window.schema.fields() {
                                header.col(|ui| {
                                    let (suffix, color) = match active_sort {
                                        Some((name, true)) if name == field.name() => {
                                            (" ▲", p.accent)
                                        }
                                        Some((name, false)) if name == field.name() => {
                                            (" ▼", p.accent)
                                        }
                                        _ => ("", p.brand_navy),
                                    };
                                    let label = format!("{}{suffix}", field.name());
                                    if ui
                                        .add(
                                            egui::Label::new(
                                                egui::RichText::new(label).color(color).strong(),
                                            )
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(format!(
                                            "{}\nTipo: {}\nClic per ordinare",
                                            field.name(),
                                            field.data_type()
                                        ))
                                        .clicked()
                                    {
                                        clicked_col = Some(field.name().clone());
                                    }
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(row_h, window.rows.len(), |mut row| {
                                let r_idx = row.index();
                                let global_row = window.offset + r_idx as u64 + 1;
                                row.col(|ui| {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(global_row.to_string())
                                                    .color(p.text_muted)
                                                    .monospace(),
                                            );
                                        },
                                    );
                                });
                                let row_cells = &window.rows[r_idx];
                                for (c_idx, cell_text) in row_cells.iter().enumerate() {
                                    row.col(|ui| {
                                        let is_null = cell_text == "NULL";
                                        let rt = if is_null {
                                            egui::RichText::new("NULL")
                                                .color(p.text_muted)
                                                .italics()
                                                .monospace()
                                        } else {
                                            egui::RichText::new(cell_text).monospace()
                                        };
                                        if ui
                                            .add(
                                                egui::Label::new(rt)
                                                    .truncate()
                                                    .sense(egui::Sense::click()),
                                            )
                                            .clicked()
                                        {
                                            let full = window
                                                .full_cell(c_idx, r_idx)
                                                .unwrap_or_else(|_| cell_text.clone());
                                            let col_name = window
                                                .schema
                                                .fields()
                                                .get(c_idx)
                                                .map(|f| f.name().clone())
                                                .unwrap_or_else(|| format!("col_{c_idx}"));
                                            clicked_cell = Some(SelectedCell {
                                                col_name,
                                                row_global: global_row,
                                                value: full,
                                            });
                                        }
                                    });
                                }
                            });
                        });
                });
        });

    (clicked_col, clicked_cell)
}
