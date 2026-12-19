#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, ValueEnum};
use eframe::{NativeOptions, Renderer};
use mimalloc::MiMalloc;

mod app;
mod settings;
mod theme;
mod views;
mod worker;

use settings::{AppSettings, RendererPref};

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[derive(Clone, Copy, ValueEnum)]
enum RendererArg {
    Auto,
    Glow,
    Wgpu,
}

impl From<RendererArg> for RendererPref {
    fn from(value: RendererArg) -> Self {
        match value {
            RendererArg::Auto => Self::Auto,
            RendererArg::Glow => Self::Glow,
            RendererArg::Wgpu => Self::Wgpu,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "parquetutils-gui",
    version,
    about = "ParquetUtils desktop viewer, SQL console, CSV converter and merger"
)]
struct GuiArgs {
    /// Graphics renderer backend override (`auto` uses glow+wgpu fallback on Windows, wgpu Metal+glow fallback on macOS)
    #[arg(long, value_enum)]
    renderer: Option<RendererArg>,

    /// Optional Parquet or CSV files to open immediately on startup
    files: Vec<PathBuf>,
}

fn renderer_order(choice: RendererPref) -> Vec<Renderer> {
    match choice {
        RendererPref::Glow => vec![Renderer::Glow],
        RendererPref::Wgpu => vec![Renderer::Wgpu],
        RendererPref::Auto => {
            if cfg!(target_os = "windows") {
                // On i7-1365U / Intel Iris Xe shared memory, Glow starts in ~200ms with ~30-50MB RAM;
                // fall back to Wgpu automatically when OpenGL is restricted (e.g. RDP sessions).
                vec![Renderer::Glow, Renderer::Wgpu]
            } else {
                // On macOS Apple Silicon M-series, Wgpu uses native Metal for Retina & power efficiency.
                vec![Renderer::Wgpu, Renderer::Glow]
            }
        }
    }
}

fn renderer_label(renderer: Renderer) -> &'static str {
    match renderer {
        Renderer::Glow => "Glow (OpenGL)",
        Renderer::Wgpu => {
            if cfg!(target_os = "macos") {
                "Wgpu (Metal)"
            } else {
                "Wgpu (DX12/Vulkan)"
            }
        }
    }
}

fn build_native_options(renderer: Renderer) -> NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([860.0, 540.0])
        .with_drag_and_drop(true);
    if let Some(icon) = theme::load_logo_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let mut opts = NativeOptions {
        viewport,
        ..Default::default()
    };
    opts.renderer = renderer;
    opts
}

fn main() -> eframe::Result {
    let args = GuiArgs::parse();
    let saved = AppSettings::load();
    let pref = args
        .renderer
        .map(RendererPref::from)
        .unwrap_or(saved.renderer);
    let candidates = renderer_order(pref);
    let mut last_err = None;

    for (idx, renderer) in candidates.iter().copied().enumerate() {
        let initial_files = args.files.clone();
        let label = renderer_label(renderer).to_string();
        let app_settings = saved.clone();
        let res = eframe::run_native(
            "ParquetUtils",
            build_native_options(renderer),
            Box::new(move |cc| {
                app::ParquetUtilsApp::new(cc, label, renderer, app_settings, initial_files)
                    .map(|a| Box::new(a) as Box<dyn eframe::App>)
                    .map_err(|e| e.into())
            }),
        );

        match res {
            Ok(()) => return Ok(()),
            Err(err) => {
                if idx + 1 < candidates.len() {
                    eprintln!(
                        "Renderer {:?} failed to initialize ({err}), falling back...",
                        renderer
                    );
                }
                last_err = Some(err);
            }
        }
    }

    Err(last_err.expect("at least one renderer candidate exists"))
}
