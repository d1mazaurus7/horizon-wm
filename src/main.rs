mod blur;
mod config;
mod input;
mod ipc;
mod launcher;
mod layout;
mod lyrics;
mod notifications;
mod overview;
mod render;
mod screenshot;
mod shell_config;
mod state;
mod tty;
mod visualizer;
mod wallpapers;

use std::{env, process::Stdio, sync::Arc, time::Duration};

use calloop::{channel::Event as ChannelEvent, EventLoop};
use smithay::{
    backend::{
        egl::context::GlAttributes,
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent},
    },
    input::keyboard::XkbConfig,
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        wayland_server::Display,
        winit::{
            dpi::LogicalSize,
            platform::pump_events::PumpStatus,
            window::Window as WinitWindow,
        },
    },
    utils::Transform,
    wayland::socket::ListeningSocketSource,
    xwayland::{X11Wm, XWayland, XWaylandEvent},
};
use tracing::{error, info, warn};

use crate::{
    config::ConfigWatcher,
    notifications::NotificationManager,
    state::{ClientState, HorizonState},
};

enum BackendMode {
    Winit,
    Tty,
}

fn detect_backend_mode() -> BackendMode {
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--tty" => return BackendMode::Tty,
            "--winit" => return BackendMode::Winit,
            _ => {}
        }
    }

    if env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some() {
        BackendMode::Winit
    } else {
        BackendMode::Tty
    }
}

fn main() {
    init_tracing();

    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let msg = format!("HORIZON-WM PANIC: {info}\nBacktrace:\n{bt}\n");
        let _ = std::fs::write("/tmp/horizon-crash.log", &msg);
        eprintln!("{msg}");
    }));

    if let Err(err) = run() {
        error!(error = %err, "Horizon-WM terminated with error");
        let _ = std::fs::write("/tmp/horizon-crash.log", format!("HORIZON-WM ERROR: {err}\n"));
        eprintln!("horizon-wm error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {

    let mut event_loop: EventLoop<HorizonState> = EventLoop::try_new()?;
    let mut display: Display<HorizonState> = Display::new()?;
    let display_handle = display.handle();

    let socket_source = ListeningSocketSource::new_auto()?;
    let socket_name = socket_source.socket_name().to_string_lossy().into_owned();
    info!(WAYLAND_DISPLAY = %socket_name, "Wayland socket listening");

    event_loop
        .handle()
        .insert_source(socket_source, |stream, _, state| {
            if let Err(err) = state
                .display_handle
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                error!(error = %err, "Failed to insert Wayland client");
            }
        })?;

    let (config_watcher, config) = ConfigWatcher::init();
    let (notifications, notif_rx) = NotificationManager::start();
    event_loop
        .handle()
        .insert_source(notif_rx, |event, _, state| {
            if let ChannelEvent::Msg(msg) = event {
                state.notifications.handle_event(msg);
            }
        })?;

    let ipc_socket_path = if let Some((path, ipc_rx)) = ipc::start_ipc_server() {
        event_loop
            .handle()
            .insert_source(ipc_rx, |event, _, state| {
                if let ChannelEvent::Msg(req) = event {
                    state.handle_ipc(req);
                }
            })?;
        Some(path)
    } else {
        None
    };

    let mut state = HorizonState::new(display_handle.clone(), socket_name, notifications, config_watcher, config);
    state.ipc_socket_path = ipc_socket_path;

    match XWayland::spawn(
        &display_handle,
        None,
        std::iter::empty::<(String, String)>(),
        true,
        Stdio::null(),
        Stdio::null(),
        |_| (),
    ) {
        Ok((xwayland, x11_client)) => {
            let loop_handle = event_loop.handle();
            event_loop
                .handle()
                .insert_source(xwayland, move |event, _, state| match event {
                    XWaylandEvent::Ready {
                        x11_socket,
                        display_number,
                    } => {
                        let disp = format!(":{display_number}");
                        std::env::set_var("DISPLAY", &disp);
                        state.x11_display = Some(disp.clone());
                        info!(DISPLAY = %disp, "XWayland ready");
                        match X11Wm::start_wm(loop_handle.clone(), x11_socket, x11_client.clone())
                        {
                            Ok(wm) => state.xwm = Some(wm),
                            Err(err) => error!(error = %err, "Failed to start X11Wm"),
                        }
                    }
                    XWaylandEvent::Error => {
                        error!("XWayland failed to start");
                    }
                })?;
        }
        Err(err) => {
            warn!(error = %err, "Failed to spawn XWayland (X11 apps will not run)");
        }
    }
    {
        let kb = &state.config.keyboard;
        let xkb = XkbConfig {
            rules: "",
            model: &kb.model,
            layout: &kb.layout,
            variant: &kb.variant,
            options: (!kb.options.is_empty()).then(|| kb.options.clone()),
        };
        let delay = kb.repeat_delay;
        let rate = kb.repeat_rate;
        state
            .seat
            .add_keyboard(xkb, delay, rate)
            .map_err(|err| format!("Failed to add keyboard to seat: {err}"))?;
    }
    state.seat.add_pointer();

    match detect_backend_mode() {
        BackendMode::Winit => run_winit(&mut event_loop, &mut display, &mut state)?,
        BackendMode::Tty => tty::run_tty(&mut event_loop, &mut display, &mut state)?,
    }

    info!("Horizon-WM shutting down");
    Ok(())
}

fn run_winit(
    event_loop: &mut EventLoop<'static, HorizonState>,
    display: &mut Display<HorizonState>,
    state: &mut HorizonState,
) -> Result<(), Box<dyn std::error::Error>> {
    let attrs = WinitWindow::default_attributes()
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_title("Horizon-WM")
        .with_visible(true);
    let gl_attr = GlAttributes {
        version: (3, 0),
        profile: None,
        debug: cfg!(debug_assertions),
        vsync: true,
    };
    let (mut backend, mut winit_loop) =
        winit::init_from_attributes_with_gl_attr::<GlesRenderer>(attrs, gl_attr)?;
    let formats = backend
        .renderer()
        .egl_context()
        .dmabuf_render_formats()
        .clone();
    state.init_dmabuf(formats, None);
    let initial_size = backend.window_size();
    state.output_size = (initial_size.w, initial_size.h);
    let mut damage_tracker = OutputDamageTracker::new(initial_size, 1.0, Transform::Flipped180);

    let output = Output::new(
        "winit-1".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Horizon-WM".to_string(),
            model: "Winit".to_string(),
        },
    );
    let mode = OutputMode {
        size: initial_size,
        refresh: 60_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    output.create_global::<HorizonState>(&state.display_handle);
    state.space.map_output(&output, (0, 0));
    state.restore_wallpaper();

    info!("Horizon-WM started (winit backend)");

    while state.running {
        let status = winit_loop.dispatch_new_events(|event| match event {
            WinitEvent::CloseRequested => {
                state.running = false;
            }
            WinitEvent::Input(input_event) => {
                input::handle_input_event(state, input_event);
            }
            WinitEvent::Resized { size, .. } => {
                state.output_size = (size.w, size.h);
                damage_tracker = OutputDamageTracker::new(size, 1.0, Transform::Flipped180);
                let new_mode = OutputMode {
                    size,
                    refresh: 60_000,
                };
                output.change_current_state(Some(new_mode), None, None, None);
                output.set_preferred(new_mode);
                if state.mode == layout::Mode::Tiling {
                    state.relayout_tiling(true);
                }
            }
            WinitEvent::Focus(_) | WinitEvent::Redraw => {}
        });

        match status {
            PumpStatus::Continue => {}
            PumpStatus::Exit(_) => {
                state.running = false;
                break;
            }
        }

        display.dispatch_clients(state)?;
        state.update_frame_state();
        let submitted = render::render_frame(&mut backend, &mut damage_tracker, state);
        display.flush_clients()?;

        let wait = if submitted || state.is_animating() {
            Duration::from_millis(1)
        } else {
            Duration::from_millis(4)
        };
        event_loop.dispatch(Some(wait), state)?;
    }

    Ok(())
}

fn init_tracing() {
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }
}
