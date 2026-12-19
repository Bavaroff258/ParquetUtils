use egui_extras::{Column, TableBuilder};
use parquetutils_core::format::format_bytes;

use crate::app::ParquetUtilsApp;
use crate::worker::FileKind;

pub fn show_metadata(ui: &mut egui::Ui, app: &ParquetUtilsApp) {
    let Some(file) = app.active_file() else {
        ui.label("Apri un file Parquet per ispezionarne i metadati e i RowGroup.");
        return;
    };

    let FileKind::Parquet(info) = &file.entry.kind else {
        ui.label(
            "I metadati dettagliati a livello di RowGroup sono disponibili per i file Parquet.",
        );
        return;
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(format!("Percorso: {}", info.path.display())).strong());
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "Dimensione: {}",
            format_bytes(info.file_size_bytes)
        ));
        ui.separator();
        ui.label(format!("Righe totali: {}", info.total_rows));
        ui.separator();
        ui.label(format!("RowGroups: {}", info.num_row_groups));
        ui.separator();
        ui.label(format!("Parquet v{}", info.parquet_version));
        if let Some(created) = &info.created_by {
            ui.separator();
            ui.label(format!("Creato da: {created}"));
        }
    });

    ui.add_space(8.0);
    ui.heading("Colonne (dal Footer O(1))");

    egui::ScrollArea::horizontal()
        .id_salt("meta_cols_h")
        .show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt("meta_cols_tbl")
                .striped(true)
                .resizable(true)
                .max_scroll_height(240.0)
                .column(Column::initial(42.0))
                .column(Column::initial(170.0))
                .column(Column::initial(140.0))
                .column(Column::initial(110.0))
                .column(Column::initial(110.0))
                .column(Column::initial(110.0))
                .column(Column::initial(110.0))
                .column(Column::remainder())
                .header(22.0, |mut h| {
                    for title in [
                        "#",
                        "Nome",
                        "Tipo Arrow",
                        "Tipo Fisico",
                        "Codec",
                        "Compresso",
                        "Non Compresso",
                        "Null",
                    ] {
                        h.col(|ui| {
                            ui.strong(title);
                        });
                    }
                })
                .body(|body| {
                    body.rows(20.0, info.columns.len(), |mut row| {
                        let c = &info.columns[row.index()];
                        row.col(|ui| {
                            ui.label(c.index.to_string());
                        });
                        row.col(|ui| {
                            ui.label(&c.name);
                        });
                        row.col(|ui| {
                            ui.label(&c.arrow_type);
                        });
                        row.col(|ui| {
                            ui.label(c.physical_types.join(", "));
                        });
                        row.col(|ui| {
                            ui.label(c.codecs.join(", "));
                        });
                        row.col(|ui| {
                            ui.label(format_bytes(c.compressed_bytes));
                        });
                        row.col(|ui| {
                            ui.label(format_bytes(c.uncompressed_bytes));
                        });
                        row.col(|ui| {
                            ui.label(
                                c.null_count
                                    .map(|n| n.to_string())
                                    .unwrap_or_else(|| "n/d".into()),
                            );
                        });
                    });
                });
        });

    ui.add_space(10.0);
    ui.heading("RowGroups");

    TableBuilder::new(ui)
        .id_salt("meta_rg_tbl")
        .striped(true)
        .resizable(true)
        .column(Column::initial(55.0))
        .column(Column::initial(120.0))
        .column(Column::initial(110.0))
        .column(Column::initial(120.0))
        .column(Column::initial(120.0))
        .column(Column::remainder())
        .header(22.0, |mut h| {
            for title in [
                "RG #",
                "Riga iniziale",
                "Righe",
                "Compresso",
                "Non Compresso",
                "Codec",
            ] {
                h.col(|ui| {
                    ui.strong(title);
                });
            }
        })
        .body(|body| {
            body.rows(20.0, info.row_groups.len(), |mut row| {
                let rg = &info.row_groups[row.index()];
                row.col(|ui| {
                    ui.label(rg.index.to_string());
                });
                row.col(|ui| {
                    ui.label(rg.cumulative_row_start.to_string());
                });
                row.col(|ui| {
                    ui.label(rg.num_rows.to_string());
                });
                row.col(|ui| {
                    ui.label(format_bytes(rg.compressed_bytes));
                });
                row.col(|ui| {
                    ui.label(format_bytes(rg.uncompressed_bytes));
                });
                row.col(|ui| {
                    ui.label(rg.codecs.join(", "));
                });
            });
        });
}
