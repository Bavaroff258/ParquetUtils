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

    let table_scroll_h = (row_h * 10.0).clamp(180.0, 280.0);

    egui::ScrollArea::vertical()
        .id_salt("metadata_page_scroll")
        .show(ui, |ui| {
            theme::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Percorso: {}", info.path.display()))
                        .color(p.brand_navy)
                        .strong(),
                );
                ui.add_space(6.0);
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
                        ui.label(
                            egui::RichText::new(format!("Creato da: {created}"))
                                .color(p.text_muted),
                        );
                    }
                });
            });

            ui.add_space(10.0);
            theme::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new("Colonne (dal Footer O(1))")
                        .color(p.brand_navy)
                        .size(ui_size + 1.0)
                        .strong(),
                );
                ui.add_space(6.0);
                egui::ScrollArea::horizontal()
                    .id_salt("meta_cols_h")
                    .show(ui, |ui| {
                        TableBuilder::new(ui)
                            .id_salt("meta_cols_tbl")
                            .striped(true)
                            .resizable(true)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .max_scroll_height(table_scroll_h)
                            .column(Column::initial(44.0).clip(true))
                            .column(Column::initial(170.0).clip(true))
                            .column(Column::initial(150.0).clip(true))
                            .column(Column::initial(120.0).clip(true))
                            .column(Column::initial(110.0).clip(true))
                            .column(Column::initial(110.0).clip(true))
                            .column(Column::initial(120.0).clip(true))
                            .column(Column::remainder().at_least(80.0).clip(true))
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
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(title)
                                                    .color(p.brand_navy)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(row_h, info.columns.len(), |mut row| {
                                    let c = &info.columns[row.index()];
                                    let phys = c.physical_types.join(", ");
                                    let codecs = c.codecs.join(", ");
                                    row.col(|ui| {
                                        ui.label(c.index.to_string());
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&c.name).truncate())
                                            .on_hover_text(&c.name);
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&c.arrow_type).truncate())
                                            .on_hover_text(&c.arrow_type);
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&phys).truncate())
                                            .on_hover_text(&phys);
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&codecs).truncate())
                                            .on_hover_text(&codecs);
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(format_bytes(c.compressed_bytes))
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(format_bytes(c.uncompressed_bytes))
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                c.null_count
                                                    .map(|n| n.to_string())
                                                    .unwrap_or_else(|| "n/d".into()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                            });
                    });
            });

            ui.add_space(10.0);
            theme::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    egui::RichText::new("RowGroups")
                        .color(p.brand_navy)
                        .size(ui_size + 1.0)
                        .strong(),
                );
                ui.add_space(6.0);
                egui::ScrollArea::horizontal()
                    .id_salt("meta_rg_h")
                    .show(ui, |ui| {
                        TableBuilder::new(ui)
                            .id_salt("meta_rg_tbl")
                            .striped(true)
                            .resizable(true)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .max_scroll_height(table_scroll_h)
                            .column(Column::initial(55.0).clip(true))
                            .column(Column::initial(120.0).clip(true))
                            .column(Column::initial(110.0).clip(true))
                            .column(Column::initial(120.0).clip(true))
                            .column(Column::initial(120.0).clip(true))
                            .column(Column::remainder().at_least(110.0).clip(true))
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
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(title)
                                                    .color(p.brand_navy)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(row_h, info.row_groups.len(), |mut row| {
                                    let rg = &info.row_groups[row.index()];
                                    let codecs = rg.codecs.join(", ");
                                    row.col(|ui| {
                                        ui.label(rg.index.to_string());
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(rg.cumulative_row_start.to_string())
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(rg.num_rows.to_string()).truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(format_bytes(rg.compressed_bytes))
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(format_bytes(rg.uncompressed_bytes))
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&codecs).truncate())
                                            .on_hover_text(&codecs);
                                    });
                                });
                            });
                    });
            });
        });
}
