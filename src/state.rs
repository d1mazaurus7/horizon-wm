use std::{
    collections::VecDeque,
    os::unix::io::OwnedFd,
    process::Command,
    time::Instant,
};

use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, format::FormatSet},
        renderer::element::memory::MemoryRenderBuffer,
    },
    delegate_compositor, delegate_data_control, delegate_data_device, delegate_dmabuf,
    delegate_idle_inhibit, delegate_layer_shell, delegate_output, delegate_pointer_constraints,
    delegate_primary_selection, delegate_relative_pointer, delegate_seat, delegate_shm,
    delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_shell,
    delegate_xwayland_keyboard_grab, delegate_xwayland_shell,
    desktop::{
        layer_map_for_output, LayerSurface as DesktopLayerSurface,
        PopupKind, PopupManager, Space, Window, WindowSurfaceType,
    },
    input::{
        keyboard::{ModifiersState, XkbConfig},
        pointer::{CursorImageStatus, PointerHandle},
        Seat, SeatHandler, SeatState,
    },
    reexports::{
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode,
            shell::server::xdg_toplevel,
        },
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Client, DisplayHandle, Resource,
        },
    },
    utils::{Logical, Rectangle, Serial, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        output::{OutputHandler, OutputManagerState},
        pointer_constraints::{
            with_pointer_constraint, PointerConstraintsHandler, PointerConstraintsState,
        },
        relative_pointer::RelativePointerManagerState,
        seat::WaylandFocus,
        selection::{
            data_device::{
                set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState,
                ServerDndGrabHandler,
            },
            primary_selection::{
                set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
            },
            wlr_data_control::{DataControlHandler, DataControlState},
            SelectionHandler, SelectionTarget,
        },
        shell::{
            wlr_layer::{
                Layer, LayerSurface, WlrLayerShellHandler, WlrLayerShellState,
            },
            xdg::{
                decoration::{XdgDecorationHandler, XdgDecorationState},
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            },
        },
        shm::{ShmHandler, ShmState},
        viewporter::ViewporterState,
        xdg_activation::{
            XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
        },
        xwayland_keyboard_grab::{XWaylandKeyboardGrabHandler, XWaylandKeyboardGrabState},
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        xwm::{Reorder, ResizeEdge, X11Window, XwmId},
        X11Surface, X11Wm, XWaylandClientData, XwmHandler,
    },
};
use tracing::{debug, error, info, warn};

use crate::{
    config::{ConfigWatcher, HorizonConfig},
    ipc::{IpcCommand, IpcRequest},
    launcher::LauncherState,
    layout::{self, Mode, WindowState, DEFAULT_WINDOW_SIZE},
    notifications::NotificationManager,
    render,
    screenshot::ScreenshotState,
};

pub const MIN_ZOOM: f64 = 0.2;
pub const MAX_ZOOM: f64 = 3.0;

/// Per-client Wayland state required by Smithay's compositor handler.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, client_id: ClientId) {
        debug!(?client_id, "Wayland client initialized");
    }

    fn disconnected(&self, client_id: ClientId, reason: DisconnectReason) {
        debug!(?client_id, ?reason, "Wayland client disconnected");
    }
}

/// Core state of the Horizon-WM compositor.
pub struct HorizonState {
    pub display_handle: DisplayHandle,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub xwayland_shell_state: XWaylandShellState,
    pub xwm: Option<X11Wm>,
    pub x11_display: Option<String>,
    pub shm_state: ShmState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub data_control_state: DataControlState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub layer_shell_state: WlrLayerShellState,
    pub output_manager_state: OutputManagerState,
    pub viewporter_state: ViewporterState,
    pub relative_pointer_state: RelativePointerManagerState,
    pub pointer_constraints_state: PointerConstraintsState,
    pub xdg_activation_state: XdgActivationState,
    pub xwayland_keyboard_grab_state: XWaylandKeyboardGrabState,
    pub idle_inhibit_state: IdleInhibitManagerState,
    pub seat: Seat<Self>,
    pub space: Space<Window>,

    pub mode: Mode,
    pub windows: Vec<WindowState>,
    pub layer_surfaces: Vec<LayerSurface>,
    pub popups: PopupManager,
    pub notifications: NotificationManager,
    pub glass_runtime: horizon_glass::GlassRuntime,
    pub launcher: LauncherState,
    pub screenshot: ScreenshotState,
    pub ipc_socket_path: Option<std::path::PathBuf>,
    shell_reloader: ShellReloader,
    glass_last_mode: Option<Mode>,
    glass_last_size: (i32, i32),
    glass_last_config: Option<crate::config::GlassConfig>,
    glass_last_launcher_rev: u64,
    glass_last_time_check: Instant,
    glass_time_str: String,
    pub config: HorizonConfig,
    pub config_watcher: ConfigWatcher,
    pub active_window_idx: Option<usize>,
    pub camera_offset: (f64, f64),
    pub camera_velocity: (f64, f64),
    pub camera_target: Option<(f64, f64)>,
    pub pan_samples: VecDeque<(Instant, f64, f64)>,
    pub zoom: f64,
    pub zoom_target: f64,
    pub zoom_velocity: f64,
    pub zoom_anchor: (f64, f64),

    pub pointer_location: (f64, f64),
    pub cursor_buffer: MemoryRenderBuffer,
    pub output_size: (i32, i32),
    pub modifiers: ModifiersState,
    pub is_panning: bool,
    pub dragging_window: Option<(usize, (f64, f64))>,
    pub resizing_window: Option<(usize, (f64, f64), (i32, i32))>,
    pub last_resize_configure: Instant,
    pub last_resize_size: (i32, i32),

    pub socket_name: String,
    pub start_time: Instant,
    pub last_frame_time: Instant,
    pub running: bool,
    pub pending_vt_switch: Option<i32>,
}

impl HorizonState {
    /// Creates a new `HorizonState` bound to the given display handle and socket name.
    pub fn new(
        display_handle: DisplayHandle,
        socket_name: String,
        notifications: NotificationManager,
        config_watcher: ConfigWatcher,
        config: HorizonConfig,
    ) -> Self {
        let compositor_state = CompositorState::new::<Self>(&display_handle);
        let xdg_shell_state = XdgShellState::new::<Self>(&display_handle);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&display_handle);
        let xwayland_shell_state = XWaylandShellState::new::<Self>(&display_handle);
        let shm_state = ShmState::new::<Self>(&display_handle, vec![]);
        let mut seat_state = SeatState::new();
        let seat = seat_state.new_wl_seat(&display_handle, "horizon-seat");
        let data_device_state = DataDeviceState::new::<Self>(&display_handle);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&display_handle);
        let data_control_state =
            DataControlState::new::<Self, _>(&display_handle, Some(&primary_selection_state), |_| {
                true
            });
        let dmabuf_state = DmabufState::new();
        let layer_shell_state = WlrLayerShellState::new::<Self>(&display_handle);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&display_handle);
        let viewporter_state = ViewporterState::new::<Self>(&display_handle);
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(&display_handle);
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(&display_handle);
        let xdg_activation_state = XdgActivationState::new::<Self>(&display_handle);
        let xwayland_keyboard_grab_state = XWaylandKeyboardGrabState::new::<Self>(&display_handle);
        let idle_inhibit_state = IdleInhibitManagerState::new::<Self>(&display_handle);

        Self {
            display_handle,
            compositor_state,
            xdg_shell_state,
            xdg_decoration_state,
            xwayland_shell_state,
            xwm: None,
            x11_display: None,
            shm_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            data_control_state,
            dmabuf_state,
            dmabuf_global: None,
            layer_shell_state,
            output_manager_state,
            viewporter_state,
            relative_pointer_state,
            pointer_constraints_state,
            xdg_activation_state,
            xwayland_keyboard_grab_state,
            idle_inhibit_state,
            seat,
            space: Space::default(),
            mode: Mode::Canvas,
            windows: Vec::new(),
            layer_surfaces: Vec::new(),
            popups: PopupManager::default(),
            notifications,
            glass_runtime: horizon_glass::GlassRuntime::new(),
            launcher: LauncherState::new(),
            screenshot: ScreenshotState::new(),
            ipc_socket_path: None,
            shell_reloader: ShellReloader::new(),
            glass_last_mode: None,
            glass_last_size: (0, 0),
            glass_last_config: None,
            glass_last_launcher_rev: u64::MAX,
            glass_last_time_check: Instant::now(),
            glass_time_str: String::new(),
            config,
            config_watcher,
            active_window_idx: None,
            camera_offset: (0.0, 0.0),
            camera_velocity: (0.0, 0.0),
            camera_target: None,
            pan_samples: VecDeque::new(),
            zoom: 1.0,
            zoom_target: 1.0,
            zoom_velocity: 0.0,
            zoom_anchor: (640.0, 360.0),
            pointer_location: (640.0, 360.0),
            cursor_buffer: render::create_cursor_buffer(),
            output_size: (1280, 720),
            modifiers: ModifiersState::default(),
            is_panning: false,
            dragging_window: None,
            resizing_window: None,
            last_resize_configure: Instant::now(),
            last_resize_size: (0, 0),
            socket_name,
            start_time: Instant::now(),
            last_frame_time: Instant::now(),
            running: true,
            pending_vt_switch: None,
        }
    }

    /// Zooms the Infinite Canvas around `anchor_screen` using spring physics (or immediately if animations are disabled).
    pub fn apply_zoom(&mut self, factor: f64, anchor_screen: (f64, f64)) {
        self.zoom_anchor = anchor_screen;
        self.camera_target = None;
        let mut new_target = (self.zoom_target * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (new_target - 1.0).abs() < 0.025 {
            new_target = 1.0;
        }
        if !self.config.animations.enabled {
            let world_before = layout::screen_to_world(anchor_screen, self.camera_offset, self.zoom);
            self.camera_offset = (
                world_before.0 - anchor_screen.0 / new_target,
                world_before.1 - anchor_screen.1 / new_target,
            );
            if (new_target - 1.0).abs() < 1e-6 {
                self.camera_offset.0 = self.camera_offset.0.round();
                self.camera_offset.1 = self.camera_offset.1.round();
            }
            self.zoom = new_target;
            self.zoom_target = new_target;
            self.zoom_velocity = 0.0;
        } else {
            self.zoom_target = new_target;
        }
    }

    /// Resets zoom to 1.0 around `anchor_screen` for pixel-sharp 1:1 rendering.
    pub fn reset_zoom(&mut self, anchor_screen: (f64, f64)) {
        self.zoom_anchor = anchor_screen;
        self.camera_target = None;
        if !self.config.animations.enabled {
            let world_before = layout::screen_to_world(anchor_screen, self.camera_offset, self.zoom);
            self.zoom = 1.0;
            self.zoom_target = 1.0;
            self.zoom_velocity = 0.0;
            self.camera_offset = (
                (world_before.0 - anchor_screen.0).round(),
                (world_before.1 - anchor_screen.1).round(),
            );
        } else {
            self.zoom_target = 1.0;
        }
    }

    /// Returns `true` if any camera, zoom, window, or launcher animation is currently active.
    pub fn is_animating(&self) -> bool {
        let zoom_active =
            (self.zoom - self.zoom_target).abs() > 1e-5 || self.zoom_velocity.abs() > 1e-4;
        let camera_active = self.camera_target.is_some()
            || self.camera_velocity.0.abs() > 2.0
            || self.camera_velocity.1.abs() > 2.0;
        let windows_active = self
            .windows
            .iter()
            .any(|w| w.is_closing || w.anim_open < 1.0);
        zoom_active || camera_active || windows_active || self.launcher.is_animating()
    }

    /// Updates the `horizon-glass` top-bar panel when mode, output size, or clock minute changes.
    pub fn sync_glass_panels(&mut self) {
        let mut time_changed = false;
        if self.glass_time_str.is_empty() || self.glass_last_time_check.elapsed().as_secs() >= 5 {
            self.glass_last_time_check = Instant::now();
            if let Ok(out) = Command::new("date").arg("+%H:%M").output() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() && s != self.glass_time_str {
                    self.glass_time_str = s;
                    time_changed = true;
                }
            }
            if self.glass_time_str.is_empty() {
                self.glass_time_str = "--:--".to_string();
                time_changed = true;
            }
        }

        let reloaded = self.shell_reloader.poll_reload();
        let theme_changed = self.glass_runtime.poll_theme_reload();
        let mode_changed = self.glass_last_mode != Some(self.mode);
        let size_changed = self.glass_last_size != self.output_size;
        let config_changed = self.glass_last_config.as_ref() != Some(&self.config.glass);
        let launcher_rev = self.launcher.revision();
        let launcher_changed = self.glass_last_launcher_rev != launcher_rev;

        if reloaded
            || theme_changed
            || mode_changed
            || size_changed
            || time_changed
            || config_changed
            || launcher_changed
        {
            self.glass_last_mode = Some(self.mode);
            self.glass_last_size = self.output_size;
            self.glass_last_config = Some(self.config.glass.clone());
            self.glass_last_launcher_rev = launcher_rev;

            if !self.config.glass.enabled && !self.launcher.is_visible() {
                self.glass_runtime.set_panels(Vec::new(), self.output_size);
                return;
            }

            let theme = self.glass_runtime.theme().clone();
            let mode_label = match self.mode {
                Mode::Tiling => "Tiling",
                Mode::Canvas => "Canvas",
            };
            let mut panels = if self.config.glass.enabled {
                self.shell_reloader
                    .build_panels(mode_label, &self.glass_time_str, &theme)
                    .unwrap_or_else(|| {
                        let bar_height = 40.0;
                        let mode_pill = horizon_glass::GlassNode::card()
                            .padding_x(12.0)
                            .padding_y(4.0)
                            .corner_radius(14.0)
                            .bg_color(theme.primary_container)
                            .border_color([0, 0, 0, 0])
                            .child(
                                horizon_glass::GlassNode::text(mode_label)
                                    .font_size(13.0)
                                    .color(theme.on_primary_container),
                            );
                        vec![horizon_glass::GlassPanel::new("top-bar")
                            .anchor(horizon_glass::Anchor::Top)
                            .margin(12.0)
                            .height(bar_height)
                            .corner_radius(bar_height / 2.0)
                            .bg_color(theme.surface_container)
                            .border_color(theme.outline_variant)
                            .border_width(1.0)
                            .shadow(0.28, 14.0, [0.0, 4.0])
                            .child(
                                horizon_glass::GlassNode::row()
                                    .padding_x(16.0)
                                    .padding_y(6.0)
                                    .gap(12.0)
                                    .child(mode_pill)
                                    .child(horizon_glass::GlassNode::spacer())
                                    .child(
                                        horizon_glass::GlassNode::text(&self.glass_time_str)
                                            .font_size(14.0)
                                            .color(theme.on_surface),
                                    ),
                            )]
                    })
            } else {
                Vec::new()
            };

            if self.launcher.is_visible() {
                panels.push(self.launcher.build_panel(&theme));
            }

            let cfg = &self.config.glass;
            for panel in &mut panels {
                if panel.id == "launcher" {
                    continue;
                }
                if let Some(r) = cfg.corner_radius {
                    panel.corner_radius = r.max(0.0);
                }
                if let Some(bw) = cfg.border_width {
                    panel.border_width = bw.max(0.0);
                }
                if let Some(so) = cfg.shadow_opacity {
                    panel.shadow_opacity = so.clamp(0.0, 1.0);
                }
                if let Some(sr) = cfg.shadow_radius {
                    panel.shadow_radius = sr.max(0.0);
                }
            }

            self.glass_runtime.set_panels(panels, self.output_size);
        }
    }

    /// Initializes `zwp_linux_dmabuf_v1` global with renderer formats and optional DRM device id.
    pub fn init_dmabuf(&mut self, formats: FormatSet, main_device: Option<u64>) {
        if let Some(dev_id) = main_device {
            match DmabufFeedbackBuilder::new(dev_id, formats.clone()).build() {
                Ok(feedback) => {
                    self.dmabuf_global = Some(
                        self.dmabuf_state
                            .create_global_with_default_feedback::<Self>(
                                &self.display_handle,
                                &feedback,
                            ),
                    );
                    info!(dev_id, "Initialized dmabuf global with feedback");
                    return;
                }
                Err(err) => {
                    error!(error = %err, "Failed to build dmabuf feedback, falling back");
                }
            }
        }
        self.dmabuf_global = Some(
            self.dmabuf_state
                .create_global::<Self>(&self.display_handle, formats),
        );
        info!("Initialized dmabuf global");
    }

    /// Records a panning delta sample for velocity calculation on release.
    pub fn record_pan_sample(&mut self, dx: f64, dy: f64) {
        let now = Instant::now();
        self.pan_samples.push_back((now, dx, dy));
        while let Some(&(ts, _, _)) = self.pan_samples.front() {
            if now.duration_since(ts).as_millis() > 75 {
                self.pan_samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// Computes release flick velocity from recent panning samples.
    pub fn finish_panning(&mut self) {
        self.is_panning = false;
        let now = Instant::now();
        while let Some(&(ts, _, _)) = self.pan_samples.front() {
            if now.duration_since(ts).as_millis() > 75 {
                self.pan_samples.pop_front();
            } else {
                break;
            }
        }

        if !self.config.inertia.enabled {
            self.camera_velocity = (0.0, 0.0);
            self.pan_samples.clear();
            return;
        }

        if let Some(&(first_ts, _, _)) = self.pan_samples.front() {
            let mut sum_x = 0.0;
            let mut sum_y = 0.0;
            for &(_, dx, dy) in &self.pan_samples {
                sum_x += dx;
                sum_y += dy;
            }
            let dt = now.duration_since(first_ts).as_secs_f64().max(0.016);
            let strength = self.config.inertia.strength.max(0.0);
            self.camera_velocity = ((sum_x / dt) * strength, (sum_y / dt) * strength);
        } else {
            self.camera_velocity = (0.0, 0.0);
        }
        self.pan_samples.clear();
    }

    /// Updates config hot-reload, camera inertia, target centering, notifications, and window animations.
    pub fn update_frame_state(&mut self) {
        if let Some(new_cfg) = self.config_watcher.poll_reload() {
            let kb_changed = new_cfg.keyboard != self.config.keyboard;
            self.config = new_cfg;
            if kb_changed {
                if let Some(keyboard) = self.seat.get_keyboard() {
                    let kb = self.config.keyboard.clone();
                    let xkb = XkbConfig {
                        rules: "",
                        model: &kb.model,
                        layout: &kb.layout,
                        variant: &kb.variant,
                        options: (!kb.options.is_empty()).then(|| kb.options.clone()),
                    };
                    if let Err(err) = keyboard.set_xkb_config(self, xkb) {
                        error!(?err, "Failed to apply reloaded XKB config");
                    } else {
                        info!(layout = %kb.layout, "Reloaded keyboard layout");
                    }
                }
            }
        }
        self.notifications.tick();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame_time).as_secs_f64().min(0.05);
        self.last_frame_time = now;

        let anim_enabled = self.config.animations.enabled;
        let anim_speed = self.config.animations.speed.max(0.1);
        self.launcher.tick(dt * anim_speed, anim_enabled);
        self.sync_glass_panels();

        // Spring-animated zoom in log-space around `zoom_anchor`
        let old_zoom = self.zoom;
        if anim_enabled
            && ((self.zoom - self.zoom_target).abs() > 1e-5 || self.zoom_velocity.abs() > 1e-4)
        {
            let mut x = self.zoom.ln();
            let target_x = self.zoom_target.ln();
            let omega = 16.5 * anim_speed;
            let zeta = 0.76;
            let k = omega * omega;
            let c = 2.0 * zeta * omega;

            let sub_steps = ((dt / 0.002).ceil() as usize).clamp(1, 32);
            let sub_dt = dt / sub_steps as f64;
            for _ in 0..sub_steps {
                let accel = -k * (x - target_x) - c * self.zoom_velocity;
                self.zoom_velocity += accel * sub_dt;
                x += self.zoom_velocity * sub_dt;
            }

            let new_zoom = x.exp().clamp(MIN_ZOOM, MAX_ZOOM);
            if (new_zoom - self.zoom_target).abs() < 1e-4 && self.zoom_velocity.abs() < 1e-3 {
                self.zoom = self.zoom_target;
                self.zoom_velocity = 0.0;
            } else {
                self.zoom = new_zoom;
                if (new_zoom <= MIN_ZOOM && self.zoom_velocity < 0.0)
                    || (new_zoom >= MAX_ZOOM && self.zoom_velocity > 0.0)
                {
                    self.zoom_velocity = 0.0;
                }
            }
        } else if (self.zoom - self.zoom_target).abs() > 1e-6 {
            self.zoom = self.zoom_target;
            self.zoom_velocity = 0.0;
        }

        if (self.zoom - old_zoom).abs() > 1e-9 {
            let world_before =
                layout::screen_to_world(self.zoom_anchor, self.camera_offset, old_zoom);
            self.camera_offset = (
                world_before.0 - self.zoom_anchor.0 / self.zoom,
                world_before.1 - self.zoom_anchor.1 / self.zoom,
            );
            if self.zoom_velocity == 0.0 && (self.zoom - 1.0).abs() < 1e-6 {
                self.camera_offset.0 = self.camera_offset.0.round();
                self.camera_offset.1 = self.camera_offset.1.round();
            }
        }

        // Window open / close animations
        for win in &mut self.windows {
            if win.is_closing {
                if anim_enabled {
                    win.anim_close = (win.anim_close - (dt * anim_speed) / 0.16).max(0.0);
                } else {
                    win.anim_close = 0.0;
                }
                if win.anim_close <= 0.0 && !win.close_sent {
                    win.close_sent = true;
                    if let Some(toplevel) = win.window.toplevel() {
                        toplevel.send_close();
                    } else if let Some(x11) = win.window.x11_surface() {
                        let _ = x11.close();
                    }
                }
            } else if win.anim_open < 1.0 {
                if anim_enabled {
                    win.anim_open = (win.anim_open + (dt * anim_speed) / 0.22).min(1.0);
                } else {
                    win.anim_open = 1.0;
                }
            }
        }

        if self.is_panning {
            return;
        }

        if let Some(target) = self.camera_target {
            let dx = target.0 - self.camera_offset.0;
            let dy = target.1 - self.camera_offset.1;
            if dx.abs() < 0.5 && dy.abs() < 0.5 {
                self.camera_offset = target;
                self.camera_target = None;
            } else {
                let t = 1.0 - (-12.0 * dt).exp();
                self.camera_offset.0 += dx * t;
                self.camera_offset.1 += dy * t;
            }
            return;
        }

        if !self.config.inertia.enabled {
            self.camera_velocity = (0.0, 0.0);
            return;
        }

        if self.camera_velocity.0.abs() > 2.0 || self.camera_velocity.1.abs() > 2.0 {
            self.camera_offset.0 += self.camera_velocity.0 * dt;
            self.camera_offset.1 += self.camera_velocity.1 * dt;
            let friction = self.config.inertia.friction.max(0.1);
            let decay = (-friction * dt).exp();
            self.camera_velocity.0 *= decay;
            self.camera_velocity.1 *= decay;
        } else {
            self.camera_velocity = (0.0, 0.0);
            if (self.zoom - 1.0).abs() < 1e-6 {
                self.camera_offset.0 = self.camera_offset.0.round();
                self.camera_offset.1 = self.camera_offset.1.round();
            }
        }
    }

    /// Smoothly pans the camera so that window `idx` is centered on screen.
    pub fn focus_camera_on_window(&mut self, idx: usize) {
        if idx >= self.windows.len() {
            return;
        }
        let idx = self.raise_window(idx);
        self.focus_window_idx(Some(idx));

        let win = &self.windows[idx];
        let win_center_x = win.canvas_pos.0 + win.canvas_size.0.max(1) as f64 / 2.0;
        let win_center_y = win.canvas_pos.1 + win.canvas_size.1.max(1) as f64 / 2.0;
        let half_w = (self.output_size.0.max(1) as f64 / 2.0) / self.zoom;
        let half_h = (self.output_size.1.max(1) as f64 / 2.0) / self.zoom;

        self.camera_velocity = (0.0, 0.0);
        self.camera_target = Some((win_center_x - half_w, win_center_y - half_h));
    }

    /// Moves window `idx` to the top of the z-order stack and returns its new index.
    pub fn raise_window(&mut self, idx: usize) -> usize {
        if idx + 1 >= self.windows.len() {
            return idx;
        }
        let win = self.windows.remove(idx);
        self.windows.push(win);
        let new_idx = self.windows.len() - 1;
        self.active_window_idx = Some(new_idx);
        new_idx
    }

    /// Toggles fullscreen mode on the currently active window.
    pub fn toggle_fullscreen(&mut self) {
        let Some(idx) = self
            .active_window_idx
            .or_else(|| self.windows.len().checked_sub(1))
        else {
            return;
        };
        let target = !self.windows[idx].is_fullscreen;
        self.set_window_fullscreen(idx, target);
    }

    /// Sets fullscreen state on window `idx`.
    pub fn set_window_fullscreen(&mut self, idx: usize, fullscreen: bool) {
        if idx >= self.windows.len() || self.windows[idx].is_fullscreen == fullscreen {
            return;
        }
        if self.windows[idx]
            .window
            .x11_surface()
            .is_some_and(|x| x.is_override_redirect())
        {
            return;
        }

        let idx = self.raise_window(idx);
        let output_size = self.output_size;

        if !fullscreen {
            let saved_pos = self.windows[idx].saved_canvas_pos;
            let saved_size = self.windows[idx].saved_canvas_size;
            self.windows[idx].is_fullscreen = false;
            self.windows[idx].canvas_pos = saved_pos;
            self.windows[idx].canvas_size = saved_size;
            if let Some(toplevel) = self.windows[idx].window.toplevel() {
                toplevel.with_pending_state(|s| {
                    s.states.unset(xdg_toplevel::State::Fullscreen);
                    s.size = Some(saved_size.into());
                });
                toplevel.send_configure();
            } else if let Some(x11) = self.windows[idx].window.x11_surface() {
                let _ = x11.set_fullscreen(false);
                let _ = x11.configure(Rectangle::new(
                    (saved_pos.0.round() as i32, saved_pos.1.round() as i32).into(),
                    saved_size.into(),
                ));
            }
        } else {
            let cur_pos = self.windows[idx].canvas_pos;
            let cur_size = self.windows[idx].canvas_size;
            self.windows[idx].saved_canvas_pos = cur_pos;
            self.windows[idx].saved_canvas_size = cur_size;
            self.windows[idx].is_fullscreen = true;
            if let Some(toplevel) = self.windows[idx].window.toplevel() {
                toplevel.with_pending_state(|s| {
                    s.states.set(xdg_toplevel::State::Fullscreen);
                    s.size = Some(output_size.into());
                });
                toplevel.send_configure();
            } else if let Some(x11) = self.windows[idx].window.x11_surface() {
                let _ = x11.set_fullscreen(true);
                let _ = x11.configure(Rectangle::new((0, 0).into(), output_size.into()));
            }
        }
    }

    /// Syncs an X11 window's root-space geometry with its Horizon canvas position and size.
    pub fn sync_x11_geometry(win: &WindowState) {
        if win.is_fullscreen {
            return;
        }
        if let Some(x11) = win.window.x11_surface() {
            if !x11.is_override_redirect() {
                let _ = x11.configure(Rectangle::new(
                    (
                        win.canvas_pos.0.round() as i32,
                        win.canvas_pos.1.round() as i32,
                    )
                        .into(),
                    (win.canvas_size.0.max(1), win.canvas_size.1.max(1)).into(),
                ));
            }
        }
    }

    /// Sets keyboard focus to the window at `idx`, raises it to the top, and marks it active.
    pub fn focus_window_idx(&mut self, idx: Option<usize>) {
        if let Some(old_idx) = self.active_window_idx {
            if old_idx < self.windows.len() && Some(old_idx) != idx {
                if self.windows[old_idx].window.set_activated(false) {
                    if let Some(toplevel) = self.windows[old_idx].window.toplevel() {
                        toplevel.send_configure();
                    }
                }
            }
        }

        let raised = idx
            .filter(|&i| {
                i < self.windows.len()
                    && !self.windows[i].is_closing
                    && !self.windows[i]
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|i| self.raise_window(i));
        self.active_window_idx = raised;

        if let Some(new_idx) = self.active_window_idx {
            if self.windows[new_idx].window.set_activated(true) {
                if let Some(toplevel) = self.windows[new_idx].window.toplevel() {
                    toplevel.send_configure();
                }
            }
        }

        if let Some(keyboard) = self.seat.get_keyboard() {
            let surface = self
                .active_window_idx
                .and_then(|i| self.windows[i].window.wl_surface().map(|s| s.into_owned()));
            keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    /// Returns `(window_idx, surface_local_pos)` for the topmost manageable window under `screen_pos`.
    pub fn window_under_screen_pos(&self, screen_pos: (f64, f64)) -> Option<(usize, (f64, f64))> {
        let world = layout::screen_to_world(screen_pos, self.camera_offset, self.zoom);
        for (idx, win) in self.windows.iter().enumerate().rev() {
            if win.is_closing
                || win
                    .window
                    .x11_surface()
                    .is_some_and(|x| x.is_override_redirect())
            {
                continue;
            }
            if win.is_fullscreen {
                let ww = self.output_size.0.max(1) as f64;
                let wh = self.output_size.1.max(1) as f64;
                if screen_pos.0 >= 0.0
                    && screen_pos.0 < ww
                    && screen_pos.1 >= 0.0
                    && screen_pos.1 < wh
                {
                    return Some((idx, screen_pos));
                }
                continue;
            }

            let wx = win.canvas_pos.0;
            let wy = win.canvas_pos.1;
            let ww = win.canvas_size.0.max(1) as f64;
            let wh = win.canvas_size.1.max(1) as f64;

            if world.0 >= wx && world.0 < wx + ww && world.1 >= wy && world.1 < wy + wh {
                return Some((idx, (world.0 - wx, world.1 - wy)));
            }
        }
        None
    }

    /// Returns `(surface, surface_origin, window_idx)` under `screen_pos`, checking popups and input regions.
    pub fn surface_under_screen_pos(
        &self,
        screen_pos: (f64, f64),
    ) -> Option<(WlSurface, (f64, f64), Option<usize>)> {
        let world = layout::screen_to_world(screen_pos, self.camera_offset, self.zoom);

        for (idx, win) in self.windows.iter().enumerate().rev() {
            if win.is_closing || win.window.wl_surface().is_none() {
                continue;
            }

            let geo = win.window.geometry();
            let (base_x, base_y, check_pos) = if win.is_fullscreen {
                (0.0, 0.0, screen_pos)
            } else {
                (win.canvas_pos.0, win.canvas_pos.1, world)
            };
            let surf_x = base_x - geo.loc.x as f64;
            let surf_y = base_y - geo.loc.y as f64;
            let local_to_surf = (check_pos.0 - surf_x, check_pos.1 - surf_y);

            if let Some((surface, sub_offset)) =
                win.window.surface_under(local_to_surf, WindowSurfaceType::ALL)
            {
                let origin = (
                    surf_x + sub_offset.x as f64,
                    surf_y + sub_offset.y as f64,
                );
                return Some((surface, origin, Some(idx)));
            }
        }
        None
    }

    /// Starts the close animation on the active window and immediately moves focus to the next window.
    pub fn close_active_window(&mut self) {
        let is_manageable = |w: &WindowState| {
            !w.is_closing
                && !w
                    .window
                    .x11_surface()
                    .is_some_and(|x| x.is_override_redirect())
        };
        let target_idx = self
            .active_window_idx
            .filter(|&i| i < self.windows.len() && is_manageable(&self.windows[i]))
            .or_else(|| self.windows.iter().rposition(is_manageable));

        if let Some(idx) = target_idx {
            info!("Starting close animation for active window");
            self.windows[idx].is_closing = true;
            let next = self.windows.iter().rposition(is_manageable);
            self.focus_window_idx(next);
        } else {
            debug!("No active window to close");
        }
    }

    /// Adjusts default sink volume by `delta_percent` (positive or negative) via `wpctl` or `pactl`.
    pub fn adjust_volume(&self, delta_percent: i32) {
        if delta_percent == 0 {
            return;
        }
        let wp_arg = if delta_percent > 0 {
            format!("{}%+", delta_percent)
        } else {
            format!("{}%-", -delta_percent)
        };
        let pa_arg = if delta_percent > 0 {
            format!("+{}%", delta_percent)
        } else {
            format!("{}%", delta_percent)
        };
        std::thread::spawn(move || {
            let ok = Command::new("wpctl")
                .args(["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &wp_arg])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                let _ = Command::new("pactl")
                    .args(["set-sink-volume", "@DEFAULT_SINK@", &pa_arg])
                    .status();
            }
        });
    }

    /// Toggles mute on the default audio sink via `wpctl` or `pactl`.
    pub fn toggle_mute(&self) {
        std::thread::spawn(move || {
            let ok = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                let _ = Command::new("pactl")
                    .args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
                    .status();
            }
        });
    }

    /// Spawns configured terminal with `WAYLAND_DISPLAY` pointing to this compositor's socket.
    pub fn spawn_terminal(&self) {
        self.spawn_shell_command(&self.config.keybinds.terminal_cmd);
    }

    /// Spawns configured launcher or toggles the built-in glass launcher.
    pub fn spawn_launcher(&mut self) {
        let cmd = self.config.keybinds.launcher_cmd.trim().to_ascii_lowercase();
        if cmd.is_empty() || matches!(cmd.as_str(), "internal" | "glass" | "horizon-launcher") {
            self.launcher.toggle();
        } else {
            let line = self.config.keybinds.launcher_cmd.clone();
            self.spawn_shell_command(&line);
        }
    }

    /// Launches a desktop application entry and closes the glass launcher.
    pub fn launch_app(&mut self, exec: &str, terminal: bool) {
        if terminal {
            let full = format!("{} -e {}", self.config.keybinds.terminal_cmd, exec);
            self.spawn_shell_command(&full);
        } else {
            info!(wayland_display = %self.socket_name, exec = %exec, "Launching desktop app");
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(exec)
                .env("WAYLAND_DISPLAY", &self.socket_name)
                .env_remove("LD_LIBRARY_PATH");
            if let Some(ref sock) = self.ipc_socket_path {
                cmd.env("HORIZON_IPC_SOCK", sock);
            }
            if let Err(err) = cmd.spawn() {
                error!(error = %err, exec, "Failed to launch desktop app");
            }
        }
        self.launcher.close();
    }

    /// Handles an incoming IPC command from `horizon-ctl` or another external client.
    pub fn handle_ipc(&mut self, req: IpcRequest) {
        let reply = match req.command {
            IpcCommand::Ping => "pong".to_string(),
            IpcCommand::LauncherToggle => {
                self.launcher.toggle();
                if self.launcher.is_open {
                    "ok: launcher opened".to_string()
                } else {
                    "ok: launcher closed".to_string()
                }
            }
            IpcCommand::LauncherOpen => {
                self.launcher.open();
                "ok: launcher opened".to_string()
            }
            IpcCommand::LauncherClose => {
                self.launcher.close();
                "ok: launcher closed".to_string()
            }
            IpcCommand::ModeTiling => {
                self.mode = Mode::Tiling;
                "ok: mode tiling".to_string()
            }
            IpcCommand::ModeCanvas => {
                self.mode = Mode::Canvas;
                "ok: mode canvas".to_string()
            }
            IpcCommand::ModeToggle => {
                self.mode = match self.mode {
                    Mode::Tiling => Mode::Canvas,
                    Mode::Canvas => Mode::Tiling,
                };
                format!("ok: mode {:?}", self.mode)
            }
            IpcCommand::Spawn(cmdline) => {
                self.spawn_shell_command(&cmdline);
                "ok: spawned".to_string()
            }
        };
        let _ = req.reply_tx.send(reply);
    }

    fn spawn_shell_command(&self, cmdline: &str) {
        let mut parts = cmdline.split_whitespace();
        let Some(prog) = parts.next() else {
            return;
        };
        let args: Vec<&str> = parts.collect();
        info!(wayland_display = %self.socket_name, cmd = %cmdline, "Spawning command");
        let mut cmd = Command::new(prog);
        cmd.args(&args)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env_remove("LD_LIBRARY_PATH");
        if let Some(ref sock) = self.ipc_socket_path {
            cmd.env("HORIZON_IPC_SOCK", sock);
        }
        match cmd.spawn() {
            Ok(child) => info!(pid = child.id(), prog, "Spawned command"),
            Err(err) => error!(error = %err, prog, "Failed to spawn command"),
        }
    }
}

impl BufferHandler for HorizonState {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl CompositorHandler for HorizonState {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(state) = client.get_data::<ClientState>() {
            &state.compositor_state
        } else if let Some(xwayland) = client.get_data::<XWaylandClientData>() {
            &xwayland.compositor_state
        } else {
            panic!("ClientState or XWaylandClientData must be attached to every client")
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        self.popups.commit(surface);
        if let Some(output) = self
            .space
            .outputs()
            .find(|o| {
                let map = layer_map_for_output(o);
                map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .cloned()
        {
            output.enter(surface);
            let mut map = layer_map_for_output(&output);
            map.arrange();
            return;
        }

        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.wl_surface().as_deref() == Some(surface))
        {
            for output in self.space.outputs() {
                output.enter(surface);
            }
            self.windows[idx].window.on_commit();
            let geo_size = self.windows[idx].window.geometry().size;
            if geo_size.w > 0 && geo_size.h > 0 {
                let new_size = (geo_size.w, geo_size.h);
                if self.windows[idx].canvas_size != new_size {
                    self.windows[idx].canvas_size = new_size;
                    self.windows[idx].current_rect.size =
                        (new_size.0 as f64, new_size.1 as f64).into();
                    if !self.windows[idx].user_placed && !self.windows[idx].is_fullscreen {
                        layout::resolve_overlaps(&mut self.windows, idx);
                        for win in &self.windows {
                            Self::sync_x11_geometry(win);
                        }
                    }
                }
            }
        }
    }
}

impl ShmHandler for HorizonState {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for HorizonState {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let prefer_no_csd = self.config.prefer_no_csd;
        let bounds = self.output_size;
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Activated);
            state.bounds = Some(bounds.into());
            if prefer_no_csd {
                state.decoration_mode = Some(DecorationMode::ServerSide);
            }
        });
        surface.send_configure();
        for output in self.space.outputs() {
            output.enter(surface.wl_surface());
        }

        let window = Window::new_wayland_window(surface);
        let desired_pos = (self.camera_offset.0 + 40.0, self.camera_offset.1 + 40.0);
        let pos = layout::find_non_overlapping_pos(&self.windows, desired_pos, DEFAULT_WINDOW_SIZE);
        let tile_index = self.windows.len();

        self.windows.push(WindowState::new(window, pos, tile_index));
        self.focus_window_idx(Some(tile_index));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        else {
            return;
        };

        self.windows.remove(idx);
        for (i, win) in self.windows.iter_mut().enumerate() {
            win.tile_index = i;
        }

        if let Some((drag_idx, _)) = self.dragging_window {
            if drag_idx == idx {
                self.dragging_window = None;
            } else if drag_idx > idx {
                self.dragging_window.as_mut().unwrap().0 = drag_idx - 1;
            }
        }

        if let Some((resize_idx, _, _)) = self.resizing_window {
            if resize_idx == idx {
                self.resizing_window = None;
            } else if resize_idx > idx {
                self.resizing_window.as_mut().unwrap().0 = resize_idx - 1;
            }
        }

        let next_focus = match self.active_window_idx {
            Some(active) if active == idx => self.windows.len().checked_sub(1),
            Some(active) if active > idx => Some(active - 1),
            other => other,
        };
        self.focus_window_idx(next_focus);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        if let Err(err) = self.popups.track_popup(PopupKind::from(surface.clone())) {
            warn!(?err, "Failed to track popup");
        }
        if let Err(err) = surface.send_configure() {
            warn!(?err, "Failed to send popup configure");
        }
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            let geometry = positioner.get_geometry();
            state.geometry = geometry;
            state.positioner = positioner;
        });
        surface.send_repositioned(token);
        let _ = surface.send_configure();
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        {
            let target_output = output.or_else(|| {
                self.space
                    .outputs()
                    .next()
                    .and_then(|o| o.client_outputs(&surface.wl_surface().client()?).into_iter().next())
            });
            let output_size = self.output_size;
            if self.windows[idx].is_fullscreen {
                surface.with_pending_state(|s| {
                    s.states.set(xdg_toplevel::State::Fullscreen);
                    s.size = Some(output_size.into());
                    s.fullscreen_output = target_output;
                });
                surface.send_configure();
            } else {
                surface.with_pending_state(|s| {
                    s.fullscreen_output = target_output;
                });
                self.set_window_fullscreen(idx, true);
            }
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        {
            if !self.windows[idx].is_fullscreen {
                let size = self.windows[idx].canvas_size;
                surface.with_pending_state(|s| {
                    s.states.unset(xdg_toplevel::State::Fullscreen);
                    s.fullscreen_output = None;
                    s.size = Some(size.into());
                });
                surface.send_configure();
            } else {
                surface.with_pending_state(|s| {
                    s.fullscreen_output = None;
                });
                self.set_window_fullscreen(idx, false);
            }
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let output_size = self.output_size;
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        {
            let cur_pos = self.windows[idx].canvas_pos;
            let cur_size = self.windows[idx].canvas_size;
            self.windows[idx].saved_canvas_pos = cur_pos;
            self.windows[idx].saved_canvas_size = cur_size;
            self.windows[idx].canvas_pos = (self.camera_offset.0, self.camera_offset.1);
            self.windows[idx].canvas_size = output_size;
            surface.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Maximized);
                s.size = Some(output_size.into());
            });
            surface.send_configure();
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        {
            let saved_pos = self.windows[idx].saved_canvas_pos;
            let saved_size = self.windows[idx].saved_canvas_size;
            if saved_size.0 > 0 && saved_size.1 > 0 {
                self.windows[idx].canvas_pos = saved_pos;
                self.windows[idx].canvas_size = saved_size;
            }
            let size = self.windows[idx].canvas_size;
            surface.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Maximized);
                s.size = Some(size.into());
            });
            surface.send_configure();
        }
    }
}

impl SelectionHandler for HorizonState {
    type SelectionUserData = ();
}

impl DataDeviceHandler for HorizonState {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for HorizonState {}

impl ServerDndGrabHandler for HorizonState {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}

impl SeatHandler for HorizonState {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client.clone());
        set_primary_focus(dh, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {}
}

impl PrimarySelectionHandler for HorizonState {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl DataControlHandler for HorizonState {
    fn data_control_state(&self) -> &DataControlState {
        &self.data_control_state
    }
}

impl DmabufHandler for HorizonState {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, _dmabuf: Dmabuf, notifier: ImportNotifier) {
        let _ = notifier.successful::<HorizonState>();
    }
}

impl WlrLayerShellHandler for HorizonState {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: LayerSurface,
        output: Option<WlOutput>,
        layer: Layer,
        namespace: String,
    ) {
        let out = output
            .as_ref()
            .and_then(|o| self.space.outputs().find(|so| so.owns(o)).cloned())
            .or_else(|| self.space.outputs().next().cloned());

        if let Some(out) = out {
            out.enter(surface.wl_surface());
            let mut map = layer_map_for_output(&out);
            let desktop_layer = DesktopLayerSurface::new(surface.clone(), namespace);
            let _ = map.map_layer(&desktop_layer);
        }

        surface.send_configure();
        self.layer_surfaces.push(surface.clone());

        if matches!(layer, Layer::Top | Layer::Overlay) {
            if let Some(keyboard) = self.seat.get_keyboard() {
                keyboard.set_focus(
                    self,
                    Some(surface.wl_surface().clone()),
                    SERIAL_COUNTER.next_serial(),
                );
            }
        }
    }

    fn layer_destroyed(&mut self, surface: LayerSurface) {
        self.layer_surfaces.retain(|s| s != &surface);
        for out in self.space.outputs().cloned().collect::<Vec<_>>() {
            let mut map = layer_map_for_output(&out);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        let active = self.active_window_idx;
        self.focus_window_idx(active);
    }
}

impl XdgDecorationHandler for HorizonState {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        let mode = if self.config.prefer_no_csd {
            DecorationMode::ServerSide
        } else {
            DecorationMode::ClientSide
        };
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        toplevel.send_configure();
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecorationMode) {
        let chosen = if self.config.prefer_no_csd {
            DecorationMode::ServerSide
        } else {
            mode
        };
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(chosen);
        });
        toplevel.send_configure();
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        let mode = if self.config.prefer_no_csd {
            DecorationMode::ServerSide
        } else {
            DecorationMode::ClientSide
        };
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(mode);
        });
        toplevel.send_configure();
    }
}

impl XWaylandShellHandler for HorizonState {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    fn surface_associated(&mut self, _xwm: XwmId, wl_surface: WlSurface, surface: X11Surface) {
        for output in self.space.outputs() {
            output.enter(&wl_surface);
        }
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.x11_surface() == Some(&surface))
        {
            if self.active_window_idx == Some(idx) && !surface.is_override_redirect() {
                let _ = surface.set_activated(true);
                if let Some(keyboard) = self.seat.get_keyboard() {
                    keyboard.set_focus(self, Some(wl_surface), SERIAL_COUNTER.next_serial());
                }
            }
        }
    }
}

impl XwmHandler for HorizonState {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("X11Wm must be initialized")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Err(err) = window.set_mapped(true) {
            warn!(?err, "Failed to map X11 window");
            return;
        }

        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.x11_surface() == Some(&window))
        {
            self.focus_window_idx(Some(idx));
            return;
        }

        let geo = window.geometry();
        let size = (
            if geo.size.w > 0 { geo.size.w } else { DEFAULT_WINDOW_SIZE.0 },
            if geo.size.h > 0 { geo.size.h } else { DEFAULT_WINDOW_SIZE.1 },
        );
        let desired_pos = (self.camera_offset.0 + 40.0, self.camera_offset.1 + 40.0);
        let pos = layout::find_non_overlapping_pos(&self.windows, desired_pos, size);

        let _ = window.configure(Rectangle::new(
            (pos.0.round() as i32, pos.1.round() as i32).into(),
            size.into(),
        ));

        let desktop_win = Window::new_x11_window(window);
        let tile_index = self.windows.len();
        let mut ws = WindowState::new(desktop_win, pos, tile_index);
        ws.canvas_size = size;
        ws.current_rect.size = (size.0 as f64, size.1 as f64).into();
        self.windows.push(ws);
        self.focus_window_idx(Some(tile_index));
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if self
            .windows
            .iter()
            .any(|w| w.window.x11_surface() == Some(&window))
        {
            return;
        }
        let geo = window.geometry();
        let pos = (geo.loc.x as f64, geo.loc.y as f64);
        let size = (geo.size.w.max(1), geo.size.h.max(1));
        let desktop_win = Window::new_x11_window(window);
        let tile_index = self.windows.len();
        let mut ws = WindowState::new(desktop_win, pos, tile_index);
        ws.canvas_size = size;
        ws.user_placed = true;
        self.windows.push(ws);
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.x11_surface() == Some(&window))
        else {
            return;
        };

        self.windows.remove(idx);
        for (i, win) in self.windows.iter_mut().enumerate() {
            win.tile_index = i;
        }
        let next = self.windows.iter().rposition(|w| !w.is_closing);
        self.focus_window_idx(next);
    }

    fn destroyed_window(&mut self, xwm: XwmId, window: X11Surface) {
        self.unmapped_window(xwm, window);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let mut geo = window.geometry();
        if let Some(x) = x {
            geo.loc.x = x;
        }
        if let Some(y) = y {
            geo.loc.y = y;
        }
        if let Some(w) = w {
            geo.size.w = w as i32;
        }
        if let Some(h) = h {
            geo.size.h = h as i32;
        }
        let _ = window.configure(geo);

        if let Some(win) = self
            .windows
            .iter_mut()
            .find(|win| win.window.x11_surface() == Some(&window))
        {
            if geo.size.w > 0 && geo.size.h > 0 {
                win.canvas_size = (geo.size.w, geo.size.h);
            }
        }
    }

    fn configure_notify(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        geometry: Rectangle<i32, Logical>,
        _above: Option<X11Window>,
    ) {
        if let Some(win) = self
            .windows
            .iter_mut()
            .find(|win| win.window.x11_surface() == Some(&window))
        {
            if window.is_override_redirect() {
                win.canvas_pos = (geometry.loc.x as f64, geometry.loc.y as f64);
                win.current_rect.loc = win.canvas_pos.into();
            }
            if geometry.size.w > 0 && geometry.size.h > 0 {
                win.canvas_size = (geometry.size.w, geometry.size.h);
            }
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.x11_surface() == Some(&window))
        {
            self.set_window_fullscreen(idx, true);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.x11_surface() == Some(&window))
        {
            self.set_window_fullscreen(idx, false);
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let _ = window.set_maximized(true);
        let out_size = self.output_size;
        if let Some(win) = self
            .windows
            .iter_mut()
            .find(|w| w.window.x11_surface() == Some(&window))
        {
            win.canvas_size = out_size;
            let pos = win.canvas_pos;
            let _ = window.configure(Rectangle::new(
                (pos.0.round() as i32, pos.1.round() as i32).into(),
                out_size.into(),
            ));
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        let _ = window.set_maximized(false);
    }

    fn resize_request(
        &mut self,
        _xwm: XwmId,
        _window: X11Surface,
        _button: u32,
        _resize_edge: ResizeEdge,
    ) {
    }

    fn move_request(&mut self, _xwm: XwmId, _window: X11Surface, _button: u32) {}

    fn send_selection(
        &mut self,
        _xwm: XwmId,
        _selection: SelectionTarget,
        _mime_type: String,
        _fd: OwnedFd,
    ) {
    }
}

impl OutputHandler for HorizonState {}

impl PointerConstraintsHandler for HorizonState {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |constraint| {
                if let Some(constraint) = constraint {
                    if !constraint.is_active() {
                        constraint.activate();
                    }
                }
            });
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: smithay::utils::Point<f64, Logical>,
    ) {
        if pointer.current_focus().as_ref() != Some(surface) {
            return;
        }
        let mut active_locked = false;
        with_pointer_constraint(surface, pointer, |constraint| {
            if let Some(constraint) = constraint {
                if constraint.is_active() {
                    if let smithay::wayland::pointer_constraints::PointerConstraint::Locked(_) =
                        &*constraint
                    {
                        active_locked = true;
                    }
                }
            }
        });
        if active_locked {
            if let Some(win) = self
                .windows
                .iter()
                .find(|w| w.window.wl_surface().as_deref() == Some(surface))
            {
                let world = (win.canvas_pos.0 + location.x, win.canvas_pos.1 + location.y);
                let screen = if win.is_fullscreen {
                    (location.x, location.y)
                } else {
                    layout::world_to_screen(world, self.camera_offset, self.zoom)
                };
                self.pointer_location = (
                    screen.0.clamp(0.0, self.output_size.0.max(1) as f64),
                    screen.1.clamp(0.0, self.output_size.1.max(1) as f64),
                );
            }
        }
    }
}

impl XdgActivationHandler for HorizonState {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.xdg_activation_state
    }

    fn request_activation(
        &mut self,
        _token: XdgActivationToken,
        _token_data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        if let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.wl_surface().as_deref() == Some(&surface))
        {
            self.focus_window_idx(Some(idx));
        }
    }
}

impl XWaylandKeyboardGrabHandler for HorizonState {
    fn keyboard_focus_for_xsurface(&self, surface: &WlSurface) -> Option<Self::KeyboardFocus> {
        self.windows
            .iter()
            .any(|w| w.window.wl_surface().as_deref() == Some(surface))
            .then(|| surface.clone())
    }
}

impl IdleInhibitHandler for HorizonState {
    fn inhibit(&mut self, _surface: WlSurface) {}
    fn uninhibit(&mut self, _surface: WlSurface) {}
}

delegate_compositor!(HorizonState);
delegate_shm!(HorizonState);
delegate_xdg_shell!(HorizonState);
delegate_xdg_decoration!(HorizonState);
delegate_xwayland_shell!(HorizonState);
delegate_seat!(HorizonState);
delegate_data_device!(HorizonState);
delegate_primary_selection!(HorizonState);
delegate_data_control!(HorizonState);
delegate_dmabuf!(HorizonState);
delegate_layer_shell!(HorizonState);
delegate_output!(HorizonState);
delegate_viewporter!(HorizonState);
delegate_relative_pointer!(HorizonState);
delegate_pointer_constraints!(HorizonState);
delegate_xdg_activation!(HorizonState);
delegate_xwayland_keyboard_grab!(HorizonState);
delegate_idle_inhibit!(HorizonState);

type BuildPanelsFn = unsafe extern "C" fn(
    *const u8,
    usize,
    *const u8,
    usize,
    *const u8,
    usize,
    *mut *mut u8,
    *mut usize,
) -> bool;
type FreeBufferFn = unsafe extern "C" fn(*mut u8, usize);

/// Watches `libhorizon_shell.so` and hot-reloads shell panels without restarting the compositor.
pub struct ShellReloader {
    lib: Option<libloading::Library>,
    temp_path: Option<std::path::PathBuf>,
    last_mtime: Option<std::time::SystemTime>,
    last_check: Instant,
    generation: u64,
}

impl ShellReloader {
    pub fn new() -> Self {
        let mut reloader = Self {
            lib: None,
            temp_path: None,
            last_mtime: None,
            last_check: Instant::now() - std::time::Duration::from_secs(1),
            generation: 0,
        };
        reloader.poll_reload();
        reloader
    }

    pub fn poll_reload(&mut self) -> bool {
        if self.last_check.elapsed().as_millis() < 250 {
            return false;
        }
        self.last_check = Instant::now();

        let Some((src_path, mtime)) = Self::find_latest_so() else {
            return false;
        };
        if self.last_mtime == Some(mtime) {
            return false;
        }

        self.generation += 1;
        let tmp = std::env::temp_dir().join(format!(
            "horizon_shell_hot_{}_{}.so",
            std::process::id(),
            self.generation
        ));
        if let Err(err) = std::fs::copy(&src_path, &tmp) {
            warn!(error = %err, path = %src_path.display(), "Failed to copy horizon-shell .so for hot-reload");
            return false;
        }

        let new_lib = unsafe { libloading::Library::new(&tmp) };
        match new_lib {
            Ok(lib) => {
                // Drop old library before removing its temp file
                self.lib = None;
                if let Some(old_tmp) = self.temp_path.take() {
                    let _ = std::fs::remove_file(old_tmp);
                }
                self.lib = Some(lib);
                self.temp_path = Some(tmp);
                self.last_mtime = Some(mtime);
                info!(path = %src_path.display(), gen = self.generation, "Hot-reloaded horizon-shell");
                true
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                error!(error = %err, "Failed to load horizon-shell .so");
                false
            }
        }
    }

    pub fn build_panels(
        &self,
        mode_label: &str,
        time: &str,
        theme: &horizon_glass::M3Theme,
    ) -> Option<Vec<horizon_glass::GlassPanel>> {
        let lib = self.lib.as_ref()?;
        let theme_json = serde_json::to_vec(theme).ok()?;
        unsafe {
            let build_fn: libloading::Symbol<BuildPanelsFn> =
                lib.get(b"horizon_shell_build_panels_json\0").ok()?;
            let free_fn: libloading::Symbol<FreeBufferFn> =
                lib.get(b"horizon_shell_free_buffer\0").ok()?;

            let mut out_ptr: *mut u8 = std::ptr::null_mut();
            let mut out_len: usize = 0;
            let ok = build_fn(
                mode_label.as_ptr(),
                mode_label.len(),
                time.as_ptr(),
                time.len(),
                theme_json.as_ptr(),
                theme_json.len(),
                &mut out_ptr,
                &mut out_len,
            );
            if !ok || out_ptr.is_null() || out_len == 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(out_ptr, out_len);
            let parsed = serde_json::from_slice::<Vec<horizon_glass::GlassPanel>>(bytes).ok();
            free_fn(out_ptr, out_len);
            parsed
        }
    }

    fn find_latest_so() -> Option<(std::path::PathBuf, std::time::SystemTime)> {
        let mut candidates = vec![
            std::path::PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/target/debug/libhorizon_shell.so"
            )),
            std::path::PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/target/release/libhorizon_shell.so"
            )),
            std::path::PathBuf::from("target/debug/libhorizon_shell.so"),
            std::path::PathBuf::from("target/release/libhorizon_shell.so"),
        ];
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("libhorizon_shell.so"));
            }
        }
        let mut best: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
        for path in candidates {
            if let Ok(meta) = std::fs::metadata(&path) {
                if let Ok(mtime) = meta.modified() {
                    if best.as_ref().is_none_or(|(_, t)| mtime > *t) {
                        best = Some((path, mtime));
                    }
                }
            }
        }
        best
    }
}

impl Drop for ShellReloader {
    fn drop(&mut self) {
        self.lib = None;
        if let Some(tmp) = self.temp_path.take() {
            let _ = std::fs::remove_file(tmp);
        }
    }
}
