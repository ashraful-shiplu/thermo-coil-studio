// The release program opens no console. Its test program needs one for its results.
#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

mod studio;
mod viewport;
mod viewport3d;

use eframe::egui;

fn main() -> eframe::Result {
    let glow = std::env::var_os("THERMOCOIL_USE_GLOW").is_some()
        || std::env::args_os().skip(1).any(|arg| arg == "--glow");
    let mut options = eframe::NativeOptions {
        renderer: if glow {
            eframe::Renderer::Glow
        } else {
            eframe::Renderer::Wgpu
        },
        depth_buffer: 24,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 860.0])
            .with_min_inner_size([1000.0, 665.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    if cfg!(windows)
        && !glow
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup
    {
        setup.instance_descriptor.backends =
            eframe::wgpu::Backends::from_env().unwrap_or(eframe::wgpu::Backends::DX12);
    }
    let result = eframe::run_native(
        "ThermoCoil Studio",
        options,
        Box::new(|creation| Ok(Box::new(studio::Studio::new(creation)))),
    );
    #[cfg(windows)]
    if let Err(error) = &result {
        show_startup_error(error, glow);
    }
    result
}

/// The icon of the window and its taskbar button.
fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/thermocoil-studio.png"))
        .expect("bundled application icon")
}

#[cfg(windows)]
fn show_startup_error(error: &eframe::Error, glow: bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            window: *mut std::ffi::c_void,
            contents: *const u16,
            title: *const u16,
            flags: u32,
        ) -> i32;
    }
    let title: Vec<u16> = "ThermoCoil Studio could not start"
        .encode_utf16()
        .chain([0])
        .collect();
    let retry = if glow {
        "Try the standard ThermoCoil Studio shortcut or check your graphics driver."
    } else {
        "Open ThermoCoil Studio (Compatibility) from Start, or launch thermocoil-studio.exe --glow."
    };
    let contents: Vec<u16> = format!("{error}\n\n{retry}")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: Both strings are terminated and remain alive for the Win32 call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            contents.as_ptr(),
            title.as_ptr(),
            0x10,
        )
    };
}
