use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use parquetutils_core::HardwareBudget;
use parquetutils_core::arrow::datatypes::Schema;
use parquetutils_core::convert::{
    CsvReadOptions, CsvWriteOptions, ParquetWriteOptions, csv_to_parquet, infer_csv_schema,
    parquet_to_csv,
};
use parquetutils_core::inspect::{ParquetFileInfo, inspect_parquet};
use parquetutils_core::merge::{MergeOptions, MergePlan, analyze_merge, merge_parquet_files};
use parquetutils_core::progress::{ProgressCallback, ProgressUpdate};
use parquetutils_core::sql::{QueryResult, SqlEngine, quote_ident, sanitize_sql_identifier};
use parquetutils_core::viewer::{ParquetWindowReader, TableWindow};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub enum FileKind {
    Parquet(ParquetFileInfo),
    Csv,
}

#[derive(Debug, Clone)]
pub struct OpenFileEntry {
    pub id: u64,
    pub path: PathBuf,
    pub display_name: String,
    pub sql_table: String,
    pub kind: FileKind,
    pub file_size_bytes: u64,
    pub schema: parquetutils_core::arrow::datatypes::SchemaRef,
    pub total_rows: Option<u64>,
}

pub enum WorkerEvent {
    FileOpened {
        entry: Box<OpenFileEntry>,
        initial_window: TableWindow,
    },
    WindowLoaded {
        file_id: u64,
        window: TableWindow,
        is_filtered: bool,
    },
    SqlFinished(QueryResult),
    CsvSchemaInferred {
        path: PathBuf,
        schema: Schema,
    },
    MergeAnalyzed(MergePlan),
    Progress(ProgressUpdate),
    JobDone(String),
    Error(String),
}

pub struct WorkerBridge {
    rt: Runtime,
    sql: Arc<SqlEngine>,
    readers: Arc<Mutex<HashMap<u64, ParquetWindowReader>>>,
    next_id: u64,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
    ctx: egui::Context,
    active_cancel: Option<CancellationToken>,
}

impl WorkerBridge {
    pub fn new(ctx: egui::Context, budget: HardwareBudget) -> parquetutils_core::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(budget.target_partitions.max(2))
            .enable_all()
            .build()?;
        let sql = Arc::new(SqlEngine::new(budget)?);
        let (tx, rx) = mpsc::channel();
        Ok(Self {
            rt,
            sql,
            readers: Arc::new(Mutex::new(HashMap::new())),
            next_id: 1,
            tx,
            rx,
            ctx,
            active_cancel: None,
        })
    }

    pub fn reconfigure(
        &mut self,
        budget: HardwareBudget,
        entries: &[OpenFileEntry],
    ) -> parquetutils_core::Result<()> {
        if self.has_active_job() {
            return Err(parquetutils_core::Error::InvalidInput(
                "Attendi o annulla l'operazione in corso prima di modificare il motore".into(),
            ));
        }

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(budget.target_partitions.max(2))
            .enable_all()
            .build()?;
        let sql = Arc::new(SqlEngine::new(budget.clone())?);
        let mut new_readers = HashMap::new();

        rt.block_on(async {
            let mut used = HashSet::new();
            for entry in entries {
                match &entry.kind {
                    FileKind::Parquet(info) => {
                        let name = sql
                            .register_parquet(&entry.sql_table, &entry.path, &used)
                            .await?;
                        used.insert(name);
                        new_readers.insert(
                            entry.id,
                            ParquetWindowReader::new(info.clone(), budget.table_cache_bytes),
                        );
                    }
                    FileKind::Csv => {
                        let delim = if entry
                            .path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                        {
                            b'\t'
                        } else {
                            b','
                        };
                        let name = sql
                            .register_csv(&entry.sql_table, &entry.path, delim, true, &used)
                            .await?;
                        used.insert(name);
                    }
                }
            }
            Ok::<(), parquetutils_core::Error>(())
        })?;

        self.rt = rt;
        self.sql = sql;
        self.readers = Arc::new(Mutex::new(new_readers));
        Ok(())
    }

    pub fn budget(&self) -> &HardwareBudget {
        self.sql.budget()
    }

    pub fn drain_events(&mut self) -> Vec<WorkerEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn has_active_job(&self) -> bool {
        self.active_cancel.is_some()
    }

    pub fn clear_active_job(&mut self) {
        self.active_cancel = None;
    }

    pub fn cancel_active(&mut self) {
        if let Some(token) = &self.active_cancel {
            token.cancel();
        }
    }

    fn new_cancel_token(&mut self) -> CancellationToken {
        if let Some(old) = self.active_cancel.take() {
            old.cancel();
        }
        let token = CancellationToken::new();
        self.active_cancel = Some(token.clone());
        token
    }

    fn progress_cb(&self) -> ProgressCallback {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        Arc::new(move |update| {
            let _ = tx.send(WorkerEvent::Progress(update));
            ctx.request_repaint();
        })
    }

    fn send(&self, ev: WorkerEvent) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }

    pub fn open_files(&mut self, paths: Vec<PathBuf>, existing_tables: HashSet<String>) {
        let mut assigned = Vec::with_capacity(paths.len());
        let mut used = existing_tables;
        for path in paths {
            let id = self.next_id;
            self.next_id += 1;
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("table_{id}"));
            let hint = sanitize_sql_identifier(&stem);
            assigned.push((id, path, hint));
        }

        let sql = self.sql.clone();
        let readers = self.readers.clone();
        let cache_bytes = sql.budget().table_cache_bytes;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();

        self.rt.spawn(async move {
            for (id, path, hint) in assigned {
                let res: parquetutils_core::Result<(OpenFileEntry, TableWindow)> = async {
                    let is_csv = is_csv_path(&path);
                    let display_name = path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    let file_size_bytes = std::fs::metadata(&path)?.len();

                    if is_csv {
                        let delimiter = if path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                        {
                            b'\t'
                        } else {
                            b','
                        };
                        let sql_table = sql
                            .register_csv(&hint, &path, delimiter, true, &used)
                            .await?;
                        used.insert(sql_table.clone());

                        let preview = sql
                            .execute_preview(
                                &format!("SELECT * FROM {sql_table} LIMIT 200"),
                                200,
                                &CancellationToken::new(),
                            )
                            .await?;
                        let schema = preview.schema.clone();
                        let initial_window = preview.slice_rows(0, 200)?;

                        let entry = OpenFileEntry {
                            id,
                            path,
                            display_name,
                            sql_table,
                            kind: FileKind::Csv,
                            file_size_bytes,
                            schema,
                            total_rows: None,
                        };
                        Ok((entry, initial_window))
                    } else {
                        let path_clone = path.clone();
                        let info =
                            tokio::task::spawn_blocking(move || inspect_parquet(&path_clone))
                                .await
                                .map_err(|e| {
                                    parquetutils_core::Error::InvalidInput(e.to_string())
                                })??;
                        let sql_table = sql.register_parquet(&hint, &path, &used).await?;
                        used.insert(sql_table.clone());

                        let schema = info.schema.clone();
                        let total_rows = info.total_rows;
                        let mut reader = ParquetWindowReader::new(info.clone(), cache_bytes);
                        let initial_window = reader.read_window(0, 200, None)?;
                        if let Ok(mut map) = readers.lock() {
                            map.insert(id, reader);
                        }

                        let entry = OpenFileEntry {
                            id,
                            path,
                            display_name,
                            sql_table,
                            kind: FileKind::Parquet(info),
                            file_size_bytes,
                            schema,
                            total_rows: Some(total_rows),
                        };
                        Ok((entry, initial_window))
                    }
                }
                .await;

                match res {
                    Ok((entry, initial_window)) => {
                        let _ = tx.send(WorkerEvent::FileOpened {
                            entry: Box::new(entry),
                            initial_window,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerEvent::Error(e.to_string()));
                    }
                }
                ctx.request_repaint();
            }
        });
    }

    pub fn close_file(&self, file_id: u64, sql_table: String) {
        if let Ok(mut map) = self.readers.lock() {
            map.remove(&file_id);
        }
        let _ = self.sql.deregister(&sql_table);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fetch_window(
        &self,
        entry: OpenFileEntry,
        offset: u64,
        limit: usize,
        visible_cols: Option<Vec<usize>>,
        filter_where: String,
        sort_col: Option<(String, bool)>,
    ) {
        let sql = self.sql.clone();
        let readers = self.readers.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let filter_trimmed = filter_where.trim().to_string();
        let is_filtered = !filter_trimmed.is_empty() || sort_col.is_some();

        self.rt.spawn(async move {
            let res: parquetutils_core::Result<TableWindow> = async {
                if visible_cols.as_ref().is_some_and(|c| c.is_empty()) {
                    return Ok(TableWindow::empty(
                        Arc::new(parquetutils_core::arrow::datatypes::Schema::empty()),
                        entry.total_rows,
                    ));
                }
                if matches!(entry.kind, FileKind::Parquet(_)) && !is_filtered {
                    let readers = readers.clone();
                    let file_id = entry.id;
                    tokio::task::spawn_blocking(move || {
                        let mut guard = readers.lock().map_err(|_| {
                            parquetutils_core::Error::InvalidInput("Reader lock poisoned".into())
                        })?;
                        let reader = guard.get_mut(&file_id).ok_or_else(|| {
                            parquetutils_core::Error::InvalidInput("File not loaded".into())
                        })?;
                        reader.read_window(offset, limit, visible_cols.as_deref())
                    })
                    .await
                    .map_err(|e| parquetutils_core::Error::InvalidInput(e.to_string()))?
                } else {
                    let select_list = match &visible_cols {
                        Some(cols) if !cols.is_empty() => cols
                            .iter()
                            .filter_map(|&idx| entry.schema.fields().get(idx))
                            .map(|f| quote_ident(f.name()))
                            .collect::<Vec<_>>()
                            .join(", "),
                        _ => "*".to_string(),
                    };
                    let mut query = format!("SELECT {select_list} FROM {}", entry.sql_table);
                    if !filter_trimmed.is_empty() {
                        query.push_str(&format!(" WHERE ({filter_trimmed})"));
                    }
                    if let Some((col, asc)) = sort_col {
                        let dir = if asc { "ASC" } else { "DESC" };
                        query.push_str(&format!(" ORDER BY {} {dir}", quote_ident(&col)));
                    }
                    query.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
                    let preview = sql
                        .execute_preview(&query, limit, &CancellationToken::new())
                        .await?;
                    let mut win = preview.slice_rows(0, limit)?;
                    win.offset = offset;
                    win.total_rows = if filter_trimmed.is_empty() {
                        entry.total_rows
                    } else {
                        None
                    };
                    Ok(win)
                }
            }
            .await;

            match res {
                Ok(window) => {
                    let _ = tx.send(WorkerEvent::WindowLoaded {
                        file_id: entry.id,
                        window,
                        is_filtered,
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn run_sql(&mut self, query: String, max_rows: usize) {
        let cancel = self.new_cancel_token();
        let sql = self.sql.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();

        self.rt.spawn(async move {
            match sql.execute_preview(&query, max_rows, &cancel).await {
                Ok(res) => {
                    let _ = tx.send(WorkerEvent::SqlFinished(res));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn export_sql_parquet(
        &mut self,
        query: String,
        output: PathBuf,
        write_opts: ParquetWriteOptions,
        blocked_sources: Vec<PathBuf>,
    ) {
        let cancel = self.new_cancel_token();
        let sql = self.sql.clone();
        let cb = self.progress_cb();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();

        self.rt.spawn(async move {
            let blocked: Vec<&Path> = blocked_sources.iter().map(PathBuf::as_path).collect();
            match sql
                .export_sql_to_parquet(&query, &output, &write_opts, &blocked, Some(cb), &cancel)
                .await
            {
                Ok(rows) => {
                    let _ = tx.send(WorkerEvent::JobDone(format!(
                        "Esportazione query completata: {rows} righe in {}",
                        output.display()
                    )));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn export_sql_csv(
        &mut self,
        query: String,
        output: PathBuf,
        write_opts: CsvWriteOptions,
        blocked_sources: Vec<PathBuf>,
    ) {
        let cancel = self.new_cancel_token();
        let sql = self.sql.clone();
        let cb = self.progress_cb();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();

        self.rt.spawn(async move {
            let blocked: Vec<&Path> = blocked_sources.iter().map(PathBuf::as_path).collect();
            match sql
                .export_sql_to_csv(&query, &output, &write_opts, &blocked, Some(cb), &cancel)
                .await
            {
                Ok(rows) => {
                    let _ = tx.send(WorkerEvent::JobDone(format!(
                        "Esportazione CSV completata: {rows} righe in {}",
                        output.display()
                    )));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn infer_csv(&self, path: PathBuf, opts: CsvReadOptions) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            match infer_csv_schema(&path, &opts) {
                Ok(schema) => {
                    let _ = tx.send(WorkerEvent::CsvSchemaInferred { path, schema });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn convert_parquet_to_csv(
        &mut self,
        input: PathBuf,
        output: PathBuf,
        opts: CsvWriteOptions,
    ) {
        let cancel = self.new_cancel_token();
        let cb = self.progress_cb();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            match parquet_to_csv(&input, &output, &opts, Some(cb), &cancel) {
                Ok(stats) => {
                    let _ = tx.send(WorkerEvent::JobDone(format!(
                        "Conversione Parquet → CSV completata: {} righe in {}",
                        stats.rows_written,
                        output.display()
                    )));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn convert_csv_to_parquet(
        &mut self,
        input: PathBuf,
        output: PathBuf,
        read_opts: CsvReadOptions,
        write_opts: ParquetWriteOptions,
    ) {
        let cancel = self.new_cancel_token();
        let cb = self.progress_cb();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            match csv_to_parquet(&input, &output, &read_opts, &write_opts, Some(cb), &cancel) {
                Ok(stats) => {
                    let _ = tx.send(WorkerEvent::JobDone(format!(
                        "Conversione CSV → Parquet completata: {} righe in {}",
                        stats.rows_written,
                        output.display()
                    )));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn analyze_merge(&self, inputs: Vec<PathBuf>) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            match analyze_merge(&inputs) {
                Ok(plan) => {
                    let _ = tx.send(WorkerEvent::MergeAnalyzed(plan));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn execute_merge(&mut self, inputs: Vec<PathBuf>, output: PathBuf, opts: MergeOptions) {
        let cancel = self.new_cancel_token();
        let cb = self.progress_cb();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            match merge_parquet_files(&inputs, &output, &opts, Some(cb), &cancel) {
                Ok(stats) => {
                    let _ = tx.send(WorkerEvent::JobDone(format!(
                        "Merge completato ({:?}): {} file → {} righe in {}",
                        stats.strategy_used,
                        stats.files_merged,
                        stats.rows_written,
                        output.display()
                    )));
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::Error(e.to_string()));
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn notify_error(&self, msg: String) {
        self.send(WorkerEvent::Error(msg));
    }
}

pub fn is_csv_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("tsv"))
}
