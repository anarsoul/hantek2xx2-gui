#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod cfg;
mod device;
mod export;
mod format;
mod histogram;
mod mcp;
mod measure;
mod reading;
mod report;
mod retain;
mod screen;
mod settings;
#[cfg(test)]
#[path = "../../hantek2xx2_lib/tests/common/simulator.rs"]
mod simulator;
mod state;

const USAGE: &str = "Usage: hantek2xx2_gui [--connect [TARGET] | --run [TARGET]]
                    [--virtual] [--log FILE]
                    [--mcp | --no-mcp] [--mcp-port PORT]
                    [--renderer wgpu|glow] [--fallback-adapter]

  --connect [TARGET]  connect to a device at startup. TARGET is a serial
                      port (/dev/ttyACM0, COM3), a serial number as
                      serial:NUMBER, a network address as HOST:PORT
                      (127.0.0.1:5025), or `virtual`. Without TARGET,
                      connect to the first oscilloscope found over USB
  --run [TARGET]      connect as --connect does and start capturing
  --virtual           connect to a simulated device with generated
                      signals: no hardware is needed. The same as
                      --connect virtual
  --log FILE          write the log to FILE, overwriting it
  --mcp               enable the MCP server at http://127.0.0.1:2072/mcp
                      for this run, whatever the MCP server setting says
  --no-mcp            disable the MCP server for this run
  --mcp-port PORT     use PORT for the MCP server instead of 2072; this
                      does not enable the server by itself
  --renderer NAME     draw with wgpu (the default) or with glow; glow is
                      for GPUs with only OpenGL ES 2.0 or OpenGL 2.1
  --fallback-adapter  draw with a software adapter instead of the GPU;
                      this is done automatically when the GPU fails
  --version           print the version and exit
  --help              print this help and exit";

/// A program of the Windows subsystem has no console: what it prints goes
/// nowhere unless it takes that of the command line it was started from.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // Without a console to take, as when started from Explorer, there is
    // nothing to be done.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_console() {}

/// To the standard error, or to the file at `path`, made anew: a log of
/// one run, where on Windows there is no console to have it from.
fn init_log(path: Option<&str>) -> std::io::Result<()> {
    use pretty_env_logger::env_logger::Target;

    let mut builder = match path {
        Some(path) => {
            let file = std::fs::File::create(path)?;
            // Colours are left out of what is not a terminal.
            let mut builder = pretty_env_logger::formatted_timed_builder();
            builder.target(Target::Pipe(Box::new(file)));
            // Errors alone, which is what there is without `RUST_LOG`,
            // would leave a file asked for empty.
            builder.filter_level(log::LevelFilter::Info);
            // The accessibility bus of Linux tells every byte it sends.
            builder.filter_module("zbus", log::LevelFilter::Warn);
            builder.filter_module("tracing", log::LevelFilter::Warn);
            builder
        }
        None => {
            let mut builder = pretty_env_logger::formatted_builder();
            // Next to nothing here logs an error: what there is to tell of
            // the device, a capture dropped or a thread that does not end,
            // is a warning, and is not to need `RUST_LOG` to be seen.
            builder.filter_level(log::LevelFilter::Warn);
            builder
        }
    };
    if let Ok(filters) = std::env::var("RUST_LOG") {
        builder.parse_filters(&filters);
    }
    builder.init();
    Ok(())
}

/// The adapters as an error tells them.
fn described(adapters: &[eframe::wgpu::Adapter]) -> String {
    let found: Vec<String> = adapters
        .iter()
        .map(|adapter| {
            let info = adapter.get_info();
            format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)
        })
        .collect();
    if found.is_empty() {
        "none".to_owned()
    } else {
        found.join(", ")
    }
}

/// What `force_fallback_adapter` of wgpu does, which egui-wgpu always asks
/// for as false: the first adapter that is no GPU, as llvmpipe or WARP.
fn fallback_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    adapters
        .iter()
        .find(|adapter| {
            adapter.get_info().device_type == eframe::wgpu::DeviceType::Cpu
                && surface.is_none_or(|surface| adapter.is_surface_supported(surface))
        })
        .cloned()
        .ok_or_else(|| {
            format!(
                "No software adapter can draw to the window. Adapters found: {}",
                described(adapters)
            )
        })
}

/// Where an adapter stands among those of Windows: the least is taken.
/// A GPU before what is none, the one `WGPU_POWER_PREF` asks for first,
/// as wgpu has it; and of the same, Direct3D 12, OpenGL, Vulkan. wgpu
/// asks Vulkan first. On Intel UHD 620 and UHD 615 with the driver
/// 31.0.101.2135 (Windows 11), igvk64.dll crashes rusty6022, which makes
/// its window as this program does, with an access violation right after
/// vkCreateDevice: the process is gone with no panic and no error to fall
/// back on. It is a bug of wgpu 30, gfx-rs/wgpu#9845: a descriptor pool
/// of no sizes, which Intel's legacy driver does not take. Direct3D 12
/// works on the same GPUs.
fn rank(
    device: eframe::wgpu::DeviceType,
    backend: eframe::wgpu::Backend,
    low_power: bool,
) -> (u8, u8) {
    use eframe::wgpu::{Backend, DeviceType};
    let device = match (device, low_power) {
        (DeviceType::DiscreteGpu, false) | (DeviceType::IntegratedGpu, true) => 0,
        (DeviceType::IntegratedGpu, false) | (DeviceType::DiscreteGpu, true) => 1,
        (DeviceType::VirtualGpu | DeviceType::Other, _) => 2,
        (DeviceType::Cpu, _) => 3,
    };
    let backend = match backend {
        Backend::Dx12 => 0,
        Backend::Gl => 1,
        _ => 2,
    };
    (device, backend)
}

/// The adapter for Windows, by `rank`. `WGPU_BACKEND` is followed still:
/// wgpu finds the adapters of that backend alone.
fn windows_adapter(
    adapters: &[eframe::wgpu::Adapter],
    surface: Option<&eframe::wgpu::Surface<'_>>,
) -> Result<eframe::wgpu::Adapter, String> {
    let low_power =
        eframe::wgpu::PowerPreference::from_env() == Some(eframe::wgpu::PowerPreference::LowPower);
    let adapter = adapters
        .iter()
        .filter(|adapter| surface.is_none_or(|surface| adapter.is_surface_supported(surface)))
        .min_by_key(|adapter| {
            let info = adapter.get_info();
            rank(info.device_type, info.backend, low_power)
        })
        .ok_or_else(|| {
            format!(
                "No adapter can draw to the window. Adapters found: {}",
                described(adapters)
            )
        })?;
    let info = adapter.get_info();
    log::info!(
        "Taken: {} ({:?}, {:?})",
        info.name,
        info.backend,
        info.device_type
    );
    Ok(adapter.clone())
}

/// What eframe is to make the window with, drawn by `renderer`; `fallback`
/// has wgpu take a software adapter.
fn options(
    state: &state::State,
    renderer: eframe::Renderer,
    fallback: bool,
) -> eframe::NativeOptions {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the icon is a PNG");
    let mut options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(format!("hantek2xx2-gui - {}", app::VERSION))
            // A window on Wayland has no icon of its own: it gets that of
            // the desktop entry named as its application, hantek2xx2-gui.desktop.
            .with_app_id("hantek2xx2-gui")
            .with_icon(icon)
            // High enough for the controls of a device without a generator,
            // which are the most, to need no scrolling.
            .with_inner_size(state.window.unwrap_or([1280.0, 830.0]))
            // Narrower, and the toolbar, which is 640 points next to the 300
            // of the controls, loses its end. The table of the measurements
            // goes on below where it does not fit.
            .with_min_inner_size([940.0, 560.0]),
        renderer,
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        if fallback {
            setup.native_adapter_selector = Some(std::sync::Arc::new(fallback_adapter));
        } else if cfg!(windows) {
            setup.native_adapter_selector = Some(std::sync::Arc::new(windows_adapter));
        }
    }
    options
}

/// An argument that can not be followed.
fn refuse(text: &str) -> ! {
    attach_console();
    eprintln!("{text}\n\n{USAGE}");
    std::process::exit(2);
}

fn main() -> eframe::Result {
    report::install_panic_hook();

    let mut start = app::Start::Idle;
    let mut log = None;
    let mut fallback = false;
    let mut renderer = eframe::Renderer::Wgpu;
    let mut target = None;
    let mut remote = app::RemoteOptions {
        forced: None,
        port: mcp::PORT,
    };
    let mut arguments = std::env::args().skip(1).peekable();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--connect" | "--run" => {
                start = match argument.as_str() {
                    "--run" => app::Start::Run,
                    _ => start.max(app::Start::Connect),
                };
                // What follows is the target unless it is another option.
                if let Some(named) = arguments.next_if(|next| !next.starts_with('-')) {
                    match device::Target::parse(&named) {
                        Some(named) => target = Some(named),
                        None => refuse(&format!("{argument} needs a target, or none at all")),
                    }
                }
            }
            "--virtual" => {
                target = Some(device::Target::Virtual);
                start = start.max(app::Start::Connect);
            }
            "--log" => match arguments.next() {
                Some(path) => log = Some(path),
                None => refuse("--log needs a file name"),
            },
            "--mcp" => remote.forced = Some(true),
            "--no-mcp" => remote.forced = Some(false),
            "--mcp-port" => match arguments.next().map(|port| port.parse()) {
                Some(Ok(port)) => remote.port = port,
                _ => refuse("--mcp-port needs a port number from 0 to 65535"),
            },
            "--renderer" => match arguments.next().as_deref() {
                Some("wgpu") => renderer = eframe::Renderer::Wgpu,
                Some("glow") => renderer = eframe::Renderer::Glow,
                _ => refuse("--renderer must be wgpu or glow"),
            },
            "--fallback-adapter" => fallback = true,
            "--help" | "-h" => {
                attach_console();
                println!("{USAGE}");
                return Ok(());
            }
            "--version" | "-V" => {
                attach_console();
                print!("{}", app::versions());
                return Ok(());
            }
            other => refuse(&format!("Unknown option: {other}")),
        }
    }
    // The adapters are of wgpu: glow draws with the OpenGL the system gives
    // it, which is Mesa's to have drawn without the GPU.
    if fallback && renderer == eframe::Renderer::Glow {
        refuse(
            "--fallback-adapter cannot be used with --renderer glow. \
             With Mesa, set LIBGL_ALWAYS_SOFTWARE=1 to draw without the GPU.",
        );
    }
    if let Err(error) = init_log(log.as_deref()) {
        refuse(&format!(
            "Cannot write the log to {}: {error}",
            log.unwrap_or_default()
        ));
    }

    let state = state::State::load();
    let run = |fallback: bool| {
        let state = state.clone();
        let target = target.clone();
        eframe::run_native(
            "hantek2xx2-gui",
            options(&state, renderer, fallback),
            Box::new(move |cc| {
                Ok(Box::new(app::ScopeApp::new(
                    cc, state, start, target, remote,
                )))
            }),
        )
    };
    let result = run(fallback);
    // wgpu failed with the adapter it took: a device it does not give, or
    // a surface of no format, with a driver at fault. All of that is before
    // the window is made, and eframe keeps the event loop for a second run.
    // A search that found no adapter is not helped so, the software ones
    // being among those wgpu chooses of, after the GPUs, without the flag.
    let mut details = String::new();
    if !fallback && let Err(eframe::Error::Wgpu(error)) = &result {
        log::warn!("Cannot create the window: {error}. Trying a software adapter.");
        match run(true) {
            Ok(()) => return Ok(()),
            // The first error is the one to tell: the second is most often
            // that there is no software adapter.
            Err(second) => details = format!("With a software adapter: {second}"),
        }
    }
    // As when wgpu finds no adapter it can use, in a virtual machine of no
    // 3D, or fails with every one it tries; or glow got no OpenGL.
    if let Err(error) = &result {
        report::fatal(&format!("Cannot create the window: {error}"), &details);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::wgpu::{Backend, DeviceType};

    #[test]
    fn adapters_of_windows() {
        // What a ThinkPad T480 has, in the order wgpu finds it.
        let found = [
            (DeviceType::IntegratedGpu, Backend::Vulkan),
            (DeviceType::IntegratedGpu, Backend::Dx12),
            (DeviceType::Cpu, Backend::Dx12),
            (DeviceType::IntegratedGpu, Backend::Gl),
        ];
        let taken = |found: &[(DeviceType, Backend)], low_power| {
            *found
                .iter()
                .min_by_key(|(device, backend)| rank(*device, *backend, low_power))
                .unwrap()
        };
        assert_eq!(
            taken(&found, false),
            (DeviceType::IntegratedGpu, Backend::Dx12)
        );
        // Without Direct3D 12 of the GPU: OpenGL, then Vulkan, and the
        // software adapter last, whatever its backend.
        assert_eq!(
            taken(&[found[0], found[2], found[3]], false),
            (DeviceType::IntegratedGpu, Backend::Gl)
        );
        assert_eq!(
            taken(&[found[0], found[2]], false),
            (DeviceType::IntegratedGpu, Backend::Vulkan)
        );
        assert_eq!(taken(&[found[2]], false), (DeviceType::Cpu, Backend::Dx12));
        // The kind of GPU comes before the backend.
        let two = [
            (DeviceType::IntegratedGpu, Backend::Dx12),
            (DeviceType::DiscreteGpu, Backend::Vulkan),
        ];
        assert_eq!(taken(&two, false), two[1]);
        assert_eq!(taken(&two, true), two[0]);
    }
}
