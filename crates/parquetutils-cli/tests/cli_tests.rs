use std::process::Command;

use tempfile::tempdir;

#[test]
fn cli_end_to_end_csv_info_view_query_merge() {
    let bin = env!("CARGO_BIN_EXE_parquetutils-cli");
    let dir = tempdir().unwrap();
    let csv1 = dir.path().join("a.csv");
    let csv2 = dir.path().join("b.csv");
    let pq1 = dir.path().join("a.parquet");
    let pq2 = dir.path().join("b.parquet");
    let merged = dir.path().join("merged.parquet");
    let csv_out = dir.path().join("out.csv");

    std::fs::write(&csv1, "id,city\n1,Milano\n2,Roma\n").unwrap();
    std::fs::write(&csv2, "id,city\n3,Torino\n4,Napoli\n").unwrap();

    for (csv, pq) in [(&csv1, &pq1), (&csv2, &pq2)] {
        let out = Command::new(bin)
            .args([
                "from-csv",
                csv.to_str().unwrap(),
                pq.to_str().unwrap(),
                "--compression",
                "zstd",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "from-csv failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let info = Command::new(bin)
        .args(["info", pq1.to_str().unwrap(), "--row-groups"])
        .output()
        .unwrap();
    assert!(info.status.success());
    let info_stdout = String::from_utf8_lossy(&info.stdout);
    assert!(info_stdout.contains("Righe: 2"));

    let merge = Command::new(bin)
        .args([
            "merge",
            pq1.to_str().unwrap(),
            pq2.to_str().unwrap(),
            "-o",
            merged.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        merge.status.success(),
        "merge failed: {}",
        String::from_utf8_lossy(&merge.stderr)
    );

    let view = Command::new(bin)
        .args([
            "view",
            merged.to_str().unwrap(),
            "--offset",
            "2",
            "--limit",
            "2",
        ])
        .output()
        .unwrap();
    assert!(view.status.success());
    let view_stdout = String::from_utf8_lossy(&view.stdout);
    assert!(view_stdout.contains("Torino"));
    assert!(view_stdout.contains("Napoli"));

    let query = Command::new(bin)
        .args([
            "query",
            "SELECT COUNT(*) AS c FROM data",
            "-f",
            &format!("data={}", merged.display()),
        ])
        .output()
        .unwrap();
    assert!(query.status.success());
    assert!(String::from_utf8_lossy(&query.stdout).contains('4'));

    let to_csv = Command::new(bin)
        .args([
            "to-csv",
            merged.to_str().unwrap(),
            csv_out.to_str().unwrap(),
            "--delimiter",
            ";",
        ])
        .output()
        .unwrap();
    assert!(to_csv.status.success());
    let csv_text = std::fs::read_to_string(&csv_out).unwrap();
    assert!(csv_text.contains("id;city"));
    assert!(csv_text.contains("3;Torino"));
}
