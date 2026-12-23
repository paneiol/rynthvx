use crate::{app, crash_log, synthesis, ui};

/// Shared native editor startup used by the desktop executable and the iOS
/// staticlib shell. On iOS, winit creates `UIApplicationMain` from its event
/// loop, so the shell only has to call this function on the main thread.
pub fn run() -> eframe::Result {
    crate::platform::ios_trace("app_entry::run entered");
    #[cfg(target_os = "ios")]
    crate::dialogs::install_bridge();
    if synthesis::phone_conversion::run_extraction_helper() {
        return Ok(());
    }
    crash_log::install();
    crate::platform::ios_trace("panic hook installed");
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--register-rvp") {
        let result = std::env::current_exe()
            .map_err(|error| error.to_string())
            .and_then(|path| crate::platform::file_association::register(&path));
        if let Err(error) = result {
            eprintln!("RVP registration failed: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(not(target_os = "ios"))]
    crate::platform::file_association::register_in_background();
    #[cfg(target_os = "ios")]
    match synthesis::install::prepare_user_folders() {
        Ok(()) => crate::platform::ios_trace("Documents folders prepared"),
        Err(error) => {
            eprintln!("[rynthvx-ios] cannot prepare Documents folders: {error}");
            crate::platform::ios_trace(&format!("prepare_user_folders failed: {error}"));
        }
    }
    let (preferences, preferences_error) = match crate::settings_store::path("preferences.json")
        .and_then(|path| ui::settings::Preferences::load(&path))
    {
        Ok(preferences) => (preferences, None),
        Err(error) => (ui::settings::Preferences::default(), Some(error)),
    };
    let preferences_trace = match &preferences_error {
        Some(error) => format!("preferences failed ({error}); using defaults"),
        None => "preferences loaded".to_string(),
    };
    crate::platform::ios_trace(&preferences_trace);
    let mut path = None;
    let mut graphics_backend = preferences.graphics_backend;
    for argument in std::env::args_os().skip(1) {
        if let Some(value) = argument.to_str().and_then(|arg| arg.strip_prefix("--graphics=")) {
            match ui::settings::GraphicsBackend::parse(value).filter(|backend| backend.supported()) {
                Some(backend) => graphics_backend = backend,
                None => {
                    eprintln!("Unsupported graphics backend: {value}");
                    return Ok(());
                }
            }
        } else if path.is_none() {
            path = Some(std::path::PathBuf::from(argument));
        }
    }
    let mut gpu = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    gpu.instance_descriptor.backends = graphics_backend.backends();
    #[cfg(windows)]
    {
        gpu.instance_descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    }
    #[cfg(target_os = "ios")]
    {
        // The iOS Simulator's Metal adapter caps some limits below wgpu's
        // defaults (e.g. max_inter_stage_shader_variables 15 < 16), and
        // device creation fails validation outright when a requested limit
        // exceeds the adapter's. Clamp every requested limit to what the
        // adapter actually supports.
        gpu.device_descriptor = std::sync::Arc::new(|adapter: &wgpu::Adapter| {
            let adapter_limits = adapter.limits();
            let required = wgpu::Limits {
                max_texture_dimension_2d: 8192,
                ..wgpu::Limits::default()
            }
            .or_worse_values_from(&adapter_limits);
            wgpu::DeviceDescriptor {
                label: Some("egui wgpu device"),
                required_limits: required,
                ..Default::default()
            }
        });
    }
    let mut viewport = eframe::egui::ViewportBuilder::default().with_icon(
        eframe::icon_data::from_png_bytes(include_bytes!(
            "../assets/branding/app-icon.png"
        ))
        .expect("embedded app icon must be a valid PNG"),
    );
    // Desktop window geometry does not transfer to iOS: a 1360x860 window
    // with an 820x560 minimum cannot be created on a phone-sized screen,
    // and eframe exits the event loop when window/surface creation fails
    // during the first frame. Let iOS size the window to the screen.
    #[cfg(not(target_os = "ios"))]
    {
        viewport = viewport
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([820.0, 560.0]);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(gpu),
            // Strict vsync: bursts of repaint requests never draw faster than the display.
            surface: eframe::egui_wgpu::SurfaceConfig {
                present_mode: wgpu::PresentMode::Fifo,
                ..eframe::egui_wgpu::SurfaceConfig::HIGH_THROUGHPUT
            },
            ..Default::default()
        },
        ..Default::default()
    };
    crate::platform::ios_trace(&format!(
        "calling eframe::run_native (graphics backend {graphics_backend:?})"
    ));
    let result = eframe::run_native(
        "RynthVX",
        options,
        Box::new(move |cc| {
            crate::platform::ios_trace("App::new begin");
            let app = app::App::new(cc, path, preferences, preferences_error, graphics_backend);
            crate::platform::ios_trace("App::new done");
            Ok(Box::new(app))
        }),
    );
    let result_trace = match &result {
        Ok(()) => "eframe::run_native returned Ok".to_string(),
        Err(error) => format!("eframe::run_native returned Err: {error}"),
    };
    crate::platform::ios_trace(&result_trace);
    result
}
