# ParquetUtils

Lettore, console SQL, convertitore CSV ↔ Parquet e strumento di merge multi-Parquet ad alte prestazioni in Rust per **Windows** e **macOS**.

## Struttura del workspace

- `crates/parquetutils-core`: motore condiviso (ispezione footer `O(1)`, reader virtualizzato a memoria costante, SQL DataFusion con spill-to-disk, streaming CSV ↔ Parquet, merge multi-Parquet).
- `crates/parquetutils-gui`: interfaccia desktop nativa (`eframe` / `egui` / `rfd`), con backend `glow` primario su Windows (fallback `wgpu`) e `wgpu`/Metal primario su macOS Apple Silicon (fallback `glow`).
- `crates/parquetutils-cli`: interfaccia a riga di comando (`clap`).
