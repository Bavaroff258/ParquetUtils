use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, RecordBatch, RecordBatchReader, StringArray};
use datafusion::arrow::csv::WriterBuilder as CsvArrowWriterBuilder;
use datafusion::arrow::csv::reader::{Format, ReaderBuilder as CsvArrowReaderBuilder};
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::arrow::{ArrowWriter, ProjectionMask};
use datafusion::parquet::basic::{Compression, GzipLevel, ZstdLevel};
use datafusion::parquet::file::properties::{EnabledStatistics, WriterProperties};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;

use crate::progress::{ProgressCallback, ProgressReporter, check_cancelled};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParquetCompression {
    #[default]
    Zstd,
    Snappy,
    Lz4,
    Gzip,
    Uncompressed,
}

impl ParquetCompression {
    pub const ALL: [ParquetCompression; 5] = [
        ParquetCompression::Zstd,
        ParquetCompression::Snappy,
        ParquetCompression::Lz4,
        ParquetCompression::Gzip,
        ParquetCompression::Uncompressed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Zstd => "Zstd",
            Self::Snappy => "Snappy",
            Self::Lz4 => "LZ4",
            Self::Gzip => "Gzip",
            Self::Uncompressed => "Uncompressed",
        }
    }

    pub fn to_parquet(self, zstd_level: i32) -> Compression {
        match self {
            Self::Zstd => {
                Compression::ZSTD(ZstdLevel::try_new(zstd_level.clamp(1, 22)).unwrap_or_default())
            }
            Self::Snappy => Compression::SNAPPY,
            Self::Lz4 => Compression::LZ4_RAW,
            Self::Gzip => Compression::GZIP(GzipLevel::default()),
            Self::Uncompressed => Compression::UNCOMPRESSED,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParquetWriteOptions {
    pub compression: ParquetCompression,
    pub zstd_level: i32,
    pub max_row_group_size: usize,
}

impl Default for ParquetWriteOptions {
    fn default() -> Self {
        Self {
            compression: ParquetCompression::Zstd,
            zstd_level: 3,
            max_row_group_size: 500_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CsvWriteOptions {
    pub delimiter: u8,
    pub has_header: bool,
    pub quote: u8,
    pub null_value: String,
    pub date_format: Option<String>,
    pub timestamp_format: Option<String>,
    pub columns: Option<Vec<usize>>,
}

impl Default for CsvWriteOptions {
    fn default() -> Self {
        Self {
            delimiter: b',',
            has_header: true,
            quote: b'"',
            null_value: String::new(),
            date_format: None,
            timestamp_format: None,
            columns: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CsvReadOptions {
    pub delimiter: u8,
    pub has_header: bool,
    pub quote: u8,
    pub infer_rows: usize,
    pub allow_truncated_rows: bool,
    pub schema_override: Option<SchemaRef>,
}

impl Default for CsvReadOptions {
    fn default() -> Self {
        Self {
            delimiter: b',',
            has_header: true,
            quote: b'"',
            infer_rows: 5_000,
            allow_truncated_rows: false,
            schema_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConvertStats {
    pub rows_written: u64,
    pub output_bytes: u64,
}

pub fn build_writer_properties(opts: &ParquetWriteOptions) -> WriterProperties {
    WriterProperties::builder()
        .set_compression(opts.compression.to_parquet(opts.zstd_level))
        .set_max_row_group_row_count(Some(opts.max_row_group_size.max(1024)))
        .set_statistics_enabled(EnabledStatistics::Page)
        .build()
}

pub fn ensure_not_overwriting(output: &Path, sources: &[&Path]) -> crate::Result<()> {
    let out_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let out_file_name = output
        .file_name()
        .ok_or_else(|| crate::Error::InvalidInput("Output path has no file name".to_string()))?;
    let canonical_out = fs::canonicalize(out_parent)
        .map(|p| p.join(out_file_name))
        .unwrap_or_else(|_| output.to_path_buf());

    for src in sources {
        let canonical_src = fs::canonicalize(src).unwrap_or_else(|_| (*src).to_path_buf());
        if canonical_src == canonical_out {
            return Err(crate::Error::OverwriteSource(output.to_path_buf()));
        }
    }
    Ok(())
}

pub fn create_atomic_temp(output: &Path) -> crate::Result<NamedTempFile> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    Ok(NamedTempFile::new_in(parent)?)
}

pub fn infer_csv_schema(path: &Path, opts: &CsvReadOptions) -> crate::Result<Schema> {
    let file = File::open(path)?;
    let mut format = Format::default()
        .with_header(opts.has_header)
        .with_delimiter(opts.delimiter)
        .with_quote(opts.quote);
    let (schema, _) = format.infer_schema(BufReader::new(file), Some(opts.infer_rows.max(100)))?;

    // Replace purely-null inferred columns with nullable Utf8 so Parquet/Arrow writes stay valid.
    let fields: Vec<Field> = schema
        .fields()
        .iter()
        .map(|f| {
            if *f.data_type() == DataType::Null {
                Field::new(f.name(), DataType::Utf8, true)
            } else {
                f.as_ref().clone()
            }
        })
        .collect();
    let _ = &mut format;
    Ok(Schema::new(fields))
}

pub fn parquet_to_csv(
    input: &Path,
    output: &Path,
    opts: &CsvWriteOptions,
    progress: Option<ProgressCallback>,
    cancel: &CancellationToken,
) -> crate::Result<ConvertStats> {
    ensure_not_overwriting(output, &[input])?;
    check_cancelled(cancel)?;

    let file = File::open(input)?;
    let mut builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let total_rows = builder.metadata().file_metadata().num_rows().max(0) as u64;
    if let Some(cols) = &opts.columns {
        let mask = ProjectionMask::roots(builder.parquet_schema(), cols.iter().copied());
        builder = builder.with_projection(mask);
    }
    let reader = builder.with_batch_size(16_384).build()?;
    let schema = reader.schema();

    let temp = create_atomic_temp(output)?;
    let buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
    let mut csv_builder = CsvArrowWriterBuilder::new()
        .with_header(opts.has_header)
        .with_delimiter(opts.delimiter)
        .with_quote(opts.quote)
        .with_null(opts.null_value.clone());
    if let Some(fmt) = &opts.date_format {
        csv_builder = csv_builder.with_date_format(fmt.clone());
    }
    if let Some(fmt) = &opts.timestamp_format {
        csv_builder = csv_builder.with_timestamp_format(fmt.clone());
    }
    let mut writer = csv_builder.build(buf);

    let mut reporter =
        ProgressReporter::new("Conversione Parquet → CSV", 1, Some(total_rows), progress);
    reporter.set_file(
        input.file_name().map(|s| s.to_string_lossy().into_owned()),
        0,
    );

    let mut rows_written = 0u64;
    let mut wrote_any = false;
    for batch_res in reader {
        check_cancelled(cancel)?;
        let batch = flatten_nested_for_csv(&batch_res?)?;
        let n = batch.num_rows() as u64;
        if n > 0 {
            writer.write(&batch)?;
            wrote_any = true;
            rows_written += n;
            reporter.advance(n, 0);
        }
    }

    if !wrote_any && opts.has_header {
        let flat_empty = flatten_nested_for_csv(&RecordBatch::new_empty(schema))?;
        writer.write(&flat_empty)?;
    }
    writer.into_inner().flush()?;
    temp.persist(output).map_err(|e| e.error)?;
    let output_bytes = fs::metadata(output)?.len();
    reporter.finish();

    Ok(ConvertStats {
        rows_written,
        output_bytes,
    })
}

pub fn csv_to_parquet(
    input: &Path,
    output: &Path,
    read_opts: &CsvReadOptions,
    write_opts: &ParquetWriteOptions,
    progress: Option<ProgressCallback>,
    cancel: &CancellationToken,
) -> crate::Result<ConvertStats> {
    ensure_not_overwriting(output, &[input])?;
    check_cancelled(cancel)?;

    let schema: SchemaRef = match &read_opts.schema_override {
        Some(s) => s.clone(),
        None => Arc::new(infer_csv_schema(input, read_opts)?),
    };

    let format = Format::default()
        .with_header(read_opts.has_header)
        .with_delimiter(read_opts.delimiter)
        .with_quote(read_opts.quote);

    let file = File::open(input)?;
    let reader = CsvArrowReaderBuilder::new(schema.clone())
        .with_format(format)
        .with_batch_size(32_768)
        .with_truncated_rows(read_opts.allow_truncated_rows)
        .build(BufReader::with_capacity(256 * 1024, file))?;

    let temp = create_atomic_temp(output)?;
    let props = build_writer_properties(write_opts);
    let buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
    let mut writer = ArrowWriter::try_new(buf, schema, Some(props))?;

    let mut reporter = ProgressReporter::new("Conversione CSV → Parquet", 1, None, progress);
    reporter.set_file(
        input.file_name().map(|s| s.to_string_lossy().into_owned()),
        0,
    );

    let mut rows_written = 0u64;
    for batch_res in reader {
        check_cancelled(cancel)?;
        let batch = batch_res?;
        let n = batch.num_rows() as u64;
        if n > 0 {
            writer.write(&batch)?;
            rows_written += n;
            reporter.advance(n, writer.bytes_written() as u64);
        }
    }

    writer.close()?;
    temp.persist(output).map_err(|e| e.error)?;
    let output_bytes = fs::metadata(output)?.len();
    reporter.finish();

    Ok(ConvertStats {
        rows_written,
        output_bytes,
    })
}

/// Converts nested Arrow columns (`Struct`, `List`, `Map`) to formatted strings so `arrow_csv::Writer` can export them.
pub(crate) fn flatten_nested_for_csv(batch: &RecordBatch) -> crate::Result<RecordBatch> {
    if !batch
        .schema()
        .fields()
        .iter()
        .any(|f| f.data_type().is_nested())
    {
        return Ok(batch.clone());
    }
    let mut fields = Vec::with_capacity(batch.num_columns());
    let mut cols: Vec<ArrayRef> = Vec::with_capacity(batch.num_columns());
    for (i, field) in batch.schema().fields().iter().enumerate() {
        let col = batch.column(i);
        if field.data_type().is_nested() {
            let formatted = crate::format::format_column_cells(col.as_ref(), None)?;
            let arr: StringArray = formatted
                .into_iter()
                .enumerate()
                .map(|(row, val)| (!col.is_null(row)).then_some(val))
                .collect();
            fields.push(Field::new(
                field.name(),
                DataType::Utf8,
                field.is_nullable(),
            ));
            cols.push(Arc::new(arr));
        } else {
            fields.push(field.as_ref().clone());
            cols.push(col.clone());
        }
    }
    Ok(RecordBatch::try_new(Arc::new(Schema::new(fields)), cols)?)
}
