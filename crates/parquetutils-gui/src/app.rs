use std::collections::HashSet;
use std::path::PathBuf;

use parquetutils_core::arrow::datatypes::DataType;
use parquetutils_core::convert::ParquetCompression;
use parquetutils_core::format::format_bytes;
use parquetutils_core::merge::{MergeMode, MergePlan};
use parquetutils_core::progress::ProgressUpdate;
use parquetutils_core::sql::QueryResult;
use parquetutils_core::viewer::TableWindow;

use crate::theme::{self, FontSettings, TLogTPalette, ThemeMode};
use crate::views::table::SelectedCell;
use crate::views::{metadata, sidebar, sql, table, tools};
use crate::worker::{OpenFileEntry, WorkerBridge, WorkerEvent, is_csv_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Data,
    Metadata,
    Sql,
    Tools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertDirection {
    ParquetToCsv,
    CsvToParquet,
}

pub struct FileUiState {
    pub entry: OpenFileEntry,
    pub window: TableWindow,
    pub is_filtered: bool,
    pub visible_cols: Vec<bool>,
    pub offset: u64,
    pub page_size: usize,
    pub goto_row_input: String,
    pub filter_input: String,
    pub sort_col: Option<(String, bool)>,
    pub selected_cell: Option<SelectedCell>,
}

pub struct SqlUiState {
    pub query: String,
    pub max_preview_rows: usize,
    pub last_result: Option<QueryResult>,
    pub result_window: Option<TableWindow>,
    pub result_offset: usize,
    pub selected_cell: Option<SelectedCell>,
}

impl Default for SqlUiState {
    fn default() -> Self {
        Self {
            query: String::new(),
            max_preview_rows: 10_000,
            last_result: None,
            result_window: None,
            result_offset: 0,
            selected_cell: None,
        }
    }
}

pub struct ConvertUiState {
    pub direction: ConvertDirection,
    pub input_path: Option<PathBuf>,
    pub output_path: Option<PathBuf>,
    pub delimiter: u8,
    pub has_header: bool,
    pub null_value: String,
    pub infer_rows: usize,
    pub allow_truncated_rows: bool,
    pub compression: ParquetCompression,
    pub zstd_level: i32,
    pub row_group_rows: usize,
    pub inferred_columns: Vec<(String, DataType, bool)>,
}

impl Default for ConvertUiState {
    fn default() -> Self {
        Self {
            direction: ConvertDirection::ParquetToCsv,
            input_path: None,
            output_path: None,
            delimiter: b',',
            has_header: true,
            null_value: String::new(),
            infer_rows: 5_000,
            allow_truncated_rows: false,
            compression: ParquetCompression::Zstd,
            zstd_level: 3,
            row_group_rows: 500_000,
            inferred_columns: Vec::new(),
        }
    }
}

pub struct MergeUiState {
    pub inputs: Vec<PathBuf>,
    pub output_path: Option<PathBuf>,
    pub mode: MergeMode,
    pub compression: ParquetCompression,
    pub zstd_level: i32,
    pub row_group_rows: usize,
    pub add_source_file_column: bool,
    pub plan: Option<MergePlan>,
}

impl Default for MergeUiState {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            output_path: None,
            mode: MergeMode::Auto,
            compression: ParquetCompression::Zstd,
            zstd_level: 3,
            row_group_rows: 500_000,
            add_source_file_column: false,
            plan: None,
        }
    }
}

pub struct ParquetUtilsApp {
    pub worker: WorkerBridge,
    pub renderer_label: String,
    pub theme_mode: ThemeMode,
    pub font_settings: FontSettings,
    pub show_settings: bool,
    pub logo_tex: Option<egui::TextureHandle>,
    pub active_tab: MainTab,
    pub files: Vec<FileUiState>,
    pub active_file_idx: Option<usize>,
    pub pending_window_refresh: bool,
    pub sql_state: SqlUiState,
    pub convert_state: ConvertUiState,
    pub merge_state: MergeUiState,
    pub progress: Option<ProgressUpdate>,
    pub status_banner: Option<(bool, String)>,
    pub last_dir: Option<PathBuf>,
}

impl ParquetUtilsApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        renderer_label: String,
        initial_files: Vec<PathBuf>,
    ) -> Result<Self, String> {
        let theme_mode = ThemeMode::Light;
        let font_settings = FontSettings::default();
        theme::apply_theme(&cc.egui_ctx, theme_mode, font_settings);
        let logo_tex = theme::load_logo_texture(&cc.egui_ctx);

        let worker = WorkerBridge::new(cc.egui_ctx.clone())
            .map_err(|e| format!("Failed to initialize ParquetUtils engine: {e}"))?;

        let mut app = Self {
            worker,
            renderer_label,
            theme_mode,
            font_settings,
            show_settings: false,
            logo_tex,
            active_tab: MainTab::Data,
            files: Vec::new(),
            active_file_idx: None,
            pending_window_refresh: false,
            sql_state: SqlUiState::default(),
            convert_state: ConvertUiState::default(),
            merge_state: MergeUiState::default(),
            progress: None,
            status_banner: None,
            last_dir: None,
        };

        if !initial_files.is_empty() {
            app.open_paths(initial_files);
        }

        Ok(app)
    }

    pub fn palette(&self) -> TLogTPalette {
        TLogTPalette::for_mode(self.theme_mode)
    }

    pub fn active_file(&self) -> Option<&FileUiState> {
        self.active_file_idx.and_then(|idx| self.files.get(idx))
    }

    pub fn open_file_paths(&self) -> Vec<PathBuf> {
        self.files.iter().map(|f| f.entry.path.clone()).collect()
    }

    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if let Some(parent) = paths[0].parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        let existing: HashSet<String> = self
            .files
            .iter()
            .map(|f| f.entry.sql_table.clone())
            .collect();
        self.worker.open_files(paths, existing);
    }

    pub fn close_file_at(&mut self, idx: usize) {
        if idx >= self.files.len() {
            return;
        }
        let removed = self.files.remove(idx);
        self.worker
            .close_file(removed.entry.id, removed.entry.sql_table);
        if self.files.is_empty() {
            self.active_file_idx = None;
        } else if let Some(active) = self.active_file_idx {
            if idx < active {
                self.active_file_idx = Some(active - 1);
            } else if active >= self.files.len() {
                self.active_file_idx = Some(self.files.len() - 1);
            }
        }
    }

    pub fn request_active_window(&self) {
        let Some(file) = self.active_file() else {
            return;
        };
        let all_visible = file.visible_cols.iter().all(|&v| v);
        let visible_cols = if all_visible {
            None
        } else {
            Some(
                file.visible_cols
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &v)| v.then_some(i))
                    .collect::<Vec<_>>(),
            )
        };
        self.worker.fetch_window(
            file.entry.clone(),
            file.offset,
            file.page_size,
            visible_cols,
            file.filter_input.clone(),
            file.sort_col.clone(),
        );
    }

    pub fn refresh_sql_window(&mut self) {
        let Some(res) = &self.sql_state.last_result else {
            return;
        };
        match res.slice_rows(self.sql_state.result_offset, 200) {
            Ok(win) => self.sql_state.result_window = Some(win),
            Err(e) => self.worker.notify_error(e.to_string()),
        }
    }

    pub fn set_convert_input(&mut self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        let default_ext = match self.convert_state.direction {
            ConvertDirection::ParquetToCsv => "csv",
            ConvertDirection::CsvToParquet => "parquet",
        };
        self.convert_state.output_path = Some(path.with_extension(default_ext));
        self.convert_state.inferred_columns.clear();
        self.convert_state.input_path = Some(path);
    }

    pub fn refresh_merge_analysis(&mut self) {
        if self.merge_state.inputs.len() < 2 {
            self.merge_state.plan = None;
            return;
        }
        self.worker.analyze_merge(self.merge_state.inputs.clone());
    }

    pub fn pick_open_file(&mut self, title: &str, exts: &[&str]) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("Supported files", exts);
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.pick_file();
        if let Some(p) = &picked
            && let Some(parent) = p.parent()
        {
            self.last_dir = Some(parent.to_path_buf());
        }
        picked
    }

    pub fn pick_multiple_files(&mut self, title: &str, exts: &[&str]) -> Option<Vec<PathBuf>> {
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("Data files", exts);
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.pick_files();
        if let Some(first) = picked.as_ref().and_then(|v| v.first())
            && let Some(parent) = first.parent()
        {
            self.last_dir = Some(parent.to_path_buf());
        }
        picked
    }

    pub fn pick_multiple_parquet(&mut self, title: &str) -> Option<Vec<PathBuf>> {
        self.pick_multiple_files(title, &["parquet"])
    }

    pub fn pick_save_file(
        &mut self,
        title: &str,
        default_name: &str,
        exts: &[&str],
    ) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(default_name)
            .add_filter("Output file", exts);
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        let picked = dialog.save_file();
        if let Some(p) = &picked
            && let Some(parent) = p.parent()
        {
            self.last_dir = Some(parent.to_path_buf());
        }
        picked
    }

    fn process_worker_events(&mut self) {
        let events = self.worker.drain_events();
        for ev in events {
            match ev {
                WorkerEvent::FileOpened {
                    entry,
                    initial_window,
                } => {
                    let entry = *entry;
                    let num_cols = entry.schema.fields().len();
                    let sql_table = entry.sql_table.clone();
                    let state = FileUiState {
                        entry,
                        window: initial_window,
                        is_filtered: false,
                        visible_cols: vec![true; num_cols],
                        offset: 0,
                        page_size: 200,
                        goto_row_input: "0".to_string(),
                        filter_input: String::new(),
                        sort_col: None,
                        selected_cell: None,
                    };
                    self.files.push(state);
                    self.active_file_idx = Some(self.files.len() - 1);
                    if self.sql_state.query.trim().is_empty() {
                        self.sql_state.query = format!("SELECT * FROM {sql_table} LIMIT 100");
                    }
                    self.status_banner = Some((false, format!("Aperto: {sql_table}")));
                }
                WorkerEvent::WindowLoaded {
                    file_id,
                    window,
                    is_filtered,
                } => {
                    if let Some(f) = self.files.iter_mut().find(|f| f.entry.id == file_id) {
                        f.window = window;
                        f.is_filtered = is_filtered;
                    }
                }
                WorkerEvent::SqlFinished(res) => {
                    self.worker.clear_active_job();
                    self.progress = None;
                    self.sql_state.result_offset = 0;
                    self.sql_state.selected_cell = None;
                    let win = res.slice_rows(0, 200).ok();
                    self.sql_state.result_window = win;
                    self.sql_state.last_result = Some(res);
                }
                WorkerEvent::CsvSchemaInferred { path, schema } => {
                    if self.convert_state.input_path.as_ref() == Some(&path) {
                        self.convert_state.inferred_columns = schema
                            .fields()
                            .iter()
                            .map(|f| (f.name().clone(), f.data_type().clone(), f.is_nullable()))
                            .collect();
                    }
                }
                WorkerEvent::MergeAnalyzed(plan) => {
                    self.merge_state.plan = Some(plan);
                }
                WorkerEvent::Progress(update) => {
                    self.progress = Some(update);
                }
                WorkerEvent::JobDone(msg) => {
                    self.worker.clear_active_job();
                    self.progress = None;
                    self.status_banner = Some((false, msg));
                }
                WorkerEvent::Error(err) => {
                    self.worker.clear_active_job();
                    self.progress = None;
                    self.status_banner = Some((true, err));
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self.active_tab == MainTab::Tools && dropped.iter().all(|p| !is_csv_path(p)) {
            let mut added = false;
            for p in dropped {
                if !self.merge_state.inputs.contains(&p) {
                    self.merge_state.inputs.push(p);
                    added = true;
                }
            }
            if added {
                self.refresh_merge_analysis();
            }
        } else {
            self.open_paths(dropped);
        }
    }
}

impl eframe::App for ParquetUtilsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.process_worker_events();
        self.handle_dropped_files(&ctx);

        if self.pending_window_refresh {
            self.pending_window_refresh = false;
            self.request_active_window();
        }

        let p = self.palette();

        egui::Panel::top("top_bar")
            .frame(theme::header_panel_frame(&p))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::draw_logo_badge(ui, self.logo_tex.as_ref(), 26.0, p.border);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(
                            egui::RichText::new("ParquetUtils")
                                .color(p.brand_navy)
                                .size(self.font_settings.ui_size + 2.0)
                                .strong(),
                        );
                        ui.label(
                            egui::RichText::new("Parquet & CSV Suite")
                                .color(p.accent)
                                .small()
                                .strong(),
                        );
                    });
                    ui.separator();

                    if ui
                        .add(theme::primary_button("+ Apri File...", &p))
                        .clicked()
                        && let Some(paths) = self.pick_multiple_files(
                            "Apri file Parquet o CSV",
                            &["parquet", "csv", "tsv"],
                        )
                    {
                        self.open_paths(paths);
                    }

                    ui.separator();
                    for (tab, label) in [
                        (MainTab::Data, "Dati"),
                        (MainTab::Metadata, "Metadati"),
                        (MainTab::Sql, "Console SQL"),
                        (MainTab::Tools, "Converti & Unisci"),
                    ] {
                        if theme::tab_button(ui, self.active_tab == tab, label, &p).clicked() {
                            self.active_tab = tab;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Impostazioni")
                            .on_hover_text("Dimensione font e tema grafico")
                            .clicked()
                        {
                            self.show_settings = !self.show_settings;
                        }
                        if ui
                            .button(format!("Tema: {}", self.theme_mode.label()))
                            .on_hover_text("Alterna tra tema Chiaro e Scuro")
                            .clicked()
                        {
                            self.theme_mode = self.theme_mode.toggle();
                            theme::apply_theme(&ctx, self.theme_mode, self.font_settings);
                        }
                        let budget = self.worker.budget();
                        ui.label(
                            egui::RichText::new(format!(
                                "{} | Pool: {} | Thread: {}",
                                self.renderer_label,
                                format_bytes(budget.spill_pool_bytes as u64),
                                budget.target_partitions
                            ))
                            .small()
                            .color(p.text_muted),
                        );
                    });
                });

                if let Some(prog) = &self.progress {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        let frac = prog
                            .total_rows
                            .filter(|&t| t > 0)
                            .map(|t| (prog.rows_processed as f32 / t as f32).clamp(0.0, 1.0));
                        let label = format!(
                            "{}{} — {} righe ({:.0} righe/s)",
                            prog.stage,
                            prog.current_file
                                .as_ref()
                                .map(|f| format!(" [{f}]"))
                                .unwrap_or_default(),
                            prog.rows_processed,
                            prog.rows_per_sec
                        );
                        if let Some(f) = frac {
                            ui.add(
                                egui::ProgressBar::new(f)
                                    .fill(p.accent)
                                    .text(label)
                                    .desired_width(420.0),
                            );
                        } else {
                            ui.spinner();
                            ui.label(label);
                        }
                        if ui.button("Annulla").clicked() {
                            self.worker.cancel_active();
                        }
                    });
                } else if self.worker.has_active_job() {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Elaborazione in corso...");
                        if ui.button("Annulla").clicked() {
                            self.worker.cancel_active();
                        }
                    });
                }
            });

        if let Some((is_err, msg)) = self.status_banner.clone() {
            egui::Panel::bottom("status_bar")
                .frame(theme::header_panel_frame(&p))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let color = if is_err { p.danger } else { p.success };
                        ui.colored_label(color, msg);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").clicked() {
                                self.status_banner = None;
                            }
                        });
                    });
                });
        }

        egui::Panel::left("sidebar")
            .frame(theme::sidebar_panel_frame(&p))
            .default_size(255.0)
            .resizable(true)
            .show(ui, |ui| {
                sidebar::show_sidebar(ui, self);
            });

        egui::CentralPanel::default().show(ui, |ui| match self.active_tab {
            MainTab::Data => table::show_data_viewer(ui, self),
            MainTab::Metadata => metadata::show_metadata(ui, self),
            MainTab::Sql => sql::show_sql_console(ui, self),
            MainTab::Tools => tools::show_tools(ui, self),
        });

        self.show_settings_window(&ctx, &p);
    }
}

impl ParquetUtilsApp {
    fn show_settings_window(&mut self, ctx: &egui::Context, p: &TLogTPalette) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        let mut changed = false;

        egui::Window::new("Impostazioni Aspetto")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(340.0)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("Tema").color(p.brand_navy).strong());
                ui.horizontal(|ui| {
                    if ui
                        .radio_value(&mut self.theme_mode, ThemeMode::Light, "Chiaro")
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .radio_value(&mut self.theme_mode, ThemeMode::Dark, "Scuro")
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.label(
                    egui::RichText::new("Dimensione font App (UI)")
                        .color(p.brand_navy)
                        .strong(),
                );
                ui.horizontal(|ui| {
                    if ui.small_button("-").clicked() {
                        self.font_settings.ui_size = (self.font_settings.ui_size - 1.0).max(11.0);
                        changed = true;
                    }
                    if ui
                        .add(
                            egui::Slider::new(&mut self.font_settings.ui_size, 11.0..=22.0)
                                .step_by(0.5)
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui.small_button("+").clicked() {
                        self.font_settings.ui_size = (self.font_settings.ui_size + 1.0).min(22.0);
                        changed = true;
                    }
                });

                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("Dimensione font Visualizzazione (Dati & SQL)")
                        .color(p.brand_navy)
                        .strong(),
                );
                ui.horizontal(|ui| {
                    if ui.small_button("-").clicked() {
                        self.font_settings.view_size =
                            (self.font_settings.view_size - 1.0).max(10.0);
                        changed = true;
                    }
                    if ui
                        .add(
                            egui::Slider::new(&mut self.font_settings.view_size, 10.0..=22.0)
                                .step_by(0.5)
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui.small_button("+").clicked() {
                        self.font_settings.view_size =
                            (self.font_settings.view_size + 1.0).min(22.0);
                        changed = true;
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Ripristina predefiniti").clicked() {
                        self.font_settings = FontSettings::default();
                        changed = true;
                    }
                });
            });

        self.show_settings = open;
        if changed {
            theme::apply_theme(ctx, self.theme_mode, self.font_settings);
        }
    }
}
