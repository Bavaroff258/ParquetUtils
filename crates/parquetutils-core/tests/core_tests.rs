use std::collections::HashSet;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{Int32Array, Int64Array, RecordBatch, StringArray, StructArray};
use datafusion::arrow::datatypes::{DataType, Field, Fields, Schema};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::file::properties::WriterProperties;
use parquetutils_core::convert::{
    CsvReadOptions, CsvWriteOptions, ParquetCompression, ParquetWriteOptions, csv_to_parquet,
    infer_csv_schema, parquet_to_csv,
};
use parquetutils_core::inspect::inspect_parquet;
use parquetutils_core::merge::{MergeMode, MergeOptions, analyze_merge, merge_parquet_files};
use parquetutils_core::progress::HardwareBudget;
use parquetutils_core::sql::SqlEngine;
use parquetutils_core::viewer::ParquetWindowReader;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;

fn write_sample_parquet(path: &Path, ids: Vec<i32>, names: Vec<Option<&str>>, max_rg_rows: usize) {
    let schema = Arc::new(Schema::new(vec![
        Field::new("id", DataType::Int32, false),
        Field::new("name", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(Int32Array::from(ids)),
            Arc::new(StringArray::from(names)),
        ],
    )
    .unwrap();
    let props = WriterProperties::builder()
        .set_max_row_group_row_count(Some(max_rg_rows))
        .build();
    let file = File::create(path).unwrap();
    let mut writer = ArrowWriter::try_new(file, schema, Some(props)).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

#[test]
fn inspect_and_virtualized_window_across_row_groups() {
    let dir = tempdir().unwrap();
    let pq_path = dir.path().join("multi_rg.parquet");
    let ids: Vec<i32> = (0..5000).collect();
    let names: Vec<Option<&str>> = (0..5000)
        .map(|i| if i % 10 == 0 { None } else { Some("valore_è") })
        .collect();
    write_sample_parquet(&pq_path, ids, names, 1000);

    let info = inspect_parquet(&pq_path).unwrap();
    assert_eq!(info.total_rows, 5000);
    assert_eq!(info.num_row_groups, 5);
    assert_eq!(info.columns.len(), 2);
    assert_eq!(info.columns[1].null_count, Some(500));

    let mut reader = ParquetWindowReader::new(info, 8 * 1024 * 1024);
    // Straddle row group 1/2 and cache page boundary (1024)
    let win = reader.read_window(995, 40, None).unwrap();
    assert_eq!(win.rows.len(), 40);
    assert_eq!(win.rows[0][0], "995");
    assert_eq!(win.rows[5][0], "1000");
    assert_eq!(win.rows[5][1], "NULL");
    assert_eq!(win.rows[6][1], "valore_è");

    // Projection pushdown on column 1 only
    let proj_win = reader.read_window(2500, 3, Some(&[1])).unwrap();
    assert_eq!(proj_win.schema.fields().len(), 1);
    assert_eq!(proj_win.rows[0][0], "NULL");
    assert_eq!(proj_win.rows[1][0], "valore_è");

    // Empty projection leaves no rows and does not error
    let empty_proj = reader.read_window(0, 10, Some(&[])).unwrap();
    assert_eq!(empty_proj.schema.fields().len(), 0);
    assert!(empty_proj.rows.is_empty());

    // Pre-cancelled merge leaves no partial destination file
    let cancelled_out = dir.path().join("cancelled.parquet");
    let pre_cancel = CancellationToken::new();
    pre_cancel.cancel();
    assert!(matches!(
        merge_parquet_files(
            &[pq_path.clone(), pq_path],
            &cancelled_out,
            &MergeOptions::default(),
            None,
            &pre_cancel
        ),
        Err(parquetutils_core::Error::Cancelled)
    ));
    assert!(!cancelled_out.exists());
}

#[test]
fn csv_parquet_roundtrip_and_nested_export() {
    let dir = tempdir().unwrap();
    let pq_in = dir.path().join("input.parquet");
    let csv_out = dir.path().join("out.csv");
    let pq_back = dir.path().join("back.parquet");

    // Nested struct + quoted comma/newline test
    let nested_fields = Fields::from(vec![Field::new("code", DataType::Int32, false)]);
    let schema = Arc::new(Schema::new(vec![
        Field::new("zip", DataType::Utf8, false),
        Field::new("note", DataType::Utf8, true),
        Field::new("meta", DataType::Struct(nested_fields.clone()), false),
    ]));
    let struct_arr = StructArray::from(vec![(
        Arc::new(Field::new("code", DataType::Int32, false)),
        Arc::new(Int32Array::from(vec![7, 8])) as _,
    )]);
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(StringArray::from(vec!["00123", "00456"])),
            Arc::new(StringArray::from(vec![
                Some("ciao; \"mondo\""),
                Some("a\nb"),
            ])),
            Arc::new(struct_arr),
        ],
    )
    .unwrap();
    let mut writer = ArrowWriter::try_new(File::create(&pq_in).unwrap(), schema, None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();

    let cancel = CancellationToken::new();
    let csv_opts = CsvWriteOptions {
        delimiter: b';',
        ..Default::default()
    };
    let stats = parquet_to_csv(&pq_in, &csv_out, &csv_opts, None, &cancel).unwrap();
    assert_eq!(stats.rows_written, 2);

    // Override zip as Utf8 so leading zeros are preserved
    let mut inferred = infer_csv_schema(
        &csv_out,
        &CsvReadOptions {
            delimiter: b';',
            ..Default::default()
        },
    )
    .unwrap();
    let overridden_fields: Vec<Field> = inferred
        .fields()
        .iter()
        .map(|f| {
            if f.name() == "zip" {
                Field::new("zip", DataType::Utf8, f.is_nullable())
            } else {
                f.as_ref().clone()
            }
        })
        .collect();
    inferred = Schema::new(overridden_fields);

    let read_opts = CsvReadOptions {
        delimiter: b';',
        schema_override: Some(Arc::new(inferred)),
        ..Default::default()
    };
    let write_opts = ParquetWriteOptions {
        compression: ParquetCompression::Zstd,
        ..Default::default()
    };
    let back_stats =
        csv_to_parquet(&csv_out, &pq_back, &read_opts, &write_opts, None, &cancel).unwrap();
    assert_eq!(back_stats.rows_written, 2);

    let mut reader = ParquetWindowReader::new(inspect_parquet(&pq_back).unwrap(), 4 * 1024 * 1024);
    let win = reader.read_window(0, 10, None).unwrap();
    assert_eq!(win.rows[0][0], "00123");
    assert_eq!(win.rows[0][1], "ciao; \"mondo\"");
    assert_eq!(win.rows[1][1], "a\nb");
}

#[test]
fn merge_passthrough_repack_and_schema_alignment() {
    let dir = tempdir().unwrap();
    let f1 = dir.path().join("f1.parquet");
    let f2 = dir.path().join("f2.parquet");
    let merged_fast = dir.path().join("merged_fast.parquet");

    write_sample_parquet(&f1, vec![1, 2], vec![Some("a"), None], 100);
    write_sample_parquet(&f2, vec![3, 4], vec![Some("b"), Some("c")], 100);

    let plan = analyze_merge(&[f1.clone(), f2.clone()]).unwrap();
    assert!(plan.identical_arrow_schema);
    assert!(plan.can_passthrough_row_groups);
    assert_eq!(plan.total_rows, 4);

    let cancel = CancellationToken::new();
    let fast_stats = merge_parquet_files(
        &[f1.clone(), f2.clone()],
        &merged_fast,
        &MergeOptions::default(),
        None,
        &cancel,
    )
    .unwrap();
    assert_eq!(fast_stats.strategy_used, MergeMode::FastPassThrough);
    assert_eq!(fast_stats.rows_written, 4);

    let mut reader =
        ParquetWindowReader::new(inspect_parquet(&merged_fast).unwrap(), 4 * 1024 * 1024);
    let win = reader.read_window(0, 10, None).unwrap();
    assert_eq!(win.rows.len(), 4);
    assert_eq!(win.rows[2][0], "3");
    assert_eq!(win.rows[2][1], "b");

    // Different schemas: Int32 + Int64 widening, missing column, and Int64 + Utf8 conflict -> Utf8
    let d1 = dir.path().join("d1.parquet");
    let d2 = dir.path().join("d2.parquet");
    let merged_align = dir.path().join("merged_align.parquet");

    let s1 = Arc::new(Schema::new(vec![
        Field::new("id", DataType::Int32, false),
        Field::new("tag", DataType::Int64, true),
        Field::new("only_1", DataType::Utf8, true),
    ]));
    let b1 = RecordBatch::try_new(
        s1.clone(),
        vec![
            Arc::new(Int32Array::from(vec![10])),
            Arc::new(Int64Array::from(vec![Some(99)])),
            Arc::new(StringArray::from(vec![Some("x")])),
        ],
    )
    .unwrap();
    let mut w1 = ArrowWriter::try_new(File::create(&d1).unwrap(), s1, None).unwrap();
    w1.write(&b1).unwrap();
    w1.close().unwrap();

    let s2 = Arc::new(Schema::new(vec![
        Field::new("id", DataType::Int64, false),
        Field::new("tag", DataType::Utf8, true),
        Field::new("only_2", DataType::Int32, true),
    ]));
    let b2 = RecordBatch::try_new(
        s2.clone(),
        vec![
            Arc::new(Int64Array::from(vec![20])),
            Arc::new(StringArray::from(vec![Some("ok")])),
            Arc::new(Int32Array::from(vec![Some(7)])),
        ],
    )
    .unwrap();
    let mut w2 = ArrowWriter::try_new(File::create(&d2).unwrap(), s2, None).unwrap();
    w2.write(&b2).unwrap();
    w2.close().unwrap();

    let align_plan = analyze_merge(&[d1.clone(), d2.clone()]).unwrap();
    assert!(!align_plan.identical_arrow_schema);
    assert_eq!(align_plan.conflicts.len(), 1);
    assert_eq!(align_plan.conflicts[0].column, "tag");

    let align_stats = merge_parquet_files(
        &[d1.clone(), d2],
        &merged_align,
        &MergeOptions {
            add_source_file_column: true,
            ..Default::default()
        },
        None,
        &cancel,
    )
    .unwrap();
    assert_eq!(align_stats.strategy_used, MergeMode::AlignByName);
    assert_eq!(align_stats.rows_written, 2);

    let info = inspect_parquet(&merged_align).unwrap();
    assert_eq!(info.schema.fields().len(), 5);
    let mut r = ParquetWindowReader::new(info, 4 * 1024 * 1024);
    let w = r.read_window(0, 5, None).unwrap();
    assert_eq!(w.rows[0][0], "10");
    assert_eq!(w.rows[0][1], "99");
    assert_eq!(w.rows[0][3], "NULL");
    assert_eq!(w.rows[0][4], "d1.parquet");
    assert_eq!(w.rows[1][2], "NULL");
    assert_eq!(w.rows[1][3], "7");
    assert_eq!(w.rows[1][4], "d2.parquet");

    // Overwrite source guard
    assert!(parquet_to_csv(&f1, &f1, &CsvWriteOptions::default(), None, &cancel).is_err());
    assert!(
        merge_parquet_files(
            &[f1.clone(), f2],
            &f1,
            &MergeOptions::default(),
            None,
            &cancel
        )
        .is_err()
    );
}

#[tokio::test]
async fn sql_engine_join_preview_and_export() {
    let dir = tempdir().unwrap();
    let pq = dir.path().join("users.parquet");
    let csv = dir.path().join("orders.csv");
    let out_pq = dir.path().join("joined.parquet");

    write_sample_parquet(
        &pq,
        vec![1, 2, 3],
        vec![Some("Alice"), Some("Bob"), Some("Eva")],
        10,
    );
    std::fs::write(&csv, "user_id,amount\n1,50\n1,25\n3,100\n").unwrap();

    let engine = SqlEngine::new(HardwareBudget::detect()).unwrap();
    let mut names = HashSet::new();
    let t_users = engine.register_parquet("users", &pq, &names).await.unwrap();
    names.insert(t_users.clone());
    let t_orders = engine
        .register_csv("orders", &csv, b',', true, &names)
        .await
        .unwrap();

    let cancel = CancellationToken::new();
    let sql = format!(
        "SELECT u.name, SUM(o.amount) AS total \
         FROM {t_users} u JOIN {t_orders} o ON u.id = o.user_id \
         GROUP BY u.name ORDER BY total DESC"
    );
    let preview = engine.execute_preview(&sql, 100, &cancel).await.unwrap();
    assert_eq!(preview.total_rows, 2);
    let win = preview.slice_rows(0, 10).unwrap();
    assert_eq!(win.rows[0][0], "Eva");
    assert_eq!(win.rows[0][1], "100");
    assert_eq!(win.rows[1][0], "Alice");
    assert_eq!(win.rows[1][1], "75");

    let exported = engine
        .export_sql_to_parquet(
            &sql,
            &out_pq,
            &ParquetWriteOptions::default(),
            &[],
            None,
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(exported, 2);
    assert_eq!(inspect_parquet(&out_pq).unwrap().total_rows, 2);
}

#[test]
fn hardware_budget_overrides_clamp_safely() {
    let custom = HardwareBudget::with_overrides(Some(512), Some(2));
    assert_eq!(custom.spill_pool_bytes, 512 * 1024 * 1024);
    assert_eq!(custom.target_partitions, 2);

    let floor = HardwareBudget::with_overrides(Some(1), Some(0));
    assert_eq!(floor.spill_pool_bytes, 256 * 1024 * 1024);
    assert_eq!(floor.target_partitions, 1);
}
