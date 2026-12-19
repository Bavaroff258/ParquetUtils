use std::collections::HashSet;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::csv::WriterBuilder as CsvArrowWriterBuilder;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::execution::disk_manager::{DiskManagerBuilder, DiskManagerMode};
use datafusion::execution::memory_pool::FairSpillPool;
use datafusion::execution::runtime_env::RuntimeEnvBuilder;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::prelude::{
    CsvReadOptions as DfCsvReadOptions, ParquetReadOptions, SessionConfig, SessionContext,
};
use futures::StreamExt;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::convert::{
    CsvWriteOptions, ParquetWriteOptions, build_writer_properties, create_atomic_temp,
    ensure_not_overwriting, flatten_nested_for_csv,
};
use crate::format::format_batch_grid;
use crate::progress::{HardwareBudget, ProgressCallback, ProgressReporter, check_cancelled};

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    pub total_rows: usize,
    pub truncated: bool,
    pub elapsed: Duration,
}

impl QueryResult {
    pub fn slice_rows(
        &self,
        offset: usize,
        limit: usize,
    ) -> crate::Result<crate::viewer::TableWindow> {
        if limit == 0 || offset >= self.total_rows {
            return Ok(crate::viewer::TableWindow::empty(
                self.schema.clone(),
                Some(self.total_rows as u64),
            ));
        }

        let mut remaining_skip = offset;
        let mut remaining_take = limit;
        let mut slices = Vec::new();

        for batch in &self.batches {
            let n = batch.num_rows();
            if remaining_skip >= n {
                remaining_skip -= n;
                continue;
            }
            let take = (n - remaining_skip).min(remaining_take);
            slices.push(batch.slice(remaining_skip, take));
            remaining_skip = 0;
            remaining_take -= take;
            if remaining_take == 0 {
                break;
            }
        }

        let batch = if slices.is_empty() {
            RecordBatch::new_empty(self.schema.clone())
        } else if slices.len() == 1 {
            slices.into_iter().next().expect("checked len == 1")
        } else {
            datafusion::arrow::compute::concat_batches(&self.schema, &slices)?
        };
        let rows = format_batch_grid(&batch, None)?;

        Ok(crate::viewer::TableWindow {
            schema: self.schema.clone(),
            batch,
            rows,
            offset: offset as u64,
            total_rows: Some(self.total_rows as u64),
        })
    }
}

pub struct SqlEngine {
    ctx: SessionContext,
    budget: HardwareBudget,
    _spill_dir: TempDir,
}

impl SqlEngine {
    pub fn new(budget: HardwareBudget) -> crate::Result<Self> {
        let spill_dir = tempfile::Builder::new()
            .prefix("parquetutils-spill-")
            .tempdir()?;

        let disk_manager =
            DiskManagerBuilder::default().with_mode(DiskManagerMode::Directories(vec![
                spill_dir.path().to_path_buf(),
            ]));
        let runtime = RuntimeEnvBuilder::new()
            .with_memory_pool(Arc::new(FairSpillPool::new(budget.spill_pool_bytes)))
            .with_disk_manager_builder(disk_manager)
            .build_arc()?;

        let config = SessionConfig::new()
            .with_target_partitions(budget.target_partitions)
            .with_information_schema(true);

        let ctx = SessionContext::new_with_config_rt(config, runtime);
        Ok(Self {
            ctx,
            budget,
            _spill_dir: spill_dir,
        })
    }

    pub fn budget(&self) -> &HardwareBudget {
        &self.budget
    }

    pub async fn register_parquet(
        &self,
        preferred_name: &str,
        path: &Path,
        existing_names: &HashSet<String>,
    ) -> crate::Result<String> {
        let table_name = unique_sql_identifier(preferred_name, existing_names);
        let path_str = path
            .to_str()
            .ok_or_else(|| crate::Error::InvalidInput("Non-UTF-8 file path".to_string()))?;
        self.ctx
            .register_parquet(&table_name, path_str, ParquetReadOptions::default())
            .await?;
        Ok(table_name)
    }

    pub async fn register_csv(
        &self,
        preferred_name: &str,
        path: &Path,
        delimiter: u8,
        has_header: bool,
        existing_names: &HashSet<String>,
    ) -> crate::Result<String> {
        let table_name = unique_sql_identifier(preferred_name, existing_names);
        let path_str = path
            .to_str()
            .ok_or_else(|| crate::Error::InvalidInput("Non-UTF-8 file path".to_string()))?;
        let opts = DfCsvReadOptions::new()
            .delimiter(delimiter)
            .has_header(has_header);
        self.ctx.register_csv(&table_name, path_str, opts).await?;
        Ok(table_name)
    }

    pub fn deregister(&self, table_name: &str) -> crate::Result<()> {
        self.ctx.deregister_table(table_name)?;
        Ok(())
    }

    pub async fn execute_preview(
        &self,
        sql: &str,
        max_rows: usize,
        cancel: &CancellationToken,
    ) -> crate::Result<QueryResult> {
        let started = Instant::now();
        check_cancelled(cancel)?;

        let df = self.ctx.sql(sql).await?;
        let schema: SchemaRef = Arc::new(df.schema().as_arrow().clone());
        let mut stream = df.execute_stream().await?;

        let mut batches = Vec::new();
        let mut total_rows = 0usize;
        let mut truncated = false;

        while let Some(next) = stream.next().await {
            check_cancelled(cancel)?;
            let batch = next?;
            if batch.num_rows() == 0 {
                continue;
            }
            let remaining = max_rows.saturating_sub(total_rows);
            if remaining == 0 {
                truncated = true;
                break;
            }
            if batch.num_rows() > remaining {
                batches.push(batch.slice(0, remaining));
                total_rows += remaining;
                truncated = true;
                break;
            }
            total_rows += batch.num_rows();
            batches.push(batch);
        }

        Ok(QueryResult {
            schema,
            batches,
            total_rows,
            truncated,
            elapsed: started.elapsed(),
        })
    }

    pub async fn export_sql_to_parquet(
        &self,
        sql: &str,
        output: &Path,
        write_opts: &ParquetWriteOptions,
        blocked_sources: &[&Path],
        progress: Option<ProgressCallback>,
        cancel: &CancellationToken,
    ) -> crate::Result<u64> {
        ensure_not_overwriting(output, blocked_sources)?;
        check_cancelled(cancel)?;

        let df = self.ctx.sql(sql).await?;
        let schema: SchemaRef = Arc::new(df.schema().as_arrow().clone());
        let mut stream = df.execute_stream().await?;

        let temp = create_atomic_temp(output)?;
        let props = build_writer_properties(write_opts);
        let buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
        let mut writer = ArrowWriter::try_new(buf, schema, Some(props))?;
        let mut reporter = ProgressReporter::new("Esportazione query → Parquet", 1, None, progress);
        let mut rows = 0u64;

        while let Some(next) = stream.next().await {
            check_cancelled(cancel)?;
            let batch = next?;
            let n = batch.num_rows() as u64;
            writer.write(&batch)?;
            rows += n;
            reporter.advance(n, writer.bytes_written() as u64);
        }

        writer.close()?;
        temp.persist(output).map_err(|e| e.error)?;
        reporter.finish();
        Ok(rows)
    }

    pub async fn export_sql_to_csv(
        &self,
        sql: &str,
        output: &Path,
        opts: &CsvWriteOptions,
        blocked_sources: &[&Path],
        progress: Option<ProgressCallback>,
        cancel: &CancellationToken,
    ) -> crate::Result<u64> {
        ensure_not_overwriting(output, blocked_sources)?;
        check_cancelled(cancel)?;

        let df = self.ctx.sql(sql).await?;
        let schema: SchemaRef = Arc::new(df.schema().as_arrow().clone());
        let mut stream = df.execute_stream().await?;

        let temp = create_atomic_temp(output)?;
        let buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
        let mut builder = CsvArrowWriterBuilder::new()
            .with_header(opts.has_header)
            .with_delimiter(opts.delimiter)
            .with_quote(opts.quote)
            .with_null(opts.null_value.clone());
        if let Some(fmt) = &opts.date_format {
            builder = builder.with_date_format(fmt.clone());
        }
        if let Some(fmt) = &opts.timestamp_format {
            builder = builder.with_timestamp_format(fmt.clone());
        }
        let mut writer = builder.build(buf);

        let mut reporter = ProgressReporter::new("Esportazione query → CSV", 1, None, progress);
        let mut rows = 0u64;
        let mut wrote_any = false;

        while let Some(next) = stream.next().await {
            check_cancelled(cancel)?;
            let batch = flatten_nested_for_csv(&next?)?;
            let n = batch.num_rows() as u64;
            if n > 0 {
                writer.write(&batch)?;
                wrote_any = true;
                rows += n;
                reporter.advance(n, 0);
            }
        }
        if !wrote_any && opts.has_header {
            let flat_empty = flatten_nested_for_csv(&RecordBatch::new_empty(schema))?;
            writer.write(&flat_empty)?;
        }
        writer.into_inner().flush()?;
        temp.persist(output).map_err(|e| e.error)?;
        reporter.finish();
        Ok(rows)
    }
}

pub fn sanitize_sql_identifier(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (i, ch) in raw.chars().enumerate() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if i == 0 && ch.is_ascii_digit() {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "table".to_string()
    } else {
        trimmed.to_string()
    }
}

fn unique_sql_identifier(preferred: &str, existing: &HashSet<String>) -> String {
    let base = sanitize_sql_identifier(preferred);
    if !existing.contains(&base) {
        return base;
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base}_{idx}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        idx += 1;
    }
}

/// Quotes a SQL identifier safely for DataFusion queries.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
