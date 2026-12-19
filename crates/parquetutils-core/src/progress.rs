use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct HardwareBudget {
    pub total_ram_bytes: u64,
    pub logical_cpus: usize,
    pub spill_pool_bytes: usize,
    pub target_partitions: usize,
    pub table_cache_bytes: usize,
}

impl HardwareBudget {
    /// Calibrates memory and thread defaults for 8-16 GB shared-RAM laptops (e.g. i7-1365U)
    /// and Apple Silicon M-series Macs without starving the UI or OS.
    pub fn detect() -> Self {
        Self::with_overrides(None, None)
    }

    /// Builds a hardware budget using optional user overrides (`pool_mib` in MiB, `threads` count).
    pub fn with_overrides(pool_mib: Option<usize>, threads: Option<usize>) -> Self {
        let total_ram_bytes = match System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        ) {
            Ok(mut sys) => {
                sys.refresh_memory();
                sys.total_memory().max(2 * 1024 * 1024 * 1024)
            }
            Err(_) => 8 * 1024 * 1024 * 1024,
        };

        let max_pool_bytes = (total_ram_bytes as usize).max(256 * 1024 * 1024);
        let default_pool_bytes = ((total_ram_bytes as f64 * 0.35) as u64)
            .clamp(256 * 1024 * 1024, 8 * 1024 * 1024 * 1024)
            as usize;
        let spill_pool_bytes = match pool_mib {
            Some(mib) => (mib.saturating_mul(1024 * 1024)).clamp(256 * 1024 * 1024, max_pool_bytes),
            None => default_pool_bytes,
        };

        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let default_partitions = logical_cpus.saturating_sub(2).clamp(1, 8);
        let target_partitions = match threads {
            Some(t) => t.clamp(1, logical_cpus.clamp(1, 64)),
            None => default_partitions,
        };

        Self {
            total_ram_bytes,
            logical_cpus,
            spill_pool_bytes,
            target_partitions,
            table_cache_bytes: 48 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub stage: String,
    pub current_file: Option<String>,
    pub files_done: usize,
    pub files_total: usize,
    pub rows_processed: u64,
    pub total_rows: Option<u64>,
    pub bytes_written: u64,
    pub rows_per_sec: f64,
}

pub type ProgressCallback = Arc<dyn Fn(ProgressUpdate) + Send + Sync>;

pub struct ProgressReporter {
    callback: Option<ProgressCallback>,
    started: Instant,
    last_emit: Instant,
    stage: String,
    current_file: Option<String>,
    files_done: usize,
    files_total: usize,
    rows_processed: u64,
    total_rows: Option<u64>,
    bytes_written: u64,
}

impl ProgressReporter {
    pub fn new(
        stage: impl Into<String>,
        files_total: usize,
        total_rows: Option<u64>,
        callback: Option<ProgressCallback>,
    ) -> Self {
        let now = Instant::now();
        Self {
            callback,
            started: now,
            last_emit: now - Duration::from_secs(1),
            stage: stage.into(),
            current_file: None,
            files_done: 0,
            files_total,
            rows_processed: 0,
            total_rows,
            bytes_written: 0,
        }
    }

    pub fn set_file(&mut self, name: Option<String>, files_done: usize) {
        self.current_file = name;
        self.files_done = files_done;
        self.emit(true);
    }

    pub fn set_stage(&mut self, stage: impl Into<String>) {
        self.stage = stage.into();
        self.emit(true);
    }

    pub fn advance(&mut self, rows: u64, bytes_written: u64) {
        self.rows_processed += rows;
        self.bytes_written = bytes_written;
        self.emit(false);
    }

    pub fn finish(&mut self) {
        self.files_done = self.files_total;
        self.emit(true);
    }

    fn emit(&mut self, force: bool) {
        let Some(cb) = &self.callback else {
            return;
        };
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < Duration::from_millis(60) {
            return;
        }
        self.last_emit = now;
        let elapsed = now.duration_since(self.started).as_secs_f64().max(0.001);
        cb(ProgressUpdate {
            stage: self.stage.clone(),
            current_file: self.current_file.clone(),
            files_done: self.files_done,
            files_total: self.files_total,
            rows_processed: self.rows_processed,
            total_rows: self.total_rows,
            bytes_written: self.bytes_written,
            rows_per_sec: self.rows_processed as f64 / elapsed,
        });
    }
}

pub fn check_cancelled(cancel: &CancellationToken) -> crate::Result<()> {
    if cancel.is_cancelled() {
        Err(crate::Error::Cancelled)
    } else {
        Ok(())
    }
}
