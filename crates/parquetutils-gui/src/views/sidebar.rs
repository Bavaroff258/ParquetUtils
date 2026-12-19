use parquetutils_core::format::format_bytes;

use crate::app::{FileUiState, ParquetUtilsApp};
use crate::worker::FileKind;

pub fn show_sidebar(ui: &mut egui::Ui, app: &mut ParquetUtilsApp) {
    ui.heading("File Aperti");
    ui.separator();

    if app.files.is_empty() {
        ui.label("Nessun file aperto.\nUsa \"+ Apri File\" o trascina file Parquet/CSV qui.");
        return;
    }

    let mut to_select = None;
    let mut to_close = None;

    egui::ScrollArea::vertical()
        .id_salt("sidebar_files")
        .max_height(180.0)
        .show(ui, |ui| {
            for (idx, file) in app.files.iter().enumerate() {
                let selected = app.active_file_idx == Some(idx);
                ui.horizontal(|ui| {
                    let kind_tag = match &file.entry.kind {
                        FileKind::Parquet(_) => "PQ",
                        FileKind::Csv => "CSV",
                    };
                    let label = format!("[{kind_tag}] {}", file.entry.display_name);
                    if ui.selectable_label(selected, label).clicked() {
                        to_select = Some(idx);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Chiudi file").clicked() {
                            to_close = Some(idx);
                        }
                    });
                });
                ui.label(
                    egui::RichText::new(format!(
                        "  SQL: {} | {}",
                        file.entry.sql_table,
                        format_bytes(file.entry.file_size_bytes)
                    ))
                    .small()
                    .weak(),
                );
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

    show_schema_panel(ui, active, &mut app.pending_window_refresh);
}

fn show_schema_panel(ui: &mut egui::Ui, file: &mut FileUiState, needs_refresh: &mut bool) {
    ui.horizontal(|ui| {
        ui.heading("Schema Colonne");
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
            "{} colonne | {} righe",
            file.entry.schema.fields().len(),
            file.entry
                .total_rows
                .map(|r| r.to_string())
                .unwrap_or_else(|| "CSV".into())
        ))
        .small()
        .weak(),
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
                                .weak(),
                        );
                    });
                });
            }
        });
}
