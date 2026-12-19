use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use mimalloc::MiMalloc;
use parquetutils_core::HardwareBudget;
use parquetutils_core::convert::{
    CsvReadOptions, CsvWriteOptions, ParquetCompression, ParquetWriteOptions, csv_to_parquet,
    parquet_to_csv,
};
use parquetutils_core::format::format_bytes;
use parquetutils_core::inspect::inspect_parquet;
use parquetutils_core::merge::{MergeMode, MergeOptions, analyze_merge, merge_parquet_files};
use parquetutils_core::progress::{ProgressCallback, ProgressUpdate};
use parquetutils_core::sql::{SqlEngine, sanitize_sql_identifier};
use parquetutils_core::viewer::{ParquetWindowReader, TableWindow};
use tokio_util::sync::CancellationToken;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[derive(Parser)]
#[command(
    name = "parquetutils-cli",
    version,
    about = "Fast Parquet reader, SQL query runner, CSV converter and merger"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum CompressionArg {
    Zstd,
    Snappy,
    Lz4,
    Gzip,
    None,
}

impl From<CompressionArg> for ParquetCompression {
    fn from(value: CompressionArg) -> Self {
        match value {
            CompressionArg::Zstd => Self::Zstd,
            CompressionArg::Snappy => Self::Snappy,
            CompressionArg::Lz4 => Self::Lz4,
            CompressionArg::Gzip => Self::Gzip,
            CompressionArg::None => Self::Uncompressed,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum MergeModeArg {
    Auto,
    Fast,
    Repack,
    Align,
}

impl From<MergeModeArg> for MergeMode {
    fn from(value: MergeModeArg) -> Self {
        match value {
            MergeModeArg::Auto => Self::Auto,
            MergeModeArg::Fast => Self::FastPassThrough,
            MergeModeArg::Repack => Self::StreamRepack,
            MergeModeArg::Align => Self::AlignByName,
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Inspect Parquet metadata, schema and optional RowGroups without decoding data
    Info {
        file: PathBuf,
        #[arg(long)]
        row_groups: bool,
    },
    /// View a slice of rows using virtualized RowGroup windowing
    View {
        file: PathBuf,
        #[arg(long, default_value_t = 0)]
        offset: u64,
        #[arg(long, default_value_t = 25)]
        limit: usize,
        #[arg(long, value_delimiter = ',')]
        columns: Option<Vec<String>>,
    },
    /// Run a SQL query across one or more Parquet/CSV files (`-f path` or `-f alias=path`)
    Query {
        sql: String,
        #[arg(short = 'f', long = "file", required = true)]
        files: Vec<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(short = 'o', long = "out")]
        out: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CompressionArg::Zstd)]
        compression: CompressionArg,
    },
    /// Convert a Parquet file to CSV in streaming mode
    ToCsv {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value = ",")]
        delimiter: String,
        #[arg(long)]
        no_header: bool,
        #[arg(long, default_value = "")]
        null_value: String,
        #[arg(long, value_delimiter = ',')]
        columns: Option<Vec<String>>,
    },
    /// Convert a CSV file to Parquet in streaming mode
    FromCsv {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value = ",")]
        delimiter: String,
        #[arg(long)]
        no_header: bool,
        #[arg(long, default_value_t = 5000)]
        infer_rows: usize,
        #[arg(long)]
        allow_truncated: bool,
        #[arg(long, value_enum, default_value_t = CompressionArg::Zstd)]
        compression: CompressionArg,
        #[arg(long, default_value_t = 3)]
        zstd_level: i32,
        #[arg(long, default_value_t = 500_000)]
        row_group_rows: usize,
    },
    /// Merge multiple Parquet files into a single Parquet file
    Merge {
        #[arg(required = true, num_args = 2..)]
        inputs: Vec<PathBuf>,
        #[arg(short = 'o', long = "output")]
        output: PathBuf,
        #[arg(long, value_enum, default_value_t = MergeModeArg::Auto)]
        mode: MergeModeArg,
        #[arg(long, value_enum, default_value_t = CompressionArg::Zstd)]
        compression: CompressionArg,
        #[arg(long, default_value_t = 3)]
        zstd_level: i32,
        #[arg(long, default_value_t = 500_000)]
        row_group_rows: usize,
        #[arg(long)]
        source_file_col: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

fn parse_delimiter(s: &str) -> parquetutils_core::Result<u8> {
    let resolved = match s {
        "\\t" | "tab" => b'\t',
        other if other.len() == 1 => other.as_bytes()[0],
        other => {
            return Err(parquetutils_core::Error::InvalidInput(format!(
                "Delimiter must be a single ASCII byte or '\\t', got: {other:?}"
            )));
        }
    };
    Ok(resolved)
}

fn resolve_column_indices(
    schema: &parquetutils_core::arrow::datatypes::SchemaRef,
    names: &[String],
) -> parquetutils_core::Result<Vec<usize>> {
    names
        .iter()
        .map(|name| {
            schema.index_of(name).map_err(|_| {
                parquetutils_core::Error::InvalidInput(format!("Column not found: {name}"))
            })
        })
        .collect()
}

fn print_window(win: &TableWindow) {
    let headers: Vec<String> = win
        .schema
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in &win.rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) {
                *w = (*w).max(cell.chars().count().min(40));
            }
        }
    }

    let fmt_row = |cells: &[String]| -> String {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let w = widths.get(i).copied().unwrap_or(10);
                let clean = c.replace(['\n', '\r'], " ");
                format!("{clean:<w$}")
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };

    println!("{}", fmt_row(&headers));
    let sep: String = widths
        .iter()
        .map(|&w| "-".repeat(w))
        .collect::<Vec<_>>()
        .join("-+-");
    println!("{sep}");
    for row in &win.rows {
        println!("{}", fmt_row(row));
    }
}

fn stderr_progress() -> ProgressCallback {
    Arc::new(|p: ProgressUpdate| {
        let pct = p
            .total_rows
            .filter(|&t| t > 0)
            .map(|t| format!(" ({:.1}%)", (p.rows_processed as f64 / t as f64) * 100.0))
            .unwrap_or_default();
        eprint!(
            "\r{}: {} righe{} | {:.0} righe/s   ",
            p.stage, p.rows_processed, pct, p.rows_per_sec
        );
    })
}

fn install_ctrl_c() -> CancellationToken {
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            c.cancel();
        }
    });
    cancel
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("\nErrore: {err}");
        std::process::exit(1);
    }
}

async fn run() -> parquetutils_core::Result<()> {
    let cli = Cli::parse();
    let cancel = install_ctrl_c();

    match cli.command {
        Command::Info { file, row_groups } => {
            let info = inspect_parquet(&file)?;
            println!("File: {}", info.path.display());
            println!(
                "Dimensione: {} | Righe: {} | RowGroups: {} | Parquet v{}",
                format_bytes(info.file_size_bytes),
                info.total_rows,
                info.num_row_groups,
                info.parquet_version
            );
            if let Some(created) = &info.created_by {
                println!("Creato da: {created}");
            }
            println!("\nColonne ({}):", info.columns.len());
            for c in &info.columns {
                println!(
                    "  [{:>2}] {:<24} {:<16} null={:<10} codec={:<14} comp={}/{}",
                    c.index,
                    c.name,
                    c.arrow_type,
                    c.null_count
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "?".into()),
                    c.codecs.join(","),
                    format_bytes(c.compressed_bytes),
                    format_bytes(c.uncompressed_bytes)
                );
            }
            if row_groups {
                println!("\nRowGroups ({}):", info.row_groups.len());
                for rg in &info.row_groups {
                    println!(
                        "  RG {:>4}: start={:<10} rows={:<10} comp={} uncomp={} codecs={}",
                        rg.index,
                        rg.cumulative_row_start,
                        rg.num_rows,
                        format_bytes(rg.compressed_bytes),
                        format_bytes(rg.uncompressed_bytes),
                        rg.codecs.join(",")
                    );
                }
            }
        }
        Command::View {
            file,
            offset,
            limit,
            columns,
        } => {
            let info = inspect_parquet(&file)?;
            let col_indices = columns
                .as_deref()
                .map(|names| resolve_column_indices(&info.schema, names))
                .transpose()?;
            let mut reader = ParquetWindowReader::new(info, 48 * 1024 * 1024);
            let win = reader.read_window(offset, limit, col_indices.as_deref())?;
            print_window(&win);
            if let Some(total) = win.total_rows {
                println!(
                    "\nMostrate {} righe (offset {offset} / totale {total})",
                    win.rows.len()
                );
            }
        }
        Command::Query {
            sql,
            files,
            limit,
            out,
            compression,
        } => {
            let engine = SqlEngine::new(HardwareBudget::detect())?;
            let mut used_names = HashSet::new();
            let mut source_paths = Vec::new();
            for spec in &files {
                let (alias, path_str) = match spec.split_once('=') {
                    Some((a, p)) => (a.to_string(), p),
                    None => {
                        let p = Path::new(spec);
                        let stem = p
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "table".to_string());
                        (sanitize_sql_identifier(&stem), spec.as_str())
                    }
                };
                let path = PathBuf::from(path_str);
                let is_csv = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv")
                });
                let registered = if is_csv {
                    let delim = if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
                    {
                        b'\t'
                    } else {
                        b','
                    };
                    engine
                        .register_csv(&alias, &path, delim, true, &used_names)
                        .await?
                } else {
                    engine.register_parquet(&alias, &path, &used_names).await?
                };
                eprintln!("Tabella registrata: {registered} -> {}", path.display());
                used_names.insert(registered);
                source_paths.push(path);
            }

            if let Some(out_path) = out {
                let blocked: Vec<&Path> = source_paths.iter().map(PathBuf::as_path).collect();
                let is_csv_out = out_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
                let rows = if is_csv_out {
                    engine
                        .export_sql_to_csv(
                            &sql,
                            &out_path,
                            &CsvWriteOptions::default(),
                            &blocked,
                            Some(stderr_progress()),
                            &cancel,
                        )
                        .await?
                } else {
                    let write_opts = ParquetWriteOptions {
                        compression: compression.into(),
                        ..Default::default()
                    };
                    engine
                        .export_sql_to_parquet(
                            &sql,
                            &out_path,
                            &write_opts,
                            &blocked,
                            Some(stderr_progress()),
                            &cancel,
                        )
                        .await?
                };
                eprintln!();
                println!("Esportate {rows} righe in {}", out_path.display());
            } else {
                let res = engine.execute_preview(&sql, limit, &cancel).await?;
                let win = res.slice_rows(0, limit)?;
                print_window(&win);
                println!(
                    "\n{} righe mostrati{} in {:.2?}",
                    res.total_rows,
                    if res.truncated {
                        " (troncato al limite)"
                    } else {
                        ""
                    },
                    res.elapsed
                );
            }
        }
        Command::ToCsv {
            input,
            output,
            delimiter,
            no_header,
            null_value,
            columns,
        } => {
            let delim = parse_delimiter(&delimiter)?;
            let col_indices = if let Some(names) = columns {
                let info = inspect_parquet(&input)?;
                Some(resolve_column_indices(&info.schema, &names)?)
            } else {
                None
            };
            let opts = CsvWriteOptions {
                delimiter: delim,
                has_header: !no_header,
                null_value,
                columns: col_indices,
                ..Default::default()
            };
            let stats = tokio::task::spawn_blocking(move || {
                parquet_to_csv(&input, &output, &opts, Some(stderr_progress()), &cancel)
            })
            .await
            .map_err(|e| parquetutils_core::Error::InvalidInput(e.to_string()))??;
            eprintln!();
            println!(
                "Completato: {} righe scritte ({})",
                stats.rows_written,
                format_bytes(stats.output_bytes)
            );
        }
        Command::FromCsv {
            input,
            output,
            delimiter,
            no_header,
            infer_rows,
            allow_truncated,
            compression,
            zstd_level,
            row_group_rows,
        } => {
            let delim = parse_delimiter(&delimiter)?;
            let read_opts = CsvReadOptions {
                delimiter: delim,
                has_header: !no_header,
                infer_rows,
                allow_truncated_rows: allow_truncated,
                ..Default::default()
            };
            let write_opts = ParquetWriteOptions {
                compression: compression.into(),
                zstd_level,
                max_row_group_size: row_group_rows,
            };
            let stats = tokio::task::spawn_blocking(move || {
                csv_to_parquet(
                    &input,
                    &output,
                    &read_opts,
                    &write_opts,
                    Some(stderr_progress()),
                    &cancel,
                )
            })
            .await
            .map_err(|e| parquetutils_core::Error::InvalidInput(e.to_string()))??;
            eprintln!();
            println!(
                "Completato: {} righe convertite ({})",
                stats.rows_written,
                format_bytes(stats.output_bytes)
            );
        }
        Command::Merge {
            inputs,
            output,
            mode,
            compression,
            zstd_level,
            row_group_rows,
            source_file_col,
            dry_run,
        } => {
            let plan = analyze_merge(&inputs)?;
            println!(
                "Analisi merge: {} file | {} righe totali | {} input | schema identico: {} | fast pass-through: {}",
                plan.files.len(),
                plan.total_rows,
                format_bytes(plan.total_input_bytes),
                plan.identical_arrow_schema,
                plan.can_passthrough_row_groups
            );
            if !plan.conflicts.is_empty() {
                println!("Conflitti di tipo risolti verso Utf8:");
                for c in &plan.conflicts {
                    println!(
                        "  - {}: {:?} -> {}",
                        c.column, c.types_seen, c.resolved_type
                    );
                }
            }
            if dry_run {
                return Ok(());
            }
            let opts = MergeOptions {
                mode: mode.into(),
                write_opts: ParquetWriteOptions {
                    compression: compression.into(),
                    zstd_level,
                    max_row_group_size: row_group_rows,
                },
                add_source_file_column: source_file_col,
                allow_recompression_passthrough_fallback: true,
            };
            let stats = tokio::task::spawn_blocking(move || {
                merge_parquet_files(&inputs, &output, &opts, Some(stderr_progress()), &cancel)
            })
            .await
            .map_err(|e| parquetutils_core::Error::InvalidInput(e.to_string()))??;
            eprintln!();
            println!(
                "Merge completato ({:?}): {} file -> {} righe ({})",
                stats.strategy_used,
                stats.files_merged,
                stats.rows_written,
                format_bytes(stats.output_bytes)
            );
        }
    }

    Ok(())
}
