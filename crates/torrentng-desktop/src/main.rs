#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use torrentng_desktop::app::App;

fn main() -> eframe::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--practice")) {
        let Some(path) = torrentng_desktop::backend::find_binary("") else {
            eprintln!("The matching engine is missing.");
            std::process::exit(1);
        };
        match torrentng_desktop::practice::run(&path.to_string_lossy(), |line| println!("{line}")) {
            Ok(true) => return Ok(()),
            _ => {
                eprintln!("Practice failed. Check the matching bundled engine.");
                std::process::exit(1);
            }
        }
    }

    let inputs = torrentng_desktop::open::inputs(
        std::env::args_os()
            .skip(1)
            .filter_map(|arg| arg.into_string().ok()),
    );
    let _owner =
        match torrentng_desktop::open::claim(&torrentng_desktop::config::config_dir(), &inputs) {
            Ok(Some(owner)) => owner,
            Ok(None) => return Ok(()),
            Err(error) => return Err(eframe::Error::AppCreation(Box::new(error))),
        };
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("TorrentNG")
        .with_app_id("torrentng-desktop")
        .with_inner_size([1280.0, 780.0])
        .with_min_inner_size([760.0, 420.0])
        .with_drag_and_drop(true);

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        // Software-vsync'd, repaint-on-demand: no idle redraw loop.
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "TorrentNG",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc);
            app.stage_inputs(inputs);
            Ok(Box::new(app))
        }),
    )
}
