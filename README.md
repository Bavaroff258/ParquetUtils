# ParquetUtils

Lettore, console SQL, convertitore CSV ↔ Parquet e strumento di merge multi-Parquet ad alte prestazioni in Rust per **Windows** e **macOS**.

## Componenti

- `crates/parquetutils-core`: motore condiviso (ispezione footer `O(1)`, reader virtualizzato con cache LRU e ricerca binaria sui RowGroup, SQL DataFusion con `FairSpillPool` + disk spilling, streaming CSV ↔ Parquet, merge fast-path/allineamento schemi).
- `crates/parquetutils-gui`: interfaccia desktop nativa (`eframe` / `egui` / `rfd`):
  - **Windows** (ottimizzata per portatili i7-1365U / Intel Iris Xe): `glow` (OpenGL) primario (~30–50 MB RAM, avvio rapido) con fallback automatico a `wgpu` (es. su sessioni RDP).
  - **macOS** (ottimizzata per Apple Silicon serie M): `wgpu` (Metal nativo) primario con fallback automatico a `glow`.
  - Override manuale disponibile con `--renderer auto|glow|wgpu`.
- `crates/parquetutils-cli`: CLI (`clap`) con sottocomandi `info`, `view`, `query`, `to-csv`, `from-csv`, `merge`.

## Comandi rapidi

```bash
# Avvia la GUI (opzionalmente aprendo subito uno o più file)
cargo run --release -p parquetutils-gui -- percorso/file.parquet

# Ispezione O(1) footer e RowGroups
cargo run --release -p parquetutils-cli -- info file.parquet --row-groups

# Conversione CSV <-> Parquet (Zstd)
cargo run --release -p parquetutils-cli -- from-csv input.csv output.parquet --compression zstd
cargo run --release -p parquetutils-cli -- to-csv input.parquet output.csv --delimiter ';'

# Merge di più Parquet (Fast Pass-Through o allineamento schemi automatico)
cargo run --release -p parquetutils-cli -- merge part1.parquet part2.parquet -o merged.parquet

# Query SQL su uno o più file (Parquet/CSV)
cargo run --release -p parquetutils-cli -- query "SELECT COUNT(*) FROM sales" -f sales=sales.parquet
```

## Test e controlli

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
