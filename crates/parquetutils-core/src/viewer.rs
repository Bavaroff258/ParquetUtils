use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use datafusion::arrow::array::{RecordBatch, RecordBatchReader};
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::parquet::arrow::ProjectionMask;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use crate::format::{format_batch_grid, format_cell_full};
use crate::inspect::ParquetFileInfo;

const CACHE_PAGE_ROWS: usize = 1024;

#[derive(Debug, Clone)]
pub struct TableWindow {
    pub schema: SchemaRef,
    pub batch: RecordBatch,
    pub rows: Vec<Vec<String>>,
    pub offset: u64,
    pub total_rows: Option<u64>,
}

impl TableWindow {
    pub fn empty(schema: SchemaRef, total_rows: Option<u64>) -> Self {
        Self {
            batch: RecordBatch::new_empty(schema.clone()),
            schema,
            rows: Vec::new(),
            offset: 0,
            total_rows,
        }
    }

    pub fn full_cell(&self, col_idx: usize, row_in_window: usize) -> crate::Result<String> {
        format_cell_full(&self.batch, col_idx, row_in_window)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PageKey {
    page_idx: u64,
    projection_hash: u64,
}

struct CachedPage {
    batch: Arc<RecordBatch>,
    approx_bytes: usize,
}

/// Constant-memory virtualized window reader over arbitrarily large Parquet files.
pub struct ParquetWindowReader {
    info: ParquetFileInfo,
    max_cache_bytes: usize,
    used_cache_bytes: usize,
    cache: HashMap<PageKey, CachedPage>,
    lru: VecDeque<PageKey>,
}

impl ParquetWindowReader {
    pub fn new(info: ParquetFileInfo, max_cache_bytes: usize) -> Self {
        Self {
            info,
            max_cache_bytes: max_cache_bytes.max(4 * 1024 * 1024),
            used_cache_bytes: 0,
            cache: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    pub fn info(&self) -> &ParquetFileInfo {
        &self.info
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.lru.clear();
        self.used_cache_bytes = 0;
    }

    pub fn read_window(
        &mut self,
        offset: u64,
        limit: usize,
        visible_columns: Option<&[usize]>,
    ) -> crate::Result<TableWindow> {
        if visible_columns.is_some_and(|cols| cols.is_empty())
            || limit == 0
            || self.info.total_rows == 0
            || offset >= self.info.total_rows
        {
            let schema = projected_schema(&self.info.schema, visible_columns);
            return Ok(TableWindow::empty(schema, Some(self.info.total_rows)));
        }

        let end = (offset + limit as u64).min(self.info.total_rows);
        let first_page = offset / CACHE_PAGE_ROWS as u64;
        let last_page = (end - 1) / CACHE_PAGE_ROWS as u64;
        let proj_hash = hash_projection(visible_columns);

        let mut slices = Vec::new();
        for page_idx in first_page..=last_page {
            let page_batch = self.load_page(page_idx, proj_hash, visible_columns)?;
            let page_start = page_idx * CACHE_PAGE_ROWS as u64;
            let slice_start = offset.saturating_sub(page_start) as usize;
            let slice_end = (end - page_start).min(page_batch.num_rows() as u64) as usize;
            if slice_end > slice_start {
                slices.push(page_batch.slice(slice_start, slice_end - slice_start));
            }
        }

        let schema = slices
            .first()
            .map(|b| b.schema())
            .unwrap_or_else(|| projected_schema(&self.info.schema, visible_columns));
        let batch = if slices.len() == 1 {
            slices.into_iter().next().expect("checked len == 1")
        } else {
            concat_batches(&schema, &slices)?
        };
        let rows = format_batch_grid(&batch, None)?;

        Ok(TableWindow {
            schema,
            batch,
            rows,
            offset,
            total_rows: Some(self.info.total_rows),
        })
    }

    fn load_page(
        &mut self,
        page_idx: u64,
        projection_hash: u64,
        visible_columns: Option<&[usize]>,
    ) -> crate::Result<Arc<RecordBatch>> {
        let key = PageKey {
            page_idx,
            projection_hash,
        };
        if let Some(entry) = self.cache.get(&key) {
            let batch = entry.batch.clone();
            self.touch_lru(&key);
            return Ok(batch);
        }

        let page_start = page_idx * CACHE_PAGE_ROWS as u64;
        let page_end = (page_start + CACHE_PAGE_ROWS as u64).min(self.info.total_rows);
        let batch = Arc::new(self.decode_range(page_start, page_end, visible_columns)?);
        let approx_bytes = batch.get_array_memory_size().max(1024);

        self.insert_cache(key, batch.clone(), approx_bytes);
        Ok(batch)
    }

    fn decode_range(
        &self,
        start_row: u64,
        end_row: u64,
        visible_columns: Option<&[usize]>,
    ) -> crate::Result<RecordBatch> {
        let wanted = (end_row - start_row) as usize;
        let (rg_indices, local_offset) = matching_row_groups(&self.info, start_row, end_row);
        if rg_indices.is_empty() || wanted == 0 {
            return Ok(RecordBatch::new_empty(projected_schema(
                &self.info.schema,
                visible_columns,
            )));
        }

        let file = File::open(&self.info.path)?;
        let mut builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
        if let Some(cols) = visible_columns {
            let mask = ProjectionMask::roots(builder.parquet_schema(), cols.iter().copied());
            builder = builder.with_projection(mask);
        }
        let reader = builder
            .with_row_groups(rg_indices)
            .with_offset(local_offset)
            .with_limit(wanted)
            .with_batch_size(wanted.clamp(128, 4096))
            .build()?;

        let schema = reader.schema();
        let mut batches = Vec::new();
        for res in reader {
            batches.push(res?);
        }
        if batches.is_empty() {
            Ok(RecordBatch::new_empty(schema))
        } else if batches.len() == 1 {
            Ok(batches.into_iter().next().expect("checked len == 1"))
        } else {
            Ok(concat_batches(&schema, &batches)?)
        }
    }

    fn touch_lru(&mut self, key: &PageKey) {
        if let Some(pos) = self.lru.iter().position(|k| k == key) {
            self.lru.remove(pos);
        }
        self.lru.push_back(key.clone());
    }

    fn insert_cache(&mut self, key: PageKey, batch: Arc<RecordBatch>, approx_bytes: usize) {
        if approx_bytes > self.max_cache_bytes {
            return;
        }
        while self.used_cache_bytes + approx_bytes > self.max_cache_bytes {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(evicted) = self.cache.remove(&oldest) {
                self.used_cache_bytes = self.used_cache_bytes.saturating_sub(evicted.approx_bytes);
            }
        }
        self.used_cache_bytes += approx_bytes;
        self.lru.push_back(key.clone());
        self.cache.insert(
            key,
            CachedPage {
                batch,
                approx_bytes,
            },
        );
    }
}

/// Binary searches cumulative row offsets to identify only the RowGroups overlapping `[start_row, end_row)`.
fn matching_row_groups(
    info: &ParquetFileInfo,
    start_row: u64,
    end_row: u64,
) -> (Vec<usize>, usize) {
    if info.row_groups.is_empty() || start_row >= end_row {
        return (Vec::new(), 0);
    }
    // First row group whose end exceeds `start_row`.
    let first = info
        .row_groups
        .partition_point(|rg| rg.cumulative_row_start + rg.num_rows <= start_row);
    if first >= info.row_groups.len() {
        return (Vec::new(), 0);
    }
    let local_offset =
        start_row.saturating_sub(info.row_groups[first].cumulative_row_start) as usize;
    let mut indices = Vec::new();
    for rg in &info.row_groups[first..] {
        if rg.cumulative_row_start >= end_row {
            break;
        }
        if rg.num_rows > 0 {
            indices.push(rg.index);
        }
    }
    (indices, local_offset)
}

fn projected_schema(schema: &SchemaRef, visible_columns: Option<&[usize]>) -> SchemaRef {
    match visible_columns {
        Some(cols) => match schema.project(cols) {
            Ok(proj) => Arc::new(proj),
            Err(_) => schema.clone(),
        },
        None => schema.clone(),
    }
}

fn hash_projection(visible_columns: Option<&[usize]>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    visible_columns.hash(&mut hasher);
    hasher.finish()
}
