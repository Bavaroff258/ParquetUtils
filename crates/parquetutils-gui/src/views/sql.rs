use parquetutils_core::convert::{CsvWriteOptions, ParquetCompression, ParquetWriteOptions};

use crate::app::ParquetUtilsApp;
use crate::views::table::render_window_grid;

pub fn show_sql_console(ui: &mut egui::Ui, app: &mut ParquetUtilsApp) {
    ui.horizontal_wrapped(|ui| {
        ui.strong("Tabelle registrate:");
        if app.files.is_empty() {
            ui.label("(nessun file aperto)");
        } else {
            let tables: Vec<(String, String)> = app
                .files
                .iter()
                .map(|f| (f.entry.sql_table.clone(), f.entry.display_name.clone()))
                .collect();
            for (tbl, display) in tables {
                if ui
                    .small_button(&tbl)
                    .on_hover_text(format!("File: {display}\nClic per inserire nel SQL"))
                    .clicked()
                {
                    if !app.sql_state.query.ends_with(' ') && !app.sql_state.query.is_empty() {
                        app.sql_state.query.push(' ');
                    }
                    app.sql_state.query.push_str(&tbl);
                }
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        if let Some(active) = app.active_file() {
            let t = active.entry.sql_table.clone();
            if ui.small_button("Snippet: SELECT *").clicked() {
                app.sql_state.query = format!("SELECT * FROM {t} LIMIT 100");
            }
            if ui.small_button("Snippet: COUNT(*)").clicked() {
                app.sql_state.query = format!("SELECT COUNT(*) AS total_rows FROM {t}");
            }
            if ui.small_button("Snippet: DESCRIBE").clicked() {
                app.sql_state.query = format!("DESCRIBE {t}");
            }
        }

        ui.separator();
        ui.label("Limite anteprima:");
        egui::ComboBox::from_id_salt("sql_preview_limit")
            .width(85.0)
            .selected_text(app.sql_state.max_preview_rows.to_string())
            .show_ui(ui, |ui| {
                for lim in [1_000usize, 10_000, 50_000] {
                    ui.selectable_value(&mut app.sql_state.max_preview_rows, lim, lim.to_string());
                }
            });

        let busy = app.worker.has_active_job();
        if ui
            .add_enabled(
                !busy && !app.sql_state.query.trim().is_empty(),
                egui::Button::new("▶ Esegui SQL"),
            )
            .clicked()
        {
            app.worker
                .run_sql(app.sql_state.query.clone(), app.sql_state.max_preview_rows);
        }

        if ui
            .add_enabled(
                !busy && !app.sql_state.query.trim().is_empty(),
                egui::Button::new("Esporta → Parquet"),
            )
            .clicked()
            && let Some(out) = app.pick_save_file(
                "Esporta risultato SQL in Parquet",
                "query_result.parquet",
                &["parquet"],
            )
        {
            let blocked = app.open_file_paths();
            app.worker.export_sql_parquet(
                app.sql_state.query.clone(),
                out,
                ParquetWriteOptions {
                    compression: ParquetCompression::Zstd,
                    ..Default::default()
                },
                blocked,
            );
        }

        if ui
            .add_enabled(
                !busy && !app.sql_state.query.trim().is_empty(),
                egui::Button::new("Esporta → CSV"),
            )
            .clicked()
            && let Some(out) =
                app.pick_save_file("Esporta risultato SQL in CSV", "query_result.csv", &["csv"])
        {
            let blocked = app.open_file_paths();
            app.worker.export_sql_csv(
                app.sql_state.query.clone(),
                out,
                CsvWriteOptions::default(),
                blocked,
            );
        }
    });

    ui.add(
        egui::TextEdit::multiline(&mut app.sql_state.query)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(5),
    );

    ui.separator();

    let Some(res) = &app.sql_state.last_result else {
        ui.label("Scrivi una query SQL DataFusion (supporta JOIN tra file Parquet e CSV caricati) ed eseguila.");
        return;
    };
    let total_rows = res.total_rows;
    let truncated = res.truncated;
    let elapsed = res.elapsed;

    let mut page_changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "Risultato: {total_rows} righe{} in {elapsed:.2?}",
            if truncated {
                " (troncato all'anteprima — usa Esporta per il dataset completo)"
            } else {
                ""
            },
        ));
        ui.separator();
        if ui.button("<").clicked() {
            app.sql_state.result_offset = app.sql_state.result_offset.saturating_sub(200);
            page_changed = true;
        }
        if ui.button(">").clicked() && app.sql_state.result_offset + 200 < total_rows {
            app.sql_state.result_offset += 200;
            page_changed = true;
        }
    });
    if page_changed {
        app.refresh_sql_window();
    }

    let avail = (ui.available_height()
        - if app.sql_state.selected_cell.is_some() {
            110.0
        } else {
            0.0
        })
    .max(140.0);
    if let Some(window) = &app.sql_state.result_window {
        let (_, cell) = render_window_grid(ui, "sql_result_grid", window, avail, None);
        if let Some(c) = cell {
            app.sql_state.selected_cell = Some(c);
        }
    }

    if let Some(cell) = app.sql_state.selected_cell.clone() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong(format!(
                "Cella — {} @ riga {}",
                cell.col_name, cell.row_global
            ));
            if ui.button("Copia").clicked() {
                ui.ctx().copy_text(cell.value.clone());
            }
            if ui.button("Chiudi").clicked() {
                app.sql_state.selected_cell = None;
            }
        });
        let mut v = cell.value;
        ui.add(
            egui::TextEdit::multiline(&mut v)
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .desired_rows(2),
        );
    }
}
