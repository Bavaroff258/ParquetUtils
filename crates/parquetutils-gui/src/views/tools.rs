use std::path::PathBuf;
use std::sync::Arc;

use parquetutils_core::arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use parquetutils_core::convert::{
    CsvReadOptions, CsvWriteOptions, ParquetCompression, ParquetWriteOptions,
};
use parquetutils_core::format::format_bytes;
use parquetutils_core::merge::{MergeMode, MergeOptions};

use crate::app::{ConvertDirection, ParquetUtilsApp};
use crate::theme::{self, TLogTPalette};
use crate::worker::FileKind;

pub fn show_tools(ui: &mut egui::Ui, app: &mut ParquetUtilsApp) {
    let p = app.palette();
    egui::ScrollArea::vertical()
        .id_salt("tools_scroll")
        .show(ui, |ui| {
            theme::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                show_convert_section(ui, app, &p);
            });
            ui.add_space(12.0);
            theme::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                show_merge_section(ui, app, &p);
            });
        });
}

fn show_convert_section(ui: &mut egui::Ui, app: &mut ParquetUtilsApp, p: &TLogTPalette) {
    ui.label(
        egui::RichText::new("Conversione CSV ↔ Parquet")
            .color(p.brand_navy)
            .size(app.font_settings.ui_size + 2.0)
            .strong(),
    );
    ui.add_space(6.0);

    let path_w = (ui.available_width() - 370.0).clamp(220.0, 560.0);
    let busy = app.worker.has_active_job();

    egui::Grid::new("convert_form_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Direzione").color(p.text_muted));
            ui.horizontal(|ui| {
                let r1 = ui.radio_value(
                    &mut app.convert_state.direction,
                    ConvertDirection::ParquetToCsv,
                    "Parquet → CSV",
                );
                let r2 = ui.radio_value(
                    &mut app.convert_state.direction,
                    ConvertDirection::CsvToParquet,
                    "CSV → Parquet",
                );
                if r1.changed() || r2.changed() {
                    app.convert_state.input_path = None;
                    app.convert_state.output_path = None;
                    app.convert_state.inferred_columns.clear();
                }
            });
            ui.end_row();

            ui.label(egui::RichText::new("File sorgente").color(p.text_muted));
            ui.horizontal(|ui| {
                let mut in_str = app
                    .convert_state
                    .input_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut in_str)
                        .desired_width(path_w)
                        .interactive(false),
                );
                if ui.button("Sfoglia...").clicked() {
                    let exts = match app.convert_state.direction {
                        ConvertDirection::ParquetToCsv => &["parquet"][..],
                        ConvertDirection::CsvToParquet => &["csv", "tsv", "txt"][..],
                    };
                    if let Some(picked) = app.pick_open_file("Seleziona file sorgente", exts) {
                        app.set_convert_input(picked);
                    }
                }
                if let Some(active) = app.active_file() {
                    let active_path = active.entry.path.clone();
                    let matches_dir = matches!(
                        (&active.entry.kind, app.convert_state.direction),
                        (FileKind::Parquet(_), ConvertDirection::ParquetToCsv)
                            | (FileKind::Csv, ConvertDirection::CsvToParquet)
                    );
                    if matches_dir && ui.button("Usa file attivo").clicked() {
                        app.set_convert_input(active_path);
                    }
                }
            });
            ui.end_row();

            ui.label(egui::RichText::new("File output").color(p.text_muted));
            ui.horizontal(|ui| {
                let mut out_str = app
                    .convert_state
                    .output_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut out_str)
                        .desired_width(path_w)
                        .interactive(false),
                );
                if ui.button("Salva come...").clicked() {
                    let (default_name, exts) = match app.convert_state.direction {
                        ConvertDirection::ParquetToCsv => ("export.csv", &["csv"][..]),
                        ConvertDirection::CsvToParquet => ("converted.parquet", &["parquet"][..]),
                    };
                    if let Some(picked) =
                        app.pick_save_file("Scegli destinazione", default_name, exts)
                    {
                        app.convert_state.output_path = Some(picked);
                    }
                }
            });
            ui.end_row();

            ui.label(egui::RichText::new("Delimitatore").color(p.text_muted));
            ui.horizontal_wrapped(|ui| {
                for (lbl, byte) in [(",", b','), (";", b';'), ("TAB", b'\t'), ("|", b'|')] {
                    ui.selectable_value(&mut app.convert_state.delimiter, byte, lbl);
                }
                ui.separator();
                ui.checkbox(
                    &mut app.convert_state.has_header,
                    "Header presente / scrivi header",
                );
            });
            ui.end_row();

            match app.convert_state.direction {
                ConvertDirection::ParquetToCsv => {
                    ui.label(egui::RichText::new("Valore NULL").color(p.text_muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut app.convert_state.null_value)
                            .desired_width(110.0),
                    );
                    ui.end_row();
                }
                ConvertDirection::CsvToParquet => {
                    ui.label(egui::RichText::new("Campionamento").color(p.text_muted));
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut app.convert_state.infer_rows)
                                .range(100..=100_000)
                                .suffix(" righe"),
                        );
                        ui.separator();
                        ui.checkbox(
                            &mut app.convert_state.allow_truncated_rows,
                            "Consenti righe corte (NULL)",
                        );
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Output Parquet").color(p.text_muted));
                    ui.horizontal_wrapped(|ui| {
                        compression_controls(
                            ui,
                            "csv_to_pq_comp",
                            &mut app.convert_state.compression,
                            &mut app.convert_state.zstd_level,
                            &mut app.convert_state.row_group_rows,
                        );
                    });
                    ui.end_row();
                }
            }
        });

    ui.add_space(8.0);

    match app.convert_state.direction {
        ConvertDirection::ParquetToCsv => {
            let can_run = !busy
                && app.convert_state.input_path.is_some()
                && app.convert_state.output_path.is_some();
            if ui
                .add_enabled(can_run, theme::primary_button("Converti Parquet → CSV", p))
                .clicked()
            {
                let input = app.convert_state.input_path.clone().unwrap();
                let output = app.convert_state.output_path.clone().unwrap();
                let opts = CsvWriteOptions {
                    delimiter: app.convert_state.delimiter,
                    has_header: app.convert_state.has_header,
                    null_value: app.convert_state.null_value.clone(),
                    ..Default::default()
                };
                app.worker.convert_parquet_to_csv(input, output, opts);
            }
        }
        ConvertDirection::CsvToParquet => {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        app.convert_state.input_path.is_some(),
                        egui::Button::new("Inferisci / Modifica Schema CSV"),
                    )
                    .clicked()
                    && let Some(input) = app.convert_state.input_path.clone()
                {
                    app.worker.infer_csv(
                        input,
                        CsvReadOptions {
                            delimiter: app.convert_state.delimiter,
                            has_header: app.convert_state.has_header,
                            infer_rows: app.convert_state.infer_rows,
                            ..Default::default()
                        },
                    );
                }

                let can_run = !busy
                    && app.convert_state.input_path.is_some()
                    && app.convert_state.output_path.is_some();
                if ui
                    .add_enabled(can_run, theme::primary_button("Converti CSV → Parquet", p))
                    .clicked()
                {
                    let input = app.convert_state.input_path.clone().unwrap();
                    let output = app.convert_state.output_path.clone().unwrap();
                    let schema_override = if app.convert_state.inferred_columns.is_empty() {
                        None
                    } else {
                        let fields: Vec<Field> = app
                            .convert_state
                            .inferred_columns
                            .iter()
                            .map(|(name, dt, nullable)| Field::new(name, dt.clone(), *nullable))
                            .collect();
                        Some(Arc::new(Schema::new(fields)))
                    };
                    let read_opts = CsvReadOptions {
                        delimiter: app.convert_state.delimiter,
                        has_header: app.convert_state.has_header,
                        infer_rows: app.convert_state.infer_rows,
                        allow_truncated_rows: app.convert_state.allow_truncated_rows,
                        schema_override,
                        ..Default::default()
                    };
                    let write_opts = ParquetWriteOptions {
                        compression: app.convert_state.compression,
                        zstd_level: app.convert_state.zstd_level,
                        max_row_group_size: app.convert_state.row_group_rows,
                    };
                    app.worker
                        .convert_csv_to_parquet(input, output, read_opts, write_opts);
                }
            });

            if !app.convert_state.inferred_columns.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "Schema rilevato (puoi forzare i tipi, es. Utf8 per codici con zeri iniziali):",
                    )
                    .small()
                    .color(p.text_muted),
                );
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("csv_schema_override")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            egui::Grid::new("csv_schema_grid")
                                .num_columns(3)
                                .striped(true)
                                .spacing([14.0, 4.0])
                                .show(ui, |ui| {
                                    for (idx, (name, dt, nullable)) in
                                        app.convert_state.inferred_columns.iter_mut().enumerate()
                                    {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(name.as_str()).strong(),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(name.as_str());
                                        egui::ComboBox::from_id_salt(("csv_col_type", idx))
                                            .width(140.0)
                                            .selected_text(format!("{dt}"))
                                            .show_ui(ui, |ui| {
                                                for (label, candidate) in [
                                                    ("Utf8", DataType::Utf8),
                                                    ("Int64", DataType::Int64),
                                                    ("Float64", DataType::Float64),
                                                    ("Boolean", DataType::Boolean),
                                                    ("Date32", DataType::Date32),
                                                    (
                                                        "Timestamp(us)",
                                                        DataType::Timestamp(
                                                            TimeUnit::Microsecond,
                                                            None,
                                                        ),
                                                    ),
                                                ] {
                                                    ui.selectable_value(dt, candidate, label);
                                                }
                                            });
                                        ui.checkbox(nullable, "nullable");
                                        ui.end_row();
                                    }
                                });
                        });
                });
            }
        }
    }
}

fn show_merge_section(ui: &mut egui::Ui, app: &mut ParquetUtilsApp, p: &TLogTPalette) {
    ui.label(
        egui::RichText::new("Unisci più Parquet in uno solo (Merge)")
            .color(p.brand_navy)
            .size(app.font_settings.ui_size + 2.0)
            .strong(),
    );
    ui.add_space(4.0);

    let mut list_changed = false;

    ui.horizontal_wrapped(|ui| {
        if ui.button("+ Aggiungi file Parquet...").clicked()
            && let Some(picked) = app.pick_multiple_parquet("Seleziona file Parquet da unire")
        {
            for path in picked {
                if !app.merge_state.inputs.contains(&path) {
                    app.merge_state.inputs.push(path);
                    list_changed = true;
                }
            }
        }
        if ui.button("+ Aggiungi Parquet aperti").clicked() {
            for f in &app.files {
                if matches!(f.entry.kind, FileKind::Parquet(_))
                    && !app.merge_state.inputs.contains(&f.entry.path)
                {
                    app.merge_state.inputs.push(f.entry.path.clone());
                    list_changed = true;
                }
            }
        }
        if !app.merge_state.inputs.is_empty() && ui.button("Svuota lista").clicked() {
            app.merge_state.inputs.clear();
            app.merge_state.plan = None;
        }
    });

    if !app.merge_state.inputs.is_empty() {
        ui.add_space(4.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("merge_file_list")
                .max_height(150.0)
                .show(ui, |ui| {
                    let len = app.merge_state.inputs.len();
                    let mut swap_action: Option<(usize, usize)> = None;
                    let mut remove_idx: Option<usize> = None;

                    for (i, path) in app.merge_state.inputs.iter().enumerate() {
                        let path_text = format!("{}. {}", i + 1, path.display());
                        egui::Sides::new().shrink_left().show(
                            ui,
                            |ui| {
                                ui.add(egui::Label::new(&path_text).truncate())
                                    .on_hover_text(path.display().to_string());
                            },
                            |ui| {
                                if ui.small_button("×").on_hover_text("Rimuovi").clicked() {
                                    remove_idx = Some(i);
                                }
                                if ui
                                    .add_enabled(i + 1 < len, egui::Button::new("↓").small())
                                    .on_hover_text("Sposta giù")
                                    .clicked()
                                {
                                    swap_action = Some((i, i + 1));
                                }
                                if ui
                                    .add_enabled(i > 0, egui::Button::new("↑").small())
                                    .on_hover_text("Sposta su")
                                    .clicked()
                                {
                                    swap_action = Some((i, i - 1));
                                }
                            },
                        );
                    }

                    if let Some((a, b)) = swap_action {
                        app.merge_state.inputs.swap(a, b);
                        list_changed = true;
                    }
                    if let Some(i) = remove_idx {
                        app.merge_state.inputs.remove(i);
                        list_changed = true;
                    }
                });
        });
    } else {
        ui.label(
            egui::RichText::new(
                "Seleziona o trascina almeno 2 file Parquet per analizzarli e unirli.",
            )
            .color(p.text_muted),
        );
    }

    if list_changed {
        app.refresh_merge_analysis();
    }

    if let Some(plan) = &app.merge_state.plan {
        ui.add_space(4.0);
        let (banner_color, status_text) = if plan.can_passthrough_row_groups {
            (
                p.success,
                "Schemi Parquet identici: Fast Path disponibile (copia RowGroup senza ricompressione)",
            )
        } else if plan.identical_arrow_schema {
            (
                p.accent,
                "Schema Arrow identico: streaming re-pack disponibile",
            )
        } else {
            (
                p.warning,
                "Schemi diversi: allineamento automatico per nome colonna (valori mancanti = NULL)",
            )
        };

        ui.label(
            egui::RichText::new(status_text)
                .color(banner_color)
                .strong(),
        );
        ui.label(
            egui::RichText::new(format!(
                "Totale stimato: {} file · {} righe · {} input · {} colonne nello schema finale",
                plan.files.len(),
                plan.total_rows,
                format_bytes(plan.total_input_bytes),
                plan.unified_schema.fields().len()
            ))
            .color(p.text_muted),
        );

        if !plan.conflicts.is_empty() {
            ui.label(
                egui::RichText::new("Attenzione — conflitti di tipo convertiti a Utf8:")
                    .color(p.warning),
            );
            for c in &plan.conflicts {
                ui.label(format!(
                    "  • {}: {:?} → {}",
                    c.column, c.types_seen, c.resolved_type
                ));
            }
        }
    }

    ui.add_space(6.0);
    let path_w = (ui.available_width() - 370.0).clamp(220.0, 560.0);

    egui::Grid::new("merge_form_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Modalità").color(p.text_muted));
            ui.horizontal_wrapped(|ui| {
                for (lbl, mode) in [
                    ("Auto", MergeMode::Auto),
                    ("Fast Pass-Through", MergeMode::FastPassThrough),
                    ("Streaming Re-pack", MergeMode::StreamRepack),
                    ("Allinea Schemi", MergeMode::AlignByName),
                ] {
                    ui.selectable_value(&mut app.merge_state.mode, mode, lbl);
                }
            });
            ui.end_row();

            ui.label(egui::RichText::new("Opzioni").color(p.text_muted));
            ui.checkbox(
                &mut app.merge_state.add_source_file_column,
                "Aggiungi colonna '_source_file' (disabilita Pass-Through)",
            );
            ui.end_row();

            if app.merge_state.mode != MergeMode::FastPassThrough {
                ui.label(egui::RichText::new("Output Parquet").color(p.text_muted));
                ui.horizontal_wrapped(|ui| {
                    compression_controls(
                        ui,
                        "merge_comp",
                        &mut app.merge_state.compression,
                        &mut app.merge_state.zstd_level,
                        &mut app.merge_state.row_group_rows,
                    );
                });
                ui.end_row();
            }

            ui.label(egui::RichText::new("File output").color(p.text_muted));
            ui.horizontal(|ui| {
                let mut out_str = app
                    .merge_state
                    .output_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut out_str)
                        .desired_width(path_w)
                        .interactive(false),
                );
                if ui.button("Salva come...").clicked()
                    && let Some(picked) =
                        app.pick_save_file("Salva Parquet unito", "merged.parquet", &["parquet"])
                {
                    app.merge_state.output_path = Some(picked);
                }
            });
            ui.end_row();
        });

    ui.add_space(8.0);
    let busy = app.worker.has_active_job();
    let can_merge =
        !busy && app.merge_state.inputs.len() >= 2 && app.merge_state.output_path.is_some();

    if ui
        .add_enabled(can_merge, theme::primary_button("Unisci Parquet", p))
        .clicked()
    {
        let inputs: Vec<PathBuf> = app.merge_state.inputs.clone();
        let output = app.merge_state.output_path.clone().unwrap();
        let opts = MergeOptions {
            mode: app.merge_state.mode,
            write_opts: ParquetWriteOptions {
                compression: app.merge_state.compression,
                zstd_level: app.merge_state.zstd_level,
                max_row_group_size: app.merge_state.row_group_rows,
            },
            add_source_file_column: app.merge_state.add_source_file_column,
            allow_recompression_passthrough_fallback: true,
        };
        app.worker.execute_merge(inputs, output, opts);
    }
}

fn compression_controls(
    ui: &mut egui::Ui,
    id: &str,
    compression: &mut ParquetCompression,
    zstd_level: &mut i32,
    row_group_rows: &mut usize,
) {
    ui.label("Compressione:");
    egui::ComboBox::from_id_salt(id)
        .width(120.0)
        .selected_text(compression.label())
        .show_ui(ui, |ui| {
            for c in ParquetCompression::ALL {
                ui.selectable_value(compression, c, c.label());
            }
        });
    if *compression == ParquetCompression::Zstd {
        ui.label("Livello:");
        ui.add(egui::DragValue::new(zstd_level).range(1..=22));
    }
    ui.separator();
    ui.label("Righe/RowGroup:");
    egui::ComboBox::from_id_salt((id, "rg"))
        .width(100.0)
        .selected_text(row_group_rows.to_string())
        .show_ui(ui, |ui| {
            for sz in [100_000usize, 250_000, 500_000, 1_000_000] {
                ui.selectable_value(row_group_rows, sz, sz.to_string());
            }
        });
}
