use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, RecordBatch, StringArray, new_null_array};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef, TimeUnit};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::column::writer::ColumnCloseResult;
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::parquet::file::reader::{FileReader, SerializedFileReader};
use datafusion::parquet::file::writer::SerializedFileWriter;
use datafusion::parquet::schema::types::TypePtr;
use tokio_util::sync::CancellationToken;

use crate::convert::{
    ParquetWriteOptions, build_writer_properties, create_atomic_temp, ensure_not_overwriting,
};
use crate::inspect::{ParquetFileInfo, inspect_parquet};
use crate::progress::{ProgressCallback, ProgressReporter, check_cancelled};

pub const SOURCE_FILE_COLUMN: &str = "_source_file";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeMode {
    /// Chooses raw RowGroup pass-through when compatible & requested, else streaming repack or schema alignment.
    #[default]
    Auto,
    /// Copies raw compressed RowGroups without decoding/re-encoding (requires identical Parquet schemas).
    FastPassThrough,
    /// Streams RecordBatches with identical schema to re-pack RowGroups and/or change compression.
    StreamRepack,
    /// Aligns differing schemas by column name, widening compatible types and null-filling missing columns.
    AlignByName,
}

#[derive(Debug, Clone)]
pub struct TypeConflict {
    pub column: String,
    pub types_seen: Vec<String>,
    pub resolved_type: String,
}

#[derive(Debug, Clone)]
pub struct MergePlan {
    pub files: Vec<ParquetFileInfo>,
    pub total_rows: u64,
    pub total_input_bytes: u64,
    pub identical_arrow_schema: bool,
    pub can_passthrough_row_groups: bool,
    pub unified_schema: SchemaRef,
    pub conflicts: Vec<TypeConflict>,
}

#[derive(Debug, Clone)]
pub struct MergeOptions {
    pub mode: MergeMode,
    pub write_opts: ParquetWriteOptions,
    pub add_source_file_column: bool,
    pub allow_recompression_passthrough_fallback: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            mode: MergeMode::Auto,
            write_opts: ParquetWriteOptions::default(),
            add_source_file_column: false,
            allow_recompression_passthrough_fallback: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MergeStats {
    pub strategy_used: MergeMode,
    pub files_merged: usize,
    pub rows_written: u64,
    pub output_bytes: u64,
}

pub fn analyze_merge(inputs: &[PathBuf]) -> crate::Result<MergePlan> {
    if inputs.len() < 2 {
        return Err(crate::Error::InvalidInput(
            "Select at least 2 Parquet files to merge".to_string(),
        ));
    }

    let mut files = Vec::with_capacity(inputs.len());
    let mut parquet_schemas: Vec<TypePtr> = Vec::with_capacity(inputs.len());
    let mut total_rows = 0u64;
    let mut total_input_bytes = 0u64;

    for path in inputs {
        let info = inspect_parquet(path)?;
        total_rows += info.total_rows;
        total_input_bytes += info.file_size_bytes;
        let raw_reader = SerializedFileReader::new(File::open(path)?)?;
        parquet_schemas.push(
            raw_reader
                .metadata()
                .file_metadata()
                .schema_descr()
                .root_schema_ptr(),
        );
        files.push(info);
    }

    let first_schema = &files[0].schema;
    let identical_arrow_schema = files.iter().all(|f| &f.schema == first_schema);
    let can_passthrough_row_groups =
        identical_arrow_schema && parquet_schemas.iter().all(|s| s == &parquet_schemas[0]);

    let (unified_schema, conflicts) = if identical_arrow_schema {
        (first_schema.clone(), Vec::new())
    } else {
        unify_schemas(&files)
    };

    Ok(MergePlan {
        files,
        total_rows,
        total_input_bytes,
        identical_arrow_schema,
        can_passthrough_row_groups,
        unified_schema,
        conflicts,
    })
}

pub fn merge_parquet_files(
    inputs: &[PathBuf],
    output: &Path,
    opts: &MergeOptions,
    progress: Option<ProgressCallback>,
    cancel: &CancellationToken,
) -> crate::Result<MergeStats> {
    let source_refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
    ensure_not_overwriting(output, &source_refs)?;
    check_cancelled(cancel)?;

    let plan = analyze_merge(inputs)?;
    let chosen = resolve_strategy(&plan, opts)?;

    match chosen {
        MergeMode::FastPassThrough => {
            merge_passthrough(&plan, output, progress, cancel)?;
            let output_bytes = fs::metadata(output)?.len();
            Ok(MergeStats {
                strategy_used: MergeMode::FastPassThrough,
                files_merged: plan.files.len(),
                rows_written: plan.total_rows,
                output_bytes,
            })
        }
        MergeMode::StreamRepack | MergeMode::AlignByName => {
            let rows_written = merge_streaming(&plan, output, opts, chosen, progress, cancel)?;
            let output_bytes = fs::metadata(output)?.len();
            Ok(MergeStats {
                strategy_used: chosen,
                files_merged: plan.files.len(),
                rows_written,
                output_bytes,
            })
        }
        MergeMode::Auto => unreachable!("resolve_strategy always picks a concrete mode"),
    }
}

fn resolve_strategy(plan: &MergePlan, opts: &MergeOptions) -> crate::Result<MergeMode> {
    if opts.add_source_file_column {
        return match opts.mode {
            MergeMode::FastPassThrough => Err(crate::Error::InvalidInput(
                "Fast pass-through cannot add _source_file column; use StreamRepack or AlignByName"
                    .to_string(),
            )),
            _ => Ok(MergeMode::AlignByName),
        };
    }

    match opts.mode {
        MergeMode::Auto => {
            if plan.can_passthrough_row_groups {
                Ok(MergeMode::FastPassThrough)
            } else if plan.identical_arrow_schema {
                Ok(MergeMode::StreamRepack)
            } else {
                Ok(MergeMode::AlignByName)
            }
        }
        MergeMode::FastPassThrough => {
            if plan.can_passthrough_row_groups {
                Ok(MergeMode::FastPassThrough)
            } else if opts.allow_recompression_passthrough_fallback {
                Ok(if plan.identical_arrow_schema {
                    MergeMode::StreamRepack
                } else {
                    MergeMode::AlignByName
                })
            } else {
                Err(crate::Error::InvalidInput(
                    "Files do not have identical Parquet schemas for fast pass-through".to_string(),
                ))
            }
        }
        MergeMode::StreamRepack => {
            if plan.identical_arrow_schema {
                Ok(MergeMode::StreamRepack)
            } else {
                Ok(MergeMode::AlignByName)
            }
        }
        MergeMode::AlignByName => Ok(MergeMode::AlignByName),
    }
}

/// Zero-decode RowGroup copy across identical Parquet schemas.
fn merge_passthrough(
    plan: &MergePlan,
    output: &Path,
    progress: Option<ProgressCallback>,
    cancel: &CancellationToken,
) -> crate::Result<()> {
    let first_reader = SerializedFileReader::new(File::open(&plan.files[0].path)?)?;
    let first_file_meta = first_reader.metadata().file_metadata();
    let root_schema = first_file_meta.schema_descr().root_schema_ptr();
    let props = Arc::new(
        WriterProperties::builder()
            .set_key_value_metadata(first_file_meta.key_value_metadata().cloned())
            .build(),
    );

    let temp = create_atomic_temp(output)?;
    let out_buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
    let mut writer = SerializedFileWriter::new(out_buf, root_schema, props)?;

    let mut reporter = ProgressReporter::new(
        "Merge Fast Path (copia RowGroup)",
        plan.files.len(),
        Some(plan.total_rows),
        progress,
    );

    for (file_idx, info) in plan.files.iter().enumerate() {
        check_cancelled(cancel)?;
        reporter.set_file(
            info.path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned()),
            file_idx,
        );

        let src_file = File::open(&info.path)?;
        let reader = SerializedFileReader::new(src_file.try_clone()?)?;
        for rg_idx in 0..reader.num_row_groups() {
            check_cancelled(cancel)?;
            let rg_reader = reader.get_row_group(rg_idx)?;
            let rg_rows = rg_reader.metadata().num_rows().max(0) as u64;
            let mut rg_writer = writer.next_row_group()?;

            for col_idx in 0..rg_reader.num_columns() {
                let col_meta = rg_reader.metadata().column(col_idx);
                let close = ColumnCloseResult {
                    bytes_written: col_meta.compressed_size().max(0) as u64,
                    rows_written: rg_rows,
                    metadata: col_meta.clone(),
                    bloom_filter: None,
                    column_index: None,
                    offset_index: None,
                };
                rg_writer.append_column(&src_file, close)?;
            }
            rg_writer.close()?;
            reporter.advance(rg_rows, 0);
        }
    }

    writer.close()?;
    temp.persist(output).map_err(|e| e.error)?;
    reporter.finish();
    Ok(())
}

/// Streaming merge with optional schema alignment and/or re-packing + recompression.
fn merge_streaming(
    plan: &MergePlan,
    output: &Path,
    opts: &MergeOptions,
    strategy: MergeMode,
    progress: Option<ProgressCallback>,
    cancel: &CancellationToken,
) -> crate::Result<u64> {
    let target_schema = if opts.add_source_file_column {
        let mut fields = plan.unified_schema.fields().to_vec();
        if !fields.iter().any(|f| f.name() == SOURCE_FILE_COLUMN) {
            fields.push(Arc::new(Field::new(
                SOURCE_FILE_COLUMN,
                DataType::Utf8,
                false,
            )));
        }
        Arc::new(Schema::new(fields))
    } else {
        plan.unified_schema.clone()
    };

    let temp = create_atomic_temp(output)?;
    let props = build_writer_properties(&opts.write_opts);
    let buf = BufWriter::with_capacity(256 * 1024, temp.as_file().try_clone()?);
    let mut writer = ArrowWriter::try_new(buf, target_schema.clone(), Some(props))?;

    let stage_label = match strategy {
        MergeMode::StreamRepack => "Merge Streaming (Re-pack)",
        _ => "Merge Flessibile (Allineamento Schemi)",
    };
    let mut reporter = ProgressReporter::new(
        stage_label,
        plan.files.len(),
        Some(plan.total_rows),
        progress,
    );

    let mut rows_written = 0u64;
    for (file_idx, info) in plan.files.iter().enumerate() {
        check_cancelled(cancel)?;
        let file_label = info
            .path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("file_{file_idx}"));
        reporter.set_file(Some(file_label.clone()), file_idx);

        let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(&info.path)?)?
            .with_batch_size(32_768)
            .build()?;

        let mapper =
            FileColumnMapper::build(&info.schema, &target_schema, opts.add_source_file_column);

        for batch_res in reader {
            check_cancelled(cancel)?;
            let batch = batch_res?;
            if batch.num_rows() == 0 {
                continue;
            }
            let adapted = if strategy == MergeMode::StreamRepack && !opts.add_source_file_column {
                batch
            } else {
                mapper.adapt(&batch, &target_schema, &file_label)?
            };
            let n = adapted.num_rows() as u64;
            writer.write(&adapted)?;
            rows_written += n;
            reporter.advance(n, writer.bytes_written() as u64);
        }
    }

    writer.close()?;
    temp.persist(output).map_err(|e| e.error)?;
    reporter.finish();
    Ok(rows_written)
}

enum ColumnPlan {
    Copy(usize),
    Cast {
        src_idx: usize,
        target_type: DataType,
    },
    NullFill(DataType),
    SourceFile,
}

struct FileColumnMapper {
    plans: Vec<ColumnPlan>,
}

impl FileColumnMapper {
    fn build(src: &SchemaRef, dst: &SchemaRef, with_source_file: bool) -> Self {
        let mut by_name: HashMap<&str, (usize, &DataType)> =
            HashMap::with_capacity(src.fields().len());
        for (i, f) in src.fields().iter().enumerate() {
            by_name.insert(f.name().as_str(), (i, f.data_type()));
        }

        let plans = dst
            .fields()
            .iter()
            .map(|dst_field| {
                if with_source_file
                    && dst_field.name() == SOURCE_FILE_COLUMN
                    && !by_name.contains_key(SOURCE_FILE_COLUMN)
                {
                    return ColumnPlan::SourceFile;
                }
                match by_name.get(dst_field.name().as_str()) {
                    Some(&(src_idx, src_type)) if src_type == dst_field.data_type() => {
                        ColumnPlan::Copy(src_idx)
                    }
                    Some(&(src_idx, _)) => ColumnPlan::Cast {
                        src_idx,
                        target_type: dst_field.data_type().clone(),
                    },
                    None => ColumnPlan::NullFill(dst_field.data_type().clone()),
                }
            })
            .collect();

        Self { plans }
    }

    fn adapt(
        &self,
        batch: &RecordBatch,
        dst_schema: &SchemaRef,
        file_label: &str,
    ) -> crate::Result<RecordBatch> {
        let num_rows = batch.num_rows();
        let mut cols: Vec<ArrayRef> = Vec::with_capacity(self.plans.len());

        for plan in &self.plans {
            let col: ArrayRef = match plan {
                ColumnPlan::Copy(idx) => batch.column(*idx).clone(),
                ColumnPlan::Cast {
                    src_idx,
                    target_type,
                } => cast(batch.column(*src_idx), target_type)?,
                ColumnPlan::NullFill(dt) => new_null_array(dt, num_rows),
                ColumnPlan::SourceFile => Arc::new(StringArray::from(vec![file_label; num_rows])),
            };
            cols.push(col);
        }

        Ok(RecordBatch::try_new(dst_schema.clone(), cols)?)
    }
}

fn unify_schemas(files: &[ParquetFileInfo]) -> (SchemaRef, Vec<TypeConflict>) {
    let mut order: Vec<String> = Vec::new();
    let mut types_per_col: HashMap<String, Vec<(DataType, bool)>> = HashMap::new();

    for file in files {
        let mut present = HashMap::new();
        for f in file.schema.fields() {
            if !types_per_col.contains_key(f.name()) {
                order.push(f.name().clone());
                types_per_col.insert(f.name().clone(), Vec::new());
            }
            types_per_col
                .get_mut(f.name())
                .expect("inserted")
                .push((f.data_type().clone(), f.is_nullable()));
            present.insert(f.name().as_str(), ());
        }
    }

    let mut fields = Vec::with_capacity(order.len());
    let mut conflicts = Vec::new();

    for name in order {
        let entries = &types_per_col[&name];
        let missing_in_some_file = entries.len() < files.len();
        let mut nullable = missing_in_some_file || entries.iter().any(|(_, n)| *n);
        let mut current = entries[0].0.clone();
        let mut had_incompatible_fallback = false;

        for (dt, _) in &entries[1..] {
            let (next, fallback) = promote_type(&current, dt);
            if fallback {
                had_incompatible_fallback = true;
            }
            current = next;
        }
        if current == DataType::Null {
            current = DataType::Utf8;
            nullable = true;
        }

        if had_incompatible_fallback {
            let mut seen = Vec::new();
            for (dt, _) in entries {
                let s = format!("{dt}");
                if !seen.contains(&s) {
                    seen.push(s);
                }
            }
            conflicts.push(TypeConflict {
                column: name.clone(),
                types_seen: seen,
                resolved_type: format!("{current}"),
            });
        }

        fields.push(Field::new(name, current, nullable));
    }

    (Arc::new(Schema::new(fields)), conflicts)
}

/// Returns `(promoted_type, was_incompatible_utf8_fallback)`.
fn promote_type(a: &DataType, b: &DataType) -> (DataType, bool) {
    if a == b {
        return (a.clone(), false);
    }
    if *a == DataType::Null {
        return (b.clone(), false);
    }
    if *b == DataType::Null {
        return (a.clone(), false);
    }

    use DataType::*;
    match (a, b) {
        // Signed integer widening
        (Int8, Int16 | Int32 | Int64) | (Int16, Int32 | Int64) | (Int32, Int64) => {
            (b.clone(), false)
        }
        (Int16 | Int32 | Int64, Int8) | (Int32 | Int64, Int16) | (Int64, Int32) => {
            (a.clone(), false)
        }

        // Unsigned integer widening
        (UInt8, UInt16 | UInt32 | UInt64) | (UInt16, UInt32 | UInt64) | (UInt32, UInt64) => {
            (b.clone(), false)
        }
        (UInt16 | UInt32 | UInt64, UInt8) | (UInt32 | UInt64, UInt16) | (UInt64, UInt32) => {
            (a.clone(), false)
        }

        // Mixed signed + unsigned integers
        (Int8 | Int16 | Int32, UInt8) | (UInt8, Int8 | Int16 | Int32) => {
            let signed_bits = int_bits(a).max(int_bits(b));
            (signed_for_bits(signed_bits.max(16)), false)
        }
        (Int8 | Int16 | Int32 | Int64, UInt16 | UInt32)
        | (UInt16 | UInt32, Int8 | Int16 | Int32 | Int64) => {
            let need = (u_bits(a, b) + 1).max(int_bits_any(a)).max(int_bits_any(b));
            if need <= 64 {
                (signed_for_bits(need), false)
            } else {
                (Decimal128(20, 0), false)
            }
        }
        (Int8 | Int16 | Int32 | Int64, UInt64) | (UInt64, Int8 | Int16 | Int32 | Int64) => {
            (Decimal128(20, 0), false)
        }

        // Float widening & Int -> Float64
        (Float16, Float32 | Float64) | (Float32, Float64) => (b.clone(), false),
        (Float32 | Float64, Float16) | (Float64, Float32) => (a.clone(), false),
        (
            Int8 | Int16 | Int32 | Int64 | UInt8 | UInt16 | UInt32 | UInt64,
            Float16 | Float32 | Float64,
        )
        | (
            Float16 | Float32 | Float64,
            Int8 | Int16 | Int32 | Int64 | UInt8 | UInt16 | UInt32 | UInt64,
        ) => (Float64, false),

        // String family
        (LargeUtf8, Utf8 | Utf8View) | (Utf8 | Utf8View, LargeUtf8) => (LargeUtf8, false),
        (Utf8, Utf8View) | (Utf8View, Utf8) => (Utf8, false),

        // Binary family
        (LargeBinary, Binary | BinaryView) | (Binary | BinaryView, LargeBinary) => {
            (LargeBinary, false)
        }
        (Binary, BinaryView) | (BinaryView, Binary) => (Binary, false),

        // Temporal widening
        (Date32, Date64) | (Date64, Date32) => (Date64, false),
        (Date32 | Date64, Timestamp(u, tz)) | (Timestamp(u, tz), Date32 | Date64) => {
            (Timestamp(*u, tz.clone()), false)
        }
        (Timestamp(u1, tz1), Timestamp(u2, tz2)) if tz1 == tz2 => {
            (Timestamp(finer_unit(*u1, *u2), tz1.clone()), false)
        }

        // Incompatible types fall back safely to Utf8 with warning metadata.
        _ => (Utf8, true),
    }
}

fn int_bits(dt: &DataType) -> u8 {
    match dt {
        DataType::Int8 => 8,
        DataType::Int16 => 16,
        DataType::Int32 => 32,
        DataType::Int64 => 64,
        _ => 0,
    }
}

fn int_bits_any(dt: &DataType) -> u8 {
    match dt {
        DataType::Int8 | DataType::UInt8 => 8,
        DataType::Int16 | DataType::UInt16 => 16,
        DataType::Int32 | DataType::UInt32 => 32,
        DataType::Int64 | DataType::UInt64 => 64,
        _ => 0,
    }
}

fn u_bits(a: &DataType, b: &DataType) -> u8 {
    let ua = match a {
        DataType::UInt8 => 8,
        DataType::UInt16 => 16,
        DataType::UInt32 => 32,
        DataType::UInt64 => 64,
        _ => 0,
    };
    let ub = match b {
        DataType::UInt8 => 8,
        DataType::UInt16 => 16,
        DataType::UInt32 => 32,
        DataType::UInt64 => 64,
        _ => 0,
    };
    ua.max(ub)
}

fn signed_for_bits(bits: u8) -> DataType {
    match bits {
        0..=8 => DataType::Int8,
        9..=16 => DataType::Int16,
        17..=32 => DataType::Int32,
        _ => DataType::Int64,
    }
}

fn finer_unit(a: TimeUnit, b: TimeUnit) -> TimeUnit {
    use TimeUnit::*;
    match (a, b) {
        (Nanosecond, _) | (_, Nanosecond) => Nanosecond,
        (Microsecond, _) | (_, Microsecond) => Microsecond,
        (Millisecond, _) | (_, Millisecond) => Millisecond,
        (Second, Second) => Second,
    }
}
