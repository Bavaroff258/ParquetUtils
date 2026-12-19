use egui_extras::{Column, TableBuilder};
use parquetutils_core::format::format_bytes;

use crate::app::ParquetUtilsApp;
use crate::theme;
use crate::worker::FileKind;

pub fn show_metadata(ui: &mut egui::Ui, app: &ParquetUtilsApp) {
    let p = app.palette();
    let ui_size = app.font_settings.ui_size;
    let header_h = (ui_size * 1.75).max(24.0);
    let row_h = (ui_size * 1.45).max(20.0);
    let Some(file) = app.active_file() else {
        ui.label(
            egui::RichText::new("Apri un file Parquet per ispezionarne i metadati e i RowGroup.")
                .color(p.text_muted),
        );
        return;
    };

    let FileKind::Parquet(info) = &file.entry.kind else {
        ui.label(
            egui::RichText::new(
                "I metadati dettagliati a livello di RowGroup sono disponibili per i file Parquet.",
            )
            .color(p.text_muted),
        );
        return;
    };

    theme::card_frame(&p).show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!("Percorso: {}", info.path.display()))
                .color(p.brand_navy)
                .strong(),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            theme::badge(
                ui,
                &format!("Dimensione: {}", format_bytes(info.file_size_bytes)),
                p.pq_badge_bg,
                p.pq_badge_fg,
            );
            theme::badge(
                ui,
                &format!("Righe: {}", info.total_rows),
                p.pq_badge_bg,
                p.pq_badge_fg,
            );
            theme::badge(
                ui,
                &format!("RowGroups: {}", info.num_row_groups),
                p.pq_badge_bg,
                p.pq_badge_fg,
            );
            theme::badge(
                ui,
                &format!("Parquet v{}", info.parquet_version),
                p.csv_badge_bg,
                p.csv_badge_fg,
            );
            if let Some(created) = &info.created_by {
                ui.label(egui::RichText::new(format!("Creato da: {created}")).color(p.text_muted));
            }
        });
    });

    ui.add_space(8.0);
    theme::card_frame(&p).show(ui, |ui| {
        ui.label(
            egui::RichText::new("Colonne (dal Footer O(1))")
                .color(p.brand_navy)
                .size(ui_size + 1.0)
                .strong(),
        );
        ui.add_space(4.0);
        egui::ScrollArea::horizontal()
            .id_salt("meta_cols_h")
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .id_salt("meta_cols_tbl")
                    .striped(true)
                    .resizable(true)
                    .max_scroll_height(220.0)
                    .column(Column::initial(42.0))
                    .column(Column::initial(170.0))
                    .column(Column::initial(140.0))
                    .column(Column::initial(110.0))
                    .column(Column::initial(110.0))
                    .column(Column::initial(110.0))
                    .column(Column::initial(110.0))
                    .column(Column::remainder())
                    .header(header_h, |mut h| {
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
                                ui.label(egui::RichText::new(title).color(p.brand_navy).strong());
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(row_h, info.columns.len(), |mut row| {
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
    });

    ui.add_space(8.0);
    theme::card_frame(&p).show(ui, |ui| {
        ui.label(
            egui::RichText::new("RowGroups")
                .color(p.brand_navy)
                .size(ui_size + 1.0)
                .strong(),
        );
        ui.add_space(4.0);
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
            .header(header_h, |mut h| {
                for title in [
                    "RG #",
                    "Riga iniziale",
                    "Righe",
                    "Compresso",
                    "Non Compresso",
                    "Codec",
                ] {
                    h.col(|ui| {
                        ui.label(egui::RichText::new(title).color(p.brand_navy).strong());
                    });
                }
            })
            .body(|body| {
                body.rows(row_h, info.row_groups.len(), |mut row| {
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
    });
}
