use std::{cell::RefCell, rc::Rc, time::Duration};

use calloop::EventLoop;
use smithay::{
    backend::{
        allocator::{
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            DrmDevice, DrmDeviceFd, DrmEvent,
        },
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{gles::GlesRenderer, Color32F},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        drm::control::{connector, Device as ControlDevice, ModeTypeFlags},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::Display,
    },
    utils::{DeviceFd, Transform},
};
use tracing::{error, info, warn};

use crate::{input, render, state::HorizonState};

type TtyDrmCompositor = DrmCompositor<
    GbmAllocator<DrmDeviceFd>,
    GbmFramebufferExporter<DrmDeviceFd>,
    (),
    DrmDeviceFd,
>;

struct TtyRuntime {
    drm_device: DrmDevice,
    drm_compositor: TtyDrmCompositor,
    renderer: GlesRenderer,
    pending_vblank: bool,
    session_active: bool,
}

/// Runs the compositor directly on a TTY using libseat, udev, libinput, and DRM/GBM.
pub fn run_tty(
    event_loop: &mut EventLoop<'static, HorizonState>,
    display: &mut Display<HorizonState>,
    state: &mut HorizonState,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, session_notifier) = LibSeatSession::new()?;
    let seat_name = session.seat();
    info!(seat = %seat_name, active = session.is_active(), "Initialized libseat session");

    let runtime: Rc<RefCell<Option<TtyRuntime>>> = Rc::new(RefCell::new(None));
    let libinput_holder: Rc<RefCell<Option<Libinput>>> = Rc::new(RefCell::new(None));

    let runtime_session = runtime.clone();
    let libinput_session = libinput_holder.clone();
    event_loop
        .handle()
        .insert_source(session_notifier, move |event, _, _state| match event {
            SessionEvent::PauseSession => {
                info!("Pausing TTY session");
                if let Some(libinput) = libinput_session.borrow_mut().as_mut() {
                    libinput.suspend();
                }
                if let Some(rt) = runtime_session.borrow_mut().as_mut() {
                    rt.session_active = false;
                    rt.drm_device.pause();
                }
            }
            SessionEvent::ActivateSession => {
                info!("Activating TTY session");
                if let Some(libinput) = libinput_session.borrow_mut().as_mut() {
                    if let Err(()) = libinput.resume() {
                        error!("Failed to resume libinput");
                    }
                }
                if let Some(rt) = runtime_session.borrow_mut().as_mut() {
                    rt.session_active = true;
                    if let Err(err) = rt.drm_device.activate(true) {
                        error!(error = %err, "Failed to activate DRM device");
                    }
                    if let Err(err) = rt.drm_compositor.reset_state() {
                        error!(error = %err, "Failed to reset DRM compositor state");
                    }
                    rt.drm_compositor.reset_buffers();
                    rt.pending_vblank = false;
                }
            }
        })?;

    if !session.is_active() {
        info!("Waiting for libseat session activation...");
        while !session.is_active() && state.running {
            event_loop.dispatch(Some(Duration::from_millis(50)), state)?;
        }
    }

    let mut libinput_context =
        Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    libinput_context
        .udev_assign_seat(&seat_name)
        .map_err(|()| "Failed to assign seat to libinput")?;
    let _ = libinput_context.dispatch();
    *libinput_holder.borrow_mut() = Some(libinput_context.clone());

    let libinput_backend = LibinputInputBackend::new(libinput_context);
    event_loop
        .handle()
        .insert_source(libinput_backend, |event, _, state| {
            input::handle_input_event(state, event);
        })?;

    let udev = UdevBackend::new(&seat_name)?;
    let (drm_device, drm_notifier, drm_compositor, renderer) =
        init_primary_drm(&mut session, &seat_name, &udev, state)?;

    *runtime.borrow_mut() = Some(TtyRuntime {
        drm_device,
        drm_compositor,
        renderer,
        pending_vblank: false,
        session_active: session.is_active(),
    });

    let runtime_vblank = runtime.clone();
    event_loop
        .handle()
        .insert_source(drm_notifier, move |event, _, _state| match event {
            DrmEvent::VBlank(_crtc) => {
                if let Some(rt) = runtime_vblank.borrow_mut().as_mut() {
                    if let Err(err) = rt.drm_compositor.frame_submitted() {
                        warn!(error = %err, "Failed to mark DRM frame submitted");
                    }
                    rt.pending_vblank = false;
                }
            }
            DrmEvent::Error(err) => {
                error!(error = %err, "DRM device error");
            }
        })?;

    state.restore_wallpaper();

    info!(
        "Horizon-WM started (TTY DRM backend); Super+Q: foot, Super+C: close, Ctrl+Alt+F1..F12: switch VT, Super+Escape: exit"
    );

    while state.running {
        if let Some(vt) = state.pending_vt_switch.take() {
            info!(vt, "Switching VT");
            if let Err(err) = session.change_vt(vt) {
                error!(vt, error = %err, "Failed to switch VT");
            }
        }

        state.update_frame_state();

        display.dispatch_clients(state)?;
        display.flush_clients()?;

        {
            let mut rt_guard = runtime.borrow_mut();
            if let Some(rt) = rt_guard.as_mut() {
                if rt.session_active && !rt.pending_vblank {
                    render_tty_frame(rt, state);
                }
            }
        }

        display.flush_clients()?;

        event_loop.dispatch(Some(Duration::from_millis(4)), state)?;
    }

    Ok(())
}

fn init_primary_drm(
    session: &mut LibSeatSession,
    seat_name: &str,
    udev: &UdevBackend,
    state: &mut HorizonState,
) -> Result<
    (
        DrmDevice,
        smithay::backend::drm::DrmDeviceNotifier,
        TtyDrmCompositor,
        GlesRenderer,
    ),
    Box<dyn std::error::Error>,
> {
    let mut candidates: Vec<(u64, std::path::PathBuf)> = Vec::new();
    if let Ok(Some(primary)) = primary_gpu(seat_name) {
        if let Some((dev_id, path)) = udev.device_list().find(|(_, p)| *p == &primary) {
            candidates.push((dev_id, path.to_path_buf()));
        }
    }
    if let Ok(gpus) = all_gpus(seat_name) {
        for gpu in gpus {
            if !candidates.iter().any(|(_, p)| p == &gpu) {
                if let Some((dev_id, path)) = udev.device_list().find(|(_, p)| *p == &gpu) {
                    candidates.push((dev_id, path.to_path_buf()));
                }
            }
        }
    }
    for (dev_id, path) in udev.device_list() {
        if !candidates.iter().any(|(_, p)| p == path) {
            candidates.push((dev_id, path.to_path_buf()));
        }
    }

    for (dev_id, path) in candidates {
        let fd = match session.open(&path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY) {
            Ok(fd) => fd,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to open DRM device");
                continue;
            }
        };

        let drm_fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let (mut drm_device, drm_notifier) = match DrmDevice::new(drm_fd.clone(), true) {
            Ok(res) => res,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to initialize DrmDevice");
                continue;
            }
        };

        let res_handles = match drm_device.resource_handles() {
            Ok(handles) => handles,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to query DRM resources");
                continue;
            }
        };

        let Some((connector_info, drm_mode, crtc)) =
            find_connected_output(&drm_device, &res_handles)
        else {
            warn!(path = %path.display(), "No connected DRM output on device");
            continue;
        };

        let gbm = match GbmDevice::new(drm_fd.clone()) {
            Ok(g) => g,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to create GbmDevice");
                continue;
            }
        };
        let egl_display = match unsafe { EGLDisplay::new(gbm.clone()) } {
            Ok(d) => d,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to create EGLDisplay");
                continue;
            }
        };
        let egl_context = match EGLContext::new(&egl_display) {
            Ok(c) => c,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to create EGLContext");
                continue;
            }
        };
        let renderer = match unsafe { GlesRenderer::new(egl_context) } {
            Ok(r) => r,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to create GlesRenderer");
                continue;
            }
        };
        let renderer_formats = renderer.egl_context().dmabuf_render_formats().clone();
        let renderer_formats_for_dmabuf = renderer_formats.clone();

        let drm_surface =
            match drm_device.create_surface(crtc, drm_mode, &[connector_info.handle()]) {
                Ok(s) => s,
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "Failed to create DrmSurface");
                    continue;
                }
            };

        let (phys_w, phys_h) = connector_info.size().unwrap_or((0, 0));
        let output_name = format!(
            "{:?}-{}",
            connector_info.interface(),
            connector_info.interface_id()
        );
        let output = Output::new(
            output_name.clone(),
            PhysicalProperties {
                size: (phys_w as i32, phys_h as i32).into(),
                subpixel: Subpixel::Unknown,
                make: "Horizon-WM".to_string(),
                model: "DRM".to_string(),
            },
        );

        let mode = OutputMode::from(drm_mode);
        output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            None,
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        output.create_global::<HorizonState>(&state.display_handle);
        state.space.map_output(&output, (0, 0));
        state.output_size = (mode.size.w, mode.size.h);
        state.pointer_location = (mode.size.w as f64 / 2.0, mode.size.h as f64 / 2.0);

        let gbm_allocator =
            GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
        let exporter = GbmFramebufferExporter::new(gbm.clone(), None);

        let drm_compositor = match DrmCompositor::new(
            &output,
            drm_surface,
            None,
            gbm_allocator,
            exporter,
            [Fourcc::Argb8888, Fourcc::Xrgb8888],
            renderer_formats,
            drm_device.cursor_size(),
            Some(gbm),
        ) {
            Ok(c) => c,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "Failed to create DrmCompositor");
                continue;
            }
        };
        state.init_dmabuf(renderer_formats_for_dmabuf, Some(dev_id));

        info!(
            device = %path.display(),
            output = %output_name,
            width = mode.size.w,
            height = mode.size.h,
            refresh_mhz = mode.refresh,
            "Initialized DRM output"
        );

        return Ok((drm_device, drm_notifier, drm_compositor, renderer));
    }

    Err("No usable DRM GPU with a connected output was found".into())
}

fn find_connected_output(
    drm_device: &DrmDevice,
    res_handles: &smithay::reexports::drm::control::ResourceHandles,
) -> Option<(
    connector::Info,
    smithay::reexports::drm::control::Mode,
    smithay::reexports::drm::control::crtc::Handle,
)> {
    for &conn_handle in res_handles.connectors() {
        let Ok(info) = drm_device.get_connector(conn_handle, true) else {
            continue;
        };
        if info.state() != connector::State::Connected {
            continue;
        }
        let preferred_size = info
            .modes()
            .iter()
            .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
            .map(|m| m.size());

        let Some(mode) = info
            .modes()
            .iter()
            .filter(|m| match preferred_size {
                Some(size) => m.size() == size,
                None => true,
            })
            .max_by_key(|m| {
                let out_mode = OutputMode::from(**m);
                let area = (out_mode.size.w as i64) * (out_mode.size.h as i64);
                (area, out_mode.refresh)
            })
            .copied()
        else {
            continue;
        };

        let crtc = info
            .encoders()
            .iter()
            .filter_map(|&enc| drm_device.get_encoder(enc).ok())
            .find_map(|enc| enc.crtc())
            .or_else(|| res_handles.crtcs().first().copied());

        if let Some(crtc) = crtc {
            return Some((info, mode, crtc));
        }
    }
    None
}

fn render_tty_frame(rt: &mut TtyRuntime, state: &mut HorizonState) {
    let TtyRuntime {
        drm_compositor,
        renderer,
        pending_vblank,
        ..
    } = rt;

    let elements = render::collect_render_elements(renderer, state);
    let clear_color = Color32F::new(
        render::BACKGROUND_COLOR[0],
        render::BACKGROUND_COLOR[1],
        render::BACKGROUND_COLOR[2],
        render::BACKGROUND_COLOR[3],
    );

    match drm_compositor.render_frame(renderer, &elements, clear_color, FrameFlags::DEFAULT) {
        Ok(res) => {
            if !res.is_empty {
                if let Err(err) = drm_compositor.queue_frame(()) {
                    error!(error = %err, "Failed to queue DRM frame");
                } else {
                    *pending_vblank = true;
                }
            }
        }
        Err(err) => {
            error!(error = %err, "Failed to render DRM frame");
        }
    }

    render::send_frame_callbacks(state);
}
