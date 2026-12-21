use std::collections::HashSet;
use std::path::PathBuf;

use parquetutils_core::HardwareBudget;
use parquetutils_core::arrow::datatypes::DataType;
use parquetutils_core::convert::ParquetCompression;
use parquetutils_core::format::format_bytes;
use parquetutils_core::merge::{MergeMode, MergePlan};
use parquetutils_core::progress::ProgressUpdate;
use parquetutils_core::sql::QueryResult;
use parquetutils_core::viewer::TableWindow;

use crate::settings::{AppSettings, RendererPref};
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
    pub active_renderer: eframe::Renderer,
    pub theme_mode: ThemeMode,
    pub font_settings: FontSettings,
    pub renderer_pref: RendererPref,
    pub pool_auto: bool,
    pub pool_mib_input: usize,
    pub threads_auto: bool,
    pub threads_input: usize,
    pub show_settings: bool,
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
        active_renderer: eframe::Renderer,
        saved: AppSettings,
        initial_files: Vec<PathBuf>,
    ) -> Result<Self, String> {
        let theme_mode = saved.theme;
        let font_settings = saved.fonts;
        theme::apply_theme(&cc.egui_ctx, theme_mode, font_settings);

        let budget = HardwareBudget::with_overrides(saved.pool_mib, saved.threads);
        let pool_auto = saved.pool_mib.is_none();
        let pool_mib_input = (budget.spill_pool_bytes / (1024 * 1024)).max(256);
        let threads_auto = saved.threads.is_none();
        let threads_input = budget.target_partitions.max(1);

        let worker = WorkerBridge::new(cc.egui_ctx.clone(), budget)
            .map_err(|e| format!("Failed to initialize ParquetUtils engine: {e}"))?;

        let mut app = Self {
            worker,
            renderer_label,
            active_renderer,
            theme_mode,
            font_settings,
            renderer_pref: saved.renderer,
            pool_auto,
            pool_mib_input,
            threads_auto,
            threads_input,
            show_settings: false,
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
                let ui_size = self.font_settings.ui_size;
                let active_tab = self.active_tab;
                let theme_label = self.theme_mode.label();
                let budget = self.worker.budget();
                let hw_info = format!(
                    "{} | Pool: {} | Thread: {}",
                    self.renderer_label,
                    format_bytes(budget.spill_pool_bytes as u64),
                    budget.target_partitions
                );

                let mut open_files_clicked = false;
                let mut selected_tab = None;
                let mut toggle_settings = false;
                let mut toggle_theme = false;

                egui::Sides::new().shrink_right().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(
                                egui::RichText::new("ParquetUtils")
                                    .color(p.brand_navy)
                                    .size(ui_size + 2.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new("Parquet & CSV Suite")
                                    .color(p.accent)
                                    .small()
                                    .strong(),
                            );
                        });
                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);

                        if ui
                            .add(theme::primary_button("+ Apri File...", &p))
                            .clicked()
                        {
                            open_files_clicked = true;
                        }

                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        for (tab, label) in [
                            (MainTab::Data, "Dati"),
                            (MainTab::Metadata, "Metadati"),
                            (MainTab::Sql, "Console SQL"),
                            (MainTab::Tools, "Converti & Unisci"),
                        ] {
                            if theme::tab_button(ui, active_tab == tab, label, &p).clicked() {
                                selected_tab = Some(tab);
                            }
                        }
                    },
                    |ui| {
                        if ui
                            .button("Impostazioni")
                            .on_hover_text("Dimensione font, tema grafico e motore")
                            .clicked()
                        {
                            toggle_settings = true;
                        }
                        if ui
                            .button(format!("Tema: {theme_label}"))
                            .on_hover_text("Alterna tra tema Chiaro e Scuro")
                            .clicked()
                        {
                            toggle_theme = true;
                        }
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&hw_info).small().color(p.text_muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&hw_info);
                    },
                );

                if open_files_clicked
                    && let Some(paths) = self
                        .pick_multiple_files("Apri file Parquet o CSV", &["parquet", "csv", "tsv"])
                {
                    self.open_paths(paths);
                }
                if let Some(tab) = selected_tab {
                    self.active_tab = tab;
                }
                if toggle_settings {
                    self.show_settings = !self.show_settings;
                }
                if toggle_theme {
                    self.theme_mode = self.theme_mode.toggle();
                    theme::apply_theme(&ctx, self.theme_mode, self.font_settings);
                    self.save_settings();
                }

                if let Some(prog) = &self.progress {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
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
                            let bar_w = (ui.available_width() - 90.0).clamp(180.0, 480.0);
                            ui.add(
                                egui::ProgressBar::new(f)
                                    .fill(p.accent)
                                    .text(label)
                                    .desired_width(bar_w),
                            );
                        } else {
                            ui.spinner();
                            ui.add(egui::Label::new(label).truncate());
                        }
                        if ui.button("Annulla").clicked() {
                            self.worker.cancel_active();
                        }
                    });
                } else if self.worker.has_active_job() {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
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
                    egui::Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            let color = if is_err { p.danger } else { p.success };
                            ui.add(
                                egui::Label::new(egui::RichText::new(&msg).color(color)).truncate(),
                            )
                            .on_hover_text(&msg);
                        },
                        |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("Chiudi avviso")
                                .clicked()
                            {
                                self.status_banner = None;
                            }
                        },
                    );
                });
        }

        egui::Panel::left("sidebar")
            .frame(theme::sidebar_panel_frame(&p))
            .default_size(255.0)
            .min_size(210.0)
            .resizable(true)
            .show(ui, |ui| {
                sidebar::show_sidebar(ui, self);
            });

        egui::CentralPanel::default()
            .frame(theme::central_panel_frame(&p))
            .show(ui, |ui| match self.active_tab {
                MainTab::Data => table::show_data_viewer(ui, self),
                MainTab::Metadata => metadata::show_metadata(ui, self),
                MainTab::Sql => sql::show_sql_console(ui, self),
                MainTab::Tools => tools::show_tools(ui, self),
            });

        self.show_settings_window(&ctx, &p);
    }
}

impl ParquetUtilsApp {
    fn current_settings(&self) -> AppSettings {
        AppSettings {
            theme: self.theme_mode,
            fonts: self.font_settings,
            renderer: self.renderer_pref,
            pool_mib: (!self.pool_auto).then_some(self.pool_mib_input),
            threads: (!self.threads_auto).then_some(self.threads_input),
        }
    }

    fn save_settings(&self) {
        self.current_settings().save();
    }

    fn apply_engine_settings(&mut self) {
        let pool_mib = (!self.pool_auto).then_some(self.pool_mib_input);
        let threads = (!self.threads_auto).then_some(self.threads_input);
        let budget = HardwareBudget::with_overrides(pool_mib, threads);
        let entries: Vec<OpenFileEntry> = self.files.iter().map(|f| f.entry.clone()).collect();
        match self.worker.reconfigure(budget.clone(), &entries) {
            Ok(()) => {
                self.pool_mib_input = (budget.spill_pool_bytes / (1024 * 1024)).max(256);
                self.threads_input = budget.target_partitions;
                self.save_settings();
                self.status_banner = Some((
                    false,
                    format!(
                        "Motore aggiornato: Pool {} | Thread: {}",
                        format_bytes(budget.spill_pool_bytes as u64),
                        budget.target_partitions
                    ),
                ));
            }
            Err(err) => {
                self.status_banner = Some((true, err.to_string()));
            }
        }
    }

    fn renderer_requires_restart(&self) -> bool {
        let target = match self.renderer_pref {
            RendererPref::Glow => eframe::Renderer::Glow,
            RendererPref::Wgpu => eframe::Renderer::Wgpu,
            RendererPref::Auto => {
                if cfg!(target_os = "windows") {
                    eframe::Renderer::Glow
                } else {
                    eframe::Renderer::Wgpu
                }
            }
        };
        target != self.active_renderer
    }

    fn show_settings_window(&mut self, ctx: &egui::Context, p: &TLogTPalette) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        let mut ui_changed = false;
        let mut apply_engine = false;
        let mut restart_now = false;

        let max_ram_mib =
            ((self.worker.budget().total_ram_bytes / (1024 * 1024)) as usize).max(512);
        let max_cpus = self.worker.budget().logical_cpus.clamp(1, 64);
        let busy = self.worker.has_active_job();

        let win_w = (self.font_settings.ui_size * 31.0).max(430.0);

        egui::Window::new("Impostazioni")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(win_w)
            .min_width(win_w)
            .show(ctx, |ui| {
                let step_side = ui.spacing().interact_size.y;
                let step_size = egui::vec2(step_side, step_side);

                ui.label(
                    egui::RichText::new("Aspetto e Font")
                        .color(p.brand_navy)
                        .strong(),
                );
                ui.add_space(4.0);

                egui::Grid::new("settings_appearance_grid")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Tema").color(p.text_muted));
                        ui.horizontal(|ui| {
                            if ui
                                .radio_value(&mut self.theme_mode, ThemeMode::Light, "Chiaro")
                                .changed()
                            {
                                ui_changed = true;
                            }
                            if ui
                                .radio_value(&mut self.theme_mode, ThemeMode::Dark, "Scuro")
                                .changed()
                            {
                                ui_changed = true;
                            }
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Font App (UI)").color(p.text_muted));
                        ui.horizontal(|ui| {
                            if ui.add_sized(step_size, egui::Button::new("-")).clicked() {
                                self.font_settings.ui_size =
                                    (self.font_settings.ui_size - 1.0).max(11.0);
                                ui_changed = true;
                            }
                            if ui
                                .add(
                                    egui::Slider::new(&mut self.font_settings.ui_size, 11.0..=22.0)
                                        .step_by(0.5)
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                ui_changed = true;
                            }
                            if ui.add_sized(step_size, egui::Button::new("+")).clicked() {
                                self.font_settings.ui_size =
                                    (self.font_settings.ui_size + 1.0).min(22.0);
                                ui_changed = true;
                            }
                        });
                        ui.end_row();

                        ui.label(egui::RichText::new("Font Dati & SQL").color(p.text_muted));
                        ui.horizontal(|ui| {
                            if ui.add_sized(step_size, egui::Button::new("-")).clicked() {
                                self.font_settings.view_size =
                                    (self.font_settings.view_size - 1.0).max(10.0);
                                ui_changed = true;
                            }
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut self.font_settings.view_size,
                                        10.0..=22.0,
                                    )
                                    .step_by(0.5)
                                    .suffix(" px"),
                                )
                                .changed()
                            {
                                ui_changed = true;
                            }
                            if ui.add_sized(step_size, egui::Button::new("+")).clicked() {
                                self.font_settings.view_size =
                                    (self.font_settings.view_size + 1.0).min(22.0);
                                ui_changed = true;
                            }
                        });
                        ui.end_row();
                    });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.label(
                    egui::RichText::new("Motore & Prestazioni")
                        .color(p.brand_navy)
                        .strong(),
                );
                ui.add_space(4.0);

                egui::Grid::new("settings_engine_grid")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        if ui.checkbox(&mut self.pool_auto, "Pool RAM Auto").changed()
                            && self.pool_auto
                        {
                            let auto_b = HardwareBudget::detect();
                            self.pool_mib_input =
                                (auto_b.spill_pool_bytes / (1024 * 1024)).max(256);
                        }
                        ui.add_enabled(
                            !self.pool_auto,
                            egui::Slider::new(&mut self.pool_mib_input, 256..=max_ram_mib)
                                .suffix(" MiB"),
                        );
                        ui.end_row();

                        if ui.checkbox(&mut self.threads_auto, "Thread Auto").changed()
                            && self.threads_auto
                        {
                            let auto_b = HardwareBudget::detect();
                            self.threads_input = auto_b.target_partitions;
                        }
                        ui.add_enabled(
                            !self.threads_auto,
                            egui::Slider::new(&mut self.threads_input, 1..=max_cpus),
                        );
                        ui.end_row();

                        ui.label(egui::RichText::new("Renderer grafico").color(p.text_muted));
                        egui::ComboBox::from_id_salt("renderer_pref_combo")
                            .width(190.0)
                            .selected_text(self.renderer_pref.label())
                            .show_ui(ui, |ui| {
                                for pref in
                                    [RendererPref::Auto, RendererPref::Glow, RendererPref::Wgpu]
                                {
                                    if ui
                                        .selectable_value(
                                            &mut self.renderer_pref,
                                            pref,
                                            pref.label(),
                                        )
                                        .changed()
                                    {
                                        self.save_settings();
                                    }
                                }
                            });
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Limite spill DataFusion: {:.2} GiB (RAM fisica: {})",
                        self.pool_mib_input as f64 / 1024.0,
                        format_bytes(self.worker.budget().total_ram_bytes)
                    ))
                    .small()
                    .color(p.text_muted),
                );

                if self.renderer_requires_restart() {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("Il cambio di renderer richiede il riavvio dell'app.")
                            .small()
                            .color(p.warning),
                    );
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, theme::primary_button("Applica Pool e Thread", p))
                        .on_hover_text("Applica subito i limiti RAM e thread senza riavviare")
                        .clicked()
                    {
                        apply_engine = true;
                    }
                    if self.renderer_requires_restart()
                        && ui
                            .add_enabled(!busy, egui::Button::new("Salva e Riavvia"))
                            .clicked()
                    {
                        restart_now = true;
                    }
                    if ui.button("Ripristina predefiniti").clicked() {
                        self.theme_mode = ThemeMode::Light;
                        self.font_settings = FontSettings::default();
                        self.renderer_pref = RendererPref::Auto;
                        self.pool_auto = true;
                        self.threads_auto = true;
                        let auto_b = HardwareBudget::detect();
                        self.pool_mib_input = (auto_b.spill_pool_bytes / (1024 * 1024)).max(256);
                        self.threads_input = auto_b.target_partitions;
                        ui_changed = true;
                        if !busy {
                            apply_engine = true;
                        }
                    }
                });
            });

        self.show_settings = open;
        if ui_changed {
            theme::apply_theme(ctx, self.theme_mode, self.font_settings);
            self.save_settings();
        }
        if apply_engine {
            self.apply_engine_settings();
        }
        if restart_now {
            self.save_settings();
            if let Ok(exe) = std::env::current_exe() {
                let paths = self.open_file_paths();
                if std::process::Command::new(exe).args(paths).spawn().is_ok() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}
