use datafusion::arrow::array::{Array, RecordBatch};
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};

const DEFAULT_MAX_CELL_CHARS: usize = 256;

fn truncate_chars(s: String, max_chars: Option<usize>) -> String {
    let Some(limit) = max_chars else {
        return s;
    };
    match s.char_indices().nth(limit) {
        Some((idx, _)) => {
            let mut out = s[..idx].to_string();
            out.push('…');
            out
        }
        None => s,
    }
}

pub fn format_column_cells(
    array: &dyn Array,
    max_chars: Option<usize>,
) -> crate::Result<Vec<String>> {
    let options = FormatOptions::default().with_null("NULL");
    let formatter = ArrayFormatter::try_new(array, &options)?;
    let mut out = Vec::with_capacity(array.len());
    for row in 0..array.len() {
        if array.is_null(row) {
            out.push("NULL".to_string());
        } else {
            out.push(truncate_chars(formatter.value(row).to_string(), max_chars));
        }
    }
    Ok(out)
}

pub fn format_batch_grid(
    batch: &RecordBatch,
    max_chars: Option<usize>,
) -> crate::Result<Vec<Vec<String>>> {
    let limit = max_chars.or(Some(DEFAULT_MAX_CELL_CHARS));
    let num_rows = batch.num_rows();
    let num_cols = batch.num_columns();
    if num_rows == 0 || num_cols == 0 {
        return Ok(vec![Vec::new(); num_rows]);
    }

    let mut col_strings = Vec::with_capacity(num_cols);
    for col in batch.columns() {
        col_strings.push(format_column_cells(col.as_ref(), limit)?);
    }

    let mut rows = Vec::with_capacity(num_rows);
    for r in 0..num_rows {
        let mut row = Vec::with_capacity(num_cols);
        for col in &col_strings {
            row.push(col[r].clone());
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn format_cell_full(
    batch: &RecordBatch,
    col_idx: usize,
    row_idx: usize,
) -> crate::Result<String> {
    let col = batch.columns().get(col_idx).ok_or_else(|| {
        crate::Error::InvalidInput(format!("Column index out of bounds: {col_idx}"))
    })?;
    if row_idx >= col.len() {
        return Err(crate::Error::InvalidInput(format!(
            "Row index out of bounds: {row_idx}"
        )));
    }
    if col.is_null(row_idx) {
        return Ok("NULL".to_string());
    }
    let options = FormatOptions::default().with_null("NULL");
    let formatter = ArrayFormatter::try_new(col.as_ref(), &options)?;
    Ok(formatter.value(row_idx).to_string())
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut val = bytes as f64;
    let mut unit = 0;
    while val >= 1024.0 && unit + 1 < UNITS.len() {
        val /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.2} {}", UNITS[unit])
    }
}
