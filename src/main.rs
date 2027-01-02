#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod desktop;
mod mark;
use eframe::egui;
use light_qwen_cloud::storage::Store;

fn launch(smoke: bool) -> anyhow::Result<()> {
    let temp = smoke.then(tempfile::tempdir).transpose()?;
    let store = match &temp {
        Some(t) => Store::at(t.path().join("smoke"))?,
        None => Store::open("desktop")?,
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Light QwenCloud")
        .with_inner_size(desktop::window::SIZE)
        .with_min_inner_size(desktop::window::MIN_SIZE)
        .with_icon(egui::IconData {
            rgba: mark::rgba(128),
            width: 128,
            height: 128,
        });
    if smoke {
        viewport = viewport
            .with_active(false)
            .with_position([-4200., -4200.])
            .with_taskbar(false);
        #[cfg(debug_assertions)]
        if let Ok(size) = std::env::var("LQC_PREVIEW_SIZE")
            && let Some((w, h)) = size.split_once('x')
        {
            viewport = viewport.with_inner_size([w.parse::<f32>()?, h.parse::<f32>()?]);
        }
    }
    let opts = eframe::NativeOptions {
        viewport,
        centered: !smoke,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Light QwenCloud",
        opts,
        Box::new(move |cc| {
            let mut app = desktop::Desktop::new(&cc.egui_ctx, store, smoke)?;
            if !smoke {
                app.restore_window(cc);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("窗口启动失败。{e}"))?;
    if smoke {
        println!("LIGHT_QWENCLOUD_READY");
    }
    Ok(())
}
fn main() {
    let smoke = std::env::args_os().any(|arg| arg == "--smoke-test");
    if let Err(e) = launch(smoke) {
        eprintln!("{e}");
        if !smoke {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Light QwenCloud")
                .set_description(e.to_string())
                .show();
        }
        std::process::exit(1);
    }
}
