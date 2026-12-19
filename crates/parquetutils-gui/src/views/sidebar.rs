use parquetutils_core::format::format_bytes;

use crate::app::{FileUiState, ParquetUtilsApp};
use crate::theme::{self, TLogTPalette};
use crate::worker::FileKind;

pub fn show_sidebar(ui: &mut egui::Ui, app: &mut ParquetUtilsApp) {
    let p = app.palette();
    let heading_size = app.font_settings.ui_size + 1.0;
    ui.label(
        egui::RichText::new("File Aperti")
            .color(p.brand_navy)
            .size(heading_size)
            .strong(),
    );
    ui.separator();

    if app.files.is_empty() {
        ui.label(
            egui::RichText::new(
                "Nessun file aperto.\nUsa \"+ Apri File...\" o trascina file Parquet/CSV qui.",
            )
            .color(p.text_muted),
        );
        return;
    }

    let mut to_select = None;
    let mut to_close = None;

    egui::ScrollArea::vertical()
        .id_salt("sidebar_files")
        .max_height(190.0)
        .show(ui, |ui| {
            for (idx, file) in app.files.iter().enumerate() {
                let selected = app.active_file_idx == Some(idx);
                let row_fill = if selected {
                    p.selection_bg
                } else {
                    egui::Color32::TRANSPARENT
                };
                egui::Frame::new()
                    .fill(row_fill)
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            match &file.entry.kind {
                                FileKind::Parquet(_) => {
                                    theme::badge(ui, "PQ", p.pq_badge_bg, p.pq_badge_fg);
                                }
                                FileKind::Csv => {
                                    theme::badge(ui, "CSV", p.csv_badge_bg, p.csv_badge_fg);
                                }
                            }
                            if ui
                                .selectable_label(
                                    selected,
                                    egui::RichText::new(&file.entry.display_name).strong(),
                                )
                                .clicked()
                            {
                                to_select = Some(idx);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("×").on_hover_text("Chiudi file").clicked()
                                    {
                                        to_close = Some(idx);
                                    }
                                },
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "SQL: {} · {}",
                                file.entry.sql_table,
                                format_bytes(file.entry.file_size_bytes)
                            ))
                            .small()
                            .color(p.text_muted),
                        );
                    });
            }
        });

    if let Some(idx) = to_select {
        app.active_file_idx = Some(idx);
    }
    if let Some(idx) = to_close {
        app.close_file_at(idx);
    }

    ui.separator();

    let Some(idx) = app.active_file_idx else {
        return;
    };
    let Some(active) = app.files.get_mut(idx) else {
        return;
    };

    show_schema_panel(
        ui,
        active,
        &p,
        app.font_settings.ui_size + 1.0,
        &mut app.pending_window_refresh,
    );
}

fn show_schema_panel(
    ui: &mut egui::Ui,
    file: &mut FileUiState,
    p: &TLogTPalette,
    heading_size: f32,
    needs_refresh: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Schema Colonne")
                .color(p.brand_navy)
                .size(heading_size)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Nessuna").clicked() {
                file.visible_cols.fill(false);
                *needs_refresh = true;
            }
            if ui.small_button("Tutte").clicked() {
                file.visible_cols.fill(true);
                *needs_refresh = true;
            }
        });
    });
    ui.label(
        egui::RichText::new(format!(
            "{} colonne · {} righe",
            file.entry.schema.fields().len(),
            file.entry
                .total_rows
                .map(|r| r.to_string())
                .unwrap_or_else(|| "CSV".into())
        ))
        .small()
        .color(p.text_muted),
    );
    ui.separator();

    egui::ScrollArea::vertical()
        .id_salt("sidebar_schema")
        .show(ui, |ui| {
            for (i, field) in file.entry.schema.fields().iter().enumerate() {
                let mut vis = file.visible_cols.get(i).copied().unwrap_or(true);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut vis, "").changed()
                        && let Some(slot) = file.visible_cols.get_mut(i)
                    {
                        *slot = vis;
                        *needs_refresh = true;
                    }
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(field.name()).strong());
                        ui.label(
                            egui::RichText::new(format!("{}", field.data_type()))
                                .small()
                                .color(p.text_muted),
                        );
                    });
                });
            }
        });
}
