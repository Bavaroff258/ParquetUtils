use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};

use datafusion::arrow::datatypes::SchemaRef;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::file::metadata::ParquetMetaData;

#[derive(Debug, Clone)]
pub struct ColumnSummary {
    pub index: usize,
    pub name: String,
    pub arrow_type: String,
    pub nullable: bool,
    pub physical_types: Vec<String>,
    pub codecs: Vec<String>,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub null_count: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct RowGroupSummary {
    pub index: usize,
    pub num_rows: u64,
    pub cumulative_row_start: u64,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub codecs: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParquetFileInfo {
    pub path: PathBuf,
    pub file_size_bytes: u64,
    pub total_rows: u64,
    pub num_row_groups: usize,
    pub created_by: Option<String>,
    pub parquet_version: i32,
    pub schema: SchemaRef,
    pub columns: Vec<ColumnSummary>,
    pub row_groups: Vec<RowGroupSummary>,
}

/// Reads only the Parquet footer (`O(1)` regardless of file size) without decoding data pages.
pub fn inspect_parquet(path: &Path) -> crate::Result<ParquetFileInfo> {
    let file = File::open(path)?;
    let file_size_bytes = file.metadata()?.len();
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let metadata: &ParquetMetaData = builder.metadata();
    let schema = builder.schema().clone();
    let file_meta = metadata.file_metadata();

    let mut row_groups = Vec::with_capacity(metadata.num_row_groups());
    let mut cumulative_row_start: u64 = 0;

    // Aggregate leaf-column metrics by top-level root column name prefix so nested types work too.
    let num_fields = schema.fields().len();
    let mut col_codecs: Vec<BTreeSet<String>> = vec![BTreeSet::new(); num_fields];
    let mut col_phys: Vec<BTreeSet<String>> = vec![BTreeSet::new(); num_fields];
    let mut col_comp_bytes = vec![0u64; num_fields];
    let mut col_uncomp_bytes = vec![0u64; num_fields];
    let mut col_nulls: Vec<Option<u64>> = vec![Some(0); num_fields];

    // Map Parquet leaf column index -> top-level Arrow field index by root path name.
    let parquet_descr = file_meta.schema_descr();
    let leaf_to_field: Vec<Option<usize>> = parquet_descr
        .columns()
        .iter()
        .map(|col_descr| {
            let root_name = col_descr.path().parts().first()?;
            schema.fields().iter().position(|f| f.name() == root_name)
        })
        .collect();

    for (rg_idx, rg) in metadata.row_groups().iter().enumerate() {
        let num_rows = rg.num_rows().max(0) as u64;
        let mut rg_codecs = BTreeSet::new();
        for (leaf_idx, col_chunk) in rg.columns().iter().enumerate() {
            let codec_str = format!("{:?}", col_chunk.compression());
            rg_codecs.insert(codec_str.clone());
            if let Some(Some(field_idx)) = leaf_to_field.get(leaf_idx) {
                let idx = *field_idx;
                col_codecs[idx].insert(codec_str);
                col_phys[idx].insert(format!("{:?}", col_chunk.column_type()));
                col_comp_bytes[idx] += col_chunk.compressed_size().max(0) as u64;
                col_uncomp_bytes[idx] += col_chunk.uncompressed_size().max(0) as u64;
                match (
                    col_nulls[idx],
                    col_chunk.statistics().and_then(|s| s.null_count_opt()),
                ) {
                    (Some(acc), Some(n)) => col_nulls[idx] = Some(acc + n),
                    _ => col_nulls[idx] = None,
                }
            }
        }
        row_groups.push(RowGroupSummary {
            index: rg_idx,
            num_rows,
            cumulative_row_start,
            compressed_bytes: rg.compressed_size().max(0) as u64,
            uncompressed_bytes: rg.total_byte_size().max(0) as u64,
            codecs: rg_codecs.into_iter().collect(),
        });
        cumulative_row_start += num_rows;
    }

    let columns = schema
        .fields()
        .iter()
        .enumerate()
        .map(|(i, field)| ColumnSummary {
            index: i,
            name: field.name().clone(),
            arrow_type: format!("{}", field.data_type()),
            nullable: field.is_nullable(),
            physical_types: col_phys[i].iter().cloned().collect(),
            codecs: col_codecs[i].iter().cloned().collect(),
            compressed_bytes: col_comp_bytes[i],
            uncompressed_bytes: col_uncomp_bytes[i],
            null_count: col_nulls[i],
        })
        .collect();

    Ok(ParquetFileInfo {
        path: path.to_path_buf(),
        file_size_bytes,
        total_rows: file_meta.num_rows().max(0) as u64,
        num_row_groups: metadata.num_row_groups(),
        created_by: file_meta.created_by().map(ToOwned::to_owned),
        parquet_version: file_meta.version(),
        schema,
        columns,
        row_groups,
    })
}
