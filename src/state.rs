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
    blur::BackdropBlur,
    config::{ConfigWatcher, HorizonConfig},
    shell_config::{ShellConfigFile, ShellConfigWatcher},
    ipc::{IpcCommand, IpcRequest},
    launcher::LauncherState,
    layout::{self, Mode, WindowState, DEFAULT_WINDOW_SIZE},
    notifications::NotificationManager,
    render,
    screenshot::ScreenshotState,
    wallpapers::WallpaperPickerState,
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
    pub mode_anim: Option<(f64, f64)>,
    pub saved_canvas_camera: Option<((f64, f64), f64)>,
    pub windows: Vec<WindowState>,
    pub layer_surfaces: Vec<LayerSurface>,
    pub popups: PopupManager,
    pub notifications: NotificationManager,
    pub ui_runtime: horizon_ui::UiRuntime,
    pub widget_ui_runtime: horizon_ui::UiRuntime,
    pub backdrop_blur: BackdropBlur,
    pub wallpaper_blur: BackdropBlur,
    pub widget_blur: BackdropBlur,
    pub bar_blur: BackdropBlur,
    pub launcher_blur: BackdropBlur,
    pub overview_blur: BackdropBlur,
    pub window_blur: BackdropBlur,
    pub wallpaper_blur_t: f32,
    pub wallpaper_blur_factor: f32,
    pub wallpaper_blur_target: f32,
    pub shadow_shader: crate::render::ShadowShader,
    pub border_shader: crate::render::BorderShader,
    pub orbit_shader: crate::render::OrbitShader,
    pub overview: crate::overview::OverviewState,
    pub launcher: LauncherState,
    pub wallpapers: WallpaperPickerState,
    pub screenshot: ScreenshotState,
    pub ipc_socket_path: Option<std::path::PathBuf>,
    pub shell_reloader: ShellReloader,
    ui_last_mode: Option<Mode>,
    ui_last_size: (i32, i32),
    ui_last_config: Option<crate::config::UiConfig>,
    ui_last_shell_config: Option<ShellConfigFile>,
    ui_last_launcher_rev: u64,
    ui_last_wallpapers_rev: u64,
    ui_last_border_sig: (i32, i32, String, String),
    ui_last_time_check: Instant,
    ui_time_str: String,
    widget_last_size: (i32, i32),
    widget_last_shell_config: Option<ShellConfigFile>,
    widget_last_time_check: Instant,
    widget_time_str: String,
    widget_calendar_date: Option<(i32, u32, u32, String)>,
    widget_lyrics_display: crate::lyrics::LyricsDisplay,
    pub lyrics_service: crate::lyrics::LyricsService,
    pub widget_time_offset: (f64, f64),
    pub widget_time_parallax: (f64, f64),
    pub widget_calendar_offset: (f64, f64),
    pub widget_calendar_parallax: (f64, f64),
    pub widget_lyrics_offset: (f64, f64),
    pub widget_lyrics_parallax: (f64, f64),
    pub widget_text_offset: (f64, f64),
    pub widget_text_parallax: (f64, f64),
    pub widget_recorder_offset: (f64, f64),
    pub widget_recorder_parallax: (f64, f64),
    pub recorder_process: Option<std::process::Child>,
    pub recorder_paused: bool,
    pub recorder_output_path: Option<std::path::PathBuf>,
    widget_last_recorder_state: Option<(bool, bool)>,
    pub dragging_widget: Option<(String, (f64, f64), (f64, f64), (f64, f64, f64, f64))>,
    pub config: HorizonConfig,
    pub config_watcher: ConfigWatcher,
    pub shell_config: ShellConfigFile,
    pub shell_config_watcher: ShellConfigWatcher,
    pub active_window_idx: Option<usize>,
    pub camera_offset: (f64, f64),
    pub prev_camera_offset: (f64, f64),
    pub wallpaper_parallax: (f64, f64),
    pub visualizer: crate::visualizer::VisualizerManager,
    pub visualizer_shader: render::VisualizerShader,
    pub visualizer_bar_elems: Vec<smithay::backend::renderer::gles::element::PixelShaderElement>,
    pub visualizer_shadow_elems: Vec<smithay::backend::renderer::gles::element::PixelShaderElement>,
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
    pub pending_resize_size: Option<(usize, (i32, i32))>,
    pub last_resize_size: (i32, i32),
    pub resize_in_flight: bool,
    pub last_resize_configure_time: Instant,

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
        let (shell_config_watcher, shell_config) = ShellConfigWatcher::init();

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
            mode_anim: None,
            saved_canvas_camera: None,
            windows: Vec::new(),
            layer_surfaces: Vec::new(),
            popups: PopupManager::default(),
            notifications,
            ui_runtime: horizon_ui::UiRuntime::new(),
            widget_ui_runtime: horizon_ui::UiRuntime::new(),
            backdrop_blur: BackdropBlur::new(),
            wallpaper_blur: BackdropBlur::new(),
            widget_blur: BackdropBlur::new(),
            bar_blur: BackdropBlur::new(),
            launcher_blur: BackdropBlur::new(),
            overview_blur: BackdropBlur::new(),
            window_blur: BackdropBlur::new(),
            wallpaper_blur_t: 1.0,
            wallpaper_blur_factor: 1.0,
            wallpaper_blur_target: 1.0,
            shadow_shader: crate::render::ShadowShader::default(),
            border_shader: crate::render::BorderShader::default(),
            orbit_shader: crate::render::OrbitShader::default(),
            overview: crate::overview::OverviewState::default(),
            launcher: LauncherState::new(),
            wallpapers: WallpaperPickerState::new(),
            screenshot: ScreenshotState::new(),
            ipc_socket_path: None,
            shell_reloader: ShellReloader::new(),
            ui_last_mode: None,
            ui_last_size: (0, 0),
            ui_last_config: None,
            ui_last_shell_config: None,
            ui_last_launcher_rev: u64::MAX,
            ui_last_wallpapers_rev: u64::MAX,
            ui_last_border_sig: (0, 0, String::new(), String::new()),
            ui_last_time_check: Instant::now(),
            ui_time_str: String::new(),
            widget_last_size: (0, 0),
            widget_last_shell_config: None,
            widget_last_time_check: Instant::now(),
            widget_time_str: String::new(),
            widget_calendar_date: None,
            widget_lyrics_display: crate::lyrics::LyricsDisplay::default(),
            lyrics_service: crate::lyrics::LyricsService::new(),
            widget_time_offset: (0.0, 0.0),
            widget_time_parallax: (0.0, 0.0),
            widget_calendar_offset: (0.0, 0.0),
            widget_calendar_parallax: (0.0, 0.0),
            widget_lyrics_offset: (0.0, 0.0),
            widget_lyrics_parallax: (0.0, 0.0),
            widget_text_offset: (0.0, 0.0),
            widget_text_parallax: (0.0, 0.0),
            widget_recorder_offset: (0.0, 0.0),
            widget_recorder_parallax: (0.0, 0.0),
            recorder_process: None,
            recorder_paused: false,
            recorder_output_path: None,
            widget_last_recorder_state: None,
            dragging_widget: None,
            config,
            config_watcher,
            shell_config,
            shell_config_watcher,
            active_window_idx: None,
            camera_offset: (0.0, 0.0),
            prev_camera_offset: (0.0, 0.0),
            wallpaper_parallax: (0.0, 0.0),
            visualizer: crate::visualizer::VisualizerManager::new(),
            visualizer_shader: render::VisualizerShader::default(),
            visualizer_bar_elems: Vec::new(),
            visualizer_shadow_elems: Vec::new(),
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
            pending_resize_size: None,
            last_resize_size: (0, 0),
            resize_in_flight: false,
            last_resize_configure_time: Instant::now(),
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
        let wallpaper_blur_active = self.config.blur_off_when_active_enabled()
            && (self.wallpaper_blur_t - self.wallpaper_blur_target).abs() > 0.001;
        zoom_active
            || camera_active
            || windows_active
            || wallpaper_blur_active
            || self.mode_anim.is_some()
            || self.overview.is_active()
            || self.launcher.is_animating()
            || self.wallpapers.is_animating()
            || self.visualizer.is_active(&self.config.visualizer)
            || self.resizing_window.is_some()
            || self.pending_resize_size.is_some()
    }

    /// Updates the `horizon-ui` top-bar panel when mode, output size, or clock minute changes.
    pub fn sync_ui_panels(&mut self) {
        let mut time_changed = false;
        if self.ui_time_str.is_empty() || self.ui_last_time_check.elapsed().as_secs() >= 5 {
            self.ui_last_time_check = Instant::now();
            if let Ok(out) = Command::new("date").arg("+%H:%M").output() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() && s != self.ui_time_str {
                    self.ui_time_str = s;
                    time_changed = true;
                }
            }
            if self.ui_time_str.is_empty() {
                self.ui_time_str = "--:--".to_string();
                time_changed = true;
            }
        }

        let reloaded = self.shell_reloader.poll_reload();
        let theme_changed = self.ui_runtime.poll_theme_reload();
        let mode_changed = self.ui_last_mode != Some(self.mode);
        let size_changed = self.ui_last_size != self.output_size;
        let config_changed = self.ui_last_config.as_ref() != Some(&self.config.ui);
        let shell_config_changed = self.ui_last_shell_config.as_ref() != Some(&self.shell_config);
        let launcher_rev = self.launcher.revision();
        let launcher_changed = self.ui_last_launcher_rev != launcher_rev;
        let wallpapers_rev = self.wallpapers.revision();
        let wallpapers_changed = self.ui_last_wallpapers_rev != wallpapers_rev;
        let border_sig = (
            self.config.border.width,
            self.config.corner_radius,
            self.config.border.active_color.clone(),
            self.config.border.inactive_color.clone(),
        );
        let border_changed = self.ui_last_border_sig != border_sig;

        if reloaded
            || theme_changed
            || mode_changed
            || size_changed
            || time_changed
            || config_changed
            || shell_config_changed
            || launcher_changed
            || wallpapers_changed
            || (self.wallpapers.is_open && border_changed)
        {
            self.ui_last_mode = Some(self.mode);
            self.ui_last_size = self.output_size;
            self.ui_last_config = Some(self.config.ui.clone());
            self.ui_last_shell_config = Some(self.shell_config.clone());
            self.ui_last_launcher_rev = launcher_rev;
            self.ui_last_wallpapers_rev = wallpapers_rev;
            self.ui_last_border_sig = border_sig;

            if !self.config.ui.enabled
                && !self.launcher.is_visible()
                && !self.wallpapers.is_visible()
            {
                self.ui_runtime.set_panels(Vec::new(), self.output_size);
                return;
            }

            let theme = self.ui_runtime.theme().clone();
            let mode_label = match self.mode {
                Mode::Tiling => "Tiling",
                Mode::Canvas => "Canvas",
            };
            let mut panels = if self.config.ui.enabled {
                self.shell_reloader
                    .build_panels(mode_label, &self.ui_time_str, &theme)
                    .unwrap_or_else(|| {
                        let bar_height = 40.0;
                        let mode_pill = horizon_ui::UiNode::card()
                            .padding_x(12.0)
                            .padding_y(4.0)
                            .corner_radius(14.0)
                            .bg_color(theme.primary_container)
                            .border_color([0, 0, 0, 0])
                            .child(
                                horizon_ui::UiNode::text(mode_label)
                                    .font_size(13.0)
                                    .color(theme.on_primary_container),
                            );
                        vec![horizon_ui::UiPanel::new("top-bar")
                            .anchor(horizon_ui::Anchor::Top)
                            .margin(12.0)
                            .height(bar_height)
                            .corner_radius(bar_height / 2.0)
                            .bg_color(theme.surface_container)
                            .border_color(theme.outline_variant)
                            .border_width(1.0)
                            .shadow(0.28, 14.0, [0.0, 4.0])
                            .child(
                                horizon_ui::UiNode::row()
                                    .padding_x(16.0)
                                    .padding_y(6.0)
                                    .gap(12.0)
                                    .child(mode_pill)
                                    .child(horizon_ui::UiNode::spacer())
                                    .child(
                                        horizon_ui::UiNode::text(&self.ui_time_str)
                                            .font_size(14.0)
                                            .color(theme.on_surface),
                                    ),
                            )]
                    })
            } else {
                Vec::new()
            };

            if self.launcher.is_visible() {
                let launcher_style = self.shell_config.resolve_launcher();
                panels.push(self.launcher.build_panel(&theme, &launcher_style));
            }
            if self.wallpapers.is_visible() {
                let wallpapers_style = self.shell_config.resolve_wallpapers();
                panels.push(self.wallpapers.build_panel(
                    &self.shell_reloader,
                    &theme,
                    &self.config,
                    &wallpapers_style,
                    self.output_size,
                ));
            }

            let cfg = &self.config.ui;
            let bar_style = self.shell_config.resolve_bar();
            for panel in &mut panels {
                if panel.id == "launcher" || panel.id == "wallpaper-wheel" {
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
                if panel.id == "top-bar" {
                    panel.corner_radius = bar_style.corner_radius.max(0.0);
                    let mut bg = panel.bg_color.unwrap_or(theme.surface_container);
                    bg[3] = ((bg[3] as f32 / 255.0) * bar_style.opacity * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    panel.bg_color = Some(bg);
                    let mut border = panel.border_color.unwrap_or(theme.outline_variant);
                    border[3] = ((border[3] as f32 / 255.0) * bar_style.opacity * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    panel.border_color = Some(border);
                    panel.shadow_opacity *= bar_style.opacity;
                }
            }

            self.ui_runtime.set_panels(panels, self.output_size);
        }

        self.poll_recorder_process();
        self.sync_widget_panels(reloaded);
    }

    fn resolve_widget_colors(
        color_cfg: &str,
        bg_cfg: &str,
        opacity: f32,
        theme: &horizon_ui::M3Theme,
    ) -> ([u8; 4], [u8; 4], [u8; 4]) {
        let text_color = if color_cfg.trim().eq_ignore_ascii_case("matugen") {
            theme.on_surface
        } else {
            crate::config::parse_hex_color(color_cfg, theme.on_surface)
        };
        let mut bg_color = if bg_cfg.trim().eq_ignore_ascii_case("matugen") {
            theme.surface_container
        } else {
            crate::config::parse_hex_color(bg_cfg, theme.surface_container)
        };
        bg_color[3] = ((bg_color[3] as f32 / 255.0) * opacity * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let mut border_color = theme.outline_variant;
        border_color[3] = ((border_color[3] as f32 / 255.0) * opacity.max(0.25) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        (text_color, bg_color, border_color)
    }

    fn query_current_calendar_date() -> (i32, u32, u32, String) {
        if let Ok(out) = Command::new("date").arg("+%Y|%m|%d|%B %Y").output() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let mut parts = s.splitn(4, '|');
            if let (Some(y), Some(m), Some(d), Some(label)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            {
                if let (Ok(year), Ok(month), Ok(day)) =
                    (y.parse::<i32>(), m.parse::<u32>(), d.parse::<u32>())
                {
                    if (1..=12).contains(&month) && (1..=31).contains(&day) && !label.is_empty() {
                        return (year, month, day, label.to_string());
                    }
                }
            }
        }
        (2026, 1, 1, "January 2026".to_string())
    }

    fn sync_widget_panels(&mut self, shell_reloaded: bool) {
        let time_cfg = self.shell_config.widget.resolve_time();
        let cal_cfg = self.shell_config.widget.resolve_calendar();
        let lyrics_cfg = self.shell_config.widget.resolve_lyrics();
        let text_cfg = self.shell_config.widget.resolve_text();
        let rec_cfg = self.shell_config.widget.resolve_recorder();
        let format_changed = self
            .widget_last_shell_config
            .as_ref()
            .is_none_or(|prev| prev.widget.time.format != self.shell_config.widget.time.format);
        let poll_secs = if time_cfg.format.contains("%S") { 1 } else { 5 };
        let mut time_changed = false;
        let mut calendar_changed = false;
        if self.widget_time_str.is_empty()
            || self.widget_calendar_date.is_none()
            || format_changed
            || self.widget_last_time_check.elapsed().as_secs() >= poll_secs
        {
            self.widget_last_time_check = Instant::now();
            let arg = format!("+{}", time_cfg.format);
            if let Ok(out) = Command::new("date").arg(&arg).output() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() && s != self.widget_time_str {
                    self.widget_time_str = s;
                    time_changed = true;
                }
            }
            if self.widget_time_str.is_empty() {
                self.widget_time_str = "--:--".to_string();
                time_changed = true;
            }

            let new_cal = Self::query_current_calendar_date();
            if self.widget_calendar_date.as_ref() != Some(&new_cal) {
                self.widget_calendar_date = Some(new_cal);
                calendar_changed = true;
            }
        }

        let current_lyrics = if lyrics_cfg.enabled {
            self.lyrics_service.current_display()
        } else {
            crate::lyrics::LyricsDisplay::default()
        };
        let lyrics_changed = current_lyrics != self.widget_lyrics_display;
        if lyrics_changed {
            self.widget_lyrics_display = current_lyrics;
        }

        let theme_changed = self.widget_ui_runtime.poll_theme_reload();
        let size_changed = self.widget_last_size != self.output_size;
        let shell_config_changed = self.widget_last_shell_config.as_ref() != Some(&self.shell_config);
        let recorder_state = (self.recorder_process.is_some(), self.recorder_paused);
        let recorder_changed = self.widget_last_recorder_state != Some(recorder_state);

        if !(shell_reloaded
            || theme_changed
            || size_changed
            || time_changed
            || calendar_changed
            || lyrics_changed
            || recorder_changed
            || shell_config_changed)
        {
            return;
        }

        self.widget_last_size = self.output_size;
        self.widget_last_recorder_state = Some(recorder_state);
        if let Some(prev) = self.widget_last_shell_config.as_ref() {
            let prev_t = prev.widget.resolve_time();
            if prev_t.center_in != time_cfg.center_in || prev_t.offset != time_cfg.offset {
                self.widget_time_offset = (0.0, 0.0);
            }
            let prev_c = prev.widget.resolve_calendar();
            if prev_c.center_in != cal_cfg.center_in || prev_c.offset != cal_cfg.offset {
                self.widget_calendar_offset = (0.0, 0.0);
            }
            let prev_l = prev.widget.resolve_lyrics();
            if prev_l.center_in != lyrics_cfg.center_in || prev_l.offset != lyrics_cfg.offset {
                self.widget_lyrics_offset = (0.0, 0.0);
            }
            let prev_tx = prev.widget.resolve_text();
            if prev_tx.center_in != text_cfg.center_in || prev_tx.offset != text_cfg.offset {
                self.widget_text_offset = (0.0, 0.0);
            }
            let prev_rec = prev.widget.resolve_recorder();
            if prev_rec.center_in != rec_cfg.center_in || prev_rec.offset != rec_cfg.offset {
                self.widget_recorder_offset = (0.0, 0.0);
            }
        }
        self.widget_last_shell_config = Some(self.shell_config.clone());

        if !time_cfg.enabled
            && !cal_cfg.enabled
            && !lyrics_cfg.enabled
            && !text_cfg.enabled
            && !rec_cfg.enabled
        {
            self.widget_ui_runtime.set_panels(Vec::new(), self.output_size);
            return;
        }

        let theme = self.widget_ui_runtime.theme().clone();
        let (text_color, bg_color, border_color) = Self::resolve_widget_colors(
            &time_cfg.color,
            &time_cfg.bg_color,
            time_cfg.opacity,
            &theme,
        );
        let (cal_text_color, cal_bg_color, cal_border_color) = Self::resolve_widget_colors(
            &cal_cfg.color,
            &cal_cfg.bg_color,
            cal_cfg.opacity,
            &theme,
        );
        let (lyrics_text_color, lyrics_bg_color, lyrics_border_color) = Self::resolve_widget_colors(
            &lyrics_cfg.color,
            &lyrics_cfg.bg_color,
            lyrics_cfg.opacity,
            &theme,
        );
        let (tx_text_color, tx_bg_color, tx_border_color) = Self::resolve_widget_colors(
            &text_cfg.color,
            &text_cfg.bg_color,
            text_cfg.opacity,
            &theme,
        );
        let (rec_text_color, rec_bg_color, rec_border_color) = Self::resolve_widget_colors(
            &rec_cfg.color,
            &rec_cfg.bg_color,
            rec_cfg.opacity,
            &theme,
        );
        let lyrics_muted_color = [
            lyrics_text_color[0],
            lyrics_text_color[1],
            lyrics_text_color[2],
            ((lyrics_text_color[3] as f32) * 0.42).round().clamp(0.0, 255.0) as u8,
        ];
        let cal_muted_color = [
            cal_text_color[0],
            cal_text_color[1],
            cal_text_color[2],
            ((cal_text_color[3] as f32) * 0.6).round().clamp(0.0, 255.0) as u8,
        ];
        let (cal_year, cal_month, cal_day, cal_label) = self
            .widget_calendar_date
            .clone()
            .unwrap_or_else(|| (2026, 1, 1, "January 2026".to_string()));

        let spec_json = serde_json::json!({
            "time": {
                "enabled": time_cfg.enabled,
                "time_text": self.widget_time_str,
                "width": time_cfg.width,
                "height": time_cfg.height,
                "font_size": time_cfg.font_size,
                "text_color": text_color,
                "background": time_cfg.background,
                "bg_color": bg_color,
                "border_color": border_color,
                "border_width": time_cfg.border_width,
                "corner_radius": time_cfg.corner_radius,
                "shadow": time_cfg.shadow,
                "center_in": time_cfg.center_in,
                "margin": time_cfg.margin,
            },
            "calendar": {
                "enabled": cal_cfg.enabled,
                "year": cal_year,
                "month": cal_month,
                "day": cal_day,
                "month_label": cal_label,
                "width": cal_cfg.width,
                "height": cal_cfg.height,
                "font_size": cal_cfg.font_size,
                "text_color": cal_text_color,
                "muted_color": cal_muted_color,
                "accent_color": theme.primary,
                "accent_text_color": theme.on_primary,
                "background": cal_cfg.background,
                "bg_color": cal_bg_color,
                "border_color": cal_border_color,
                "border_width": cal_cfg.border_width,
                "corner_radius": cal_cfg.corner_radius,
                "shadow": cal_cfg.shadow,
                "center_in": cal_cfg.center_in,
                "margin": cal_cfg.margin,
            },
            "lyrics": {
                "enabled": lyrics_cfg.enabled,
                "playing": self.widget_lyrics_display.playing,
                "words": self.widget_lyrics_display.words,
                "active_word_idx": self.widget_lyrics_display.active_word_idx,
                "active_word_progress": self.widget_lyrics_display.active_word_progress,
                "width": lyrics_cfg.width,
                "height": lyrics_cfg.height,
                "font_size": lyrics_cfg.font_size,
                "text_color": lyrics_text_color,
                "muted_color": lyrics_muted_color,
                "background": lyrics_cfg.background,
                "bg_color": lyrics_bg_color,
                "border_color": lyrics_border_color,
                "border_width": lyrics_cfg.border_width,
                "corner_radius": lyrics_cfg.corner_radius,
                "shadow": lyrics_cfg.shadow,
                "center_in": lyrics_cfg.center_in,
                "margin": lyrics_cfg.margin,
            },
            "text": {
                "enabled": text_cfg.enabled,
                "text": text_cfg.text,
                "width": text_cfg.width,
                "height": text_cfg.height,
                "font_size": text_cfg.font_size,
                "text_color": tx_text_color,
                "background": text_cfg.background,
                "bg_color": tx_bg_color,
                "border_color": tx_border_color,
                "border_width": text_cfg.border_width,
                "corner_radius": text_cfg.corner_radius,
                "shadow": text_cfg.shadow,
                "center_in": text_cfg.center_in,
                "margin": text_cfg.margin,
            },
            "recorder": {
                "enabled": rec_cfg.enabled,
                "recording": recorder_state.0,
                "paused": recorder_state.1,
                "width": rec_cfg.width,
                "height": rec_cfg.height,
                "text_color": rec_text_color,
                "accent_color": theme.primary,
                "stop_color": theme.error,
                "background": rec_cfg.background,
                "bg_color": rec_bg_color,
                "border_color": rec_border_color,
                "border_width": rec_cfg.border_width,
                "corner_radius": rec_cfg.corner_radius,
                "shadow": rec_cfg.shadow,
                "center_in": rec_cfg.center_in,
                "margin": rec_cfg.margin,
            },
            "theme": theme,
        });

        let panels = serde_json::to_vec(&spec_json)
            .ok()
            .and_then(|bytes| self.shell_reloader.build_widgets(&bytes))
            .unwrap_or_else(|| {
                let anchor = match time_cfg.center_in {
                    crate::shell_config::WidgetAnchor::Center => horizon_ui::Anchor::Center,
                    crate::shell_config::WidgetAnchor::Right => horizon_ui::Anchor::Right,
                    crate::shell_config::WidgetAnchor::Left => horizon_ui::Anchor::Left,
                    crate::shell_config::WidgetAnchor::Bottom => horizon_ui::Anchor::Bottom,
                    crate::shell_config::WidgetAnchor::Top => horizon_ui::Anchor::Top,
                    crate::shell_config::WidgetAnchor::TopLeft => horizon_ui::Anchor::TopLeft,
                    crate::shell_config::WidgetAnchor::TopRight => horizon_ui::Anchor::TopRight,
                    crate::shell_config::WidgetAnchor::BottomLeft => horizon_ui::Anchor::BottomLeft,
                    crate::shell_config::WidgetAnchor::BottomRight => horizon_ui::Anchor::BottomRight,
                };
                let mut panel = horizon_ui::UiPanel::new("widget-time")
                    .anchor(anchor)
                    .margin(time_cfg.margin)
                    .width(time_cfg.width)
                    .height(time_cfg.height)
                    .child(
                        horizon_ui::UiNode::column()
                            .child(horizon_ui::UiNode::spacer())
                            .child(
                                horizon_ui::UiNode::row()
                                    .child(horizon_ui::UiNode::spacer())
                                    .child(
                                        horizon_ui::UiNode::text(&self.widget_time_str)
                                            .font_size(time_cfg.font_size)
                                            .color(text_color),
                                    )
                                    .child(horizon_ui::UiNode::spacer()),
                            )
                            .child(horizon_ui::UiNode::spacer()),
                    );
                if time_cfg.background {
                    panel = panel
                        .corner_radius(time_cfg.corner_radius)
                        .bg_color(bg_color)
                        .border_color(border_color)
                        .border_width(time_cfg.border_width);
                    if time_cfg.shadow {
                        panel = panel.shadow(0.28, 14.0, [0.0, 4.0]);
                    } else {
                        panel = panel.shadow(0.0, 0.0, [0.0, 0.0]);
                    }
                } else {
                    panel = panel
                        .corner_radius(0.0)
                        .bg_color([0, 0, 0, 0])
                        .border_color([0, 0, 0, 0])
                        .border_width(0.0)
                        .shadow(0.0, 0.0, [0.0, 0.0]);
                }
                vec![panel]
            });

        self.widget_ui_runtime.set_panels(panels, self.output_size);
    }

    pub fn widget_offset(&self, widget_id: &str) -> (f64, f64) {
        match widget_id {
            "widget-calendar" => self.widget_calendar_offset,
            "widget-lyrics" => self.widget_lyrics_offset,
            "widget-text" => self.widget_text_offset,
            "widget-recorder" => self.widget_recorder_offset,
            _ => self.widget_time_offset,
        }
    }

    pub fn set_widget_offset(&mut self, widget_id: &str, offset: (f64, f64)) {
        match widget_id {
            "widget-calendar" => self.widget_calendar_offset = offset,
            "widget-lyrics" => self.widget_lyrics_offset = offset,
            "widget-text" => self.widget_text_offset = offset,
            "widget-recorder" => self.widget_recorder_offset = offset,
            _ => self.widget_time_offset = offset,
        }
    }

    fn check_widget_hit(
        &self,
        pos: (f64, f64),
        id: &str,
        enabled: bool,
        cfg_offset: [f32; 2],
        user_offset: (f64, f64),
        parallax: (f64, f64),
    ) -> Option<(String, (f64, f64, f64, f64))> {
        if !enabled {
            return None;
        }
        let rect = self.widget_ui_runtime.panel_rect(id)?;
        let base_x = rect.x as f64 + cfg_offset[0] as f64 + parallax.0;
        let base_y = rect.y as f64 + cfg_offset[1] as f64 + parallax.1;
        let x = base_x + user_offset.0;
        let y = base_y + user_offset.1;
        let w = rect.w as f64;
        let h = rect.h as f64;
        if pos.0 >= x && pos.0 <= x + w && pos.1 >= y && pos.1 <= y + h {
            Some((id.to_string(), (base_x, base_y, w, h)))
        } else {
            None
        }
    }

    /// Returns `(widget_id, (base_x, base_y, w, h))` if `pos` is over a visible desktop widget.
    pub fn widget_under_screen_pos(&self, pos: (f64, f64)) -> Option<(String, (f64, f64, f64, f64))> {
        let rec_cfg = self.shell_config.widget.resolve_recorder();
        if let Some(hit) = self.check_widget_hit(
            pos,
            "widget-recorder",
            rec_cfg.enabled,
            rec_cfg.offset,
            self.widget_recorder_offset,
            self.widget_recorder_parallax,
        ) {
            return Some(hit);
        }
        let text_cfg = self.shell_config.widget.resolve_text();
        if let Some(hit) = self.check_widget_hit(
            pos,
            "widget-text",
            text_cfg.enabled,
            text_cfg.offset,
            self.widget_text_offset,
            self.widget_text_parallax,
        ) {
            return Some(hit);
        }
        let lyrics_cfg = self.shell_config.widget.resolve_lyrics();
        if let Some(hit) = self.check_widget_hit(
            pos,
            "widget-lyrics",
            lyrics_cfg.enabled,
            lyrics_cfg.offset,
            self.widget_lyrics_offset,
            self.widget_lyrics_parallax,
        ) {
            return Some(hit);
        }
        let cal_cfg = self.shell_config.widget.resolve_calendar();
        if let Some(hit) = self.check_widget_hit(
            pos,
            "widget-calendar",
            cal_cfg.enabled,
            cal_cfg.offset,
            self.widget_calendar_offset,
            self.widget_calendar_parallax,
        ) {
            return Some(hit);
        }
        let time_cfg = self.shell_config.widget.resolve_time();
        self.check_widget_hit(
            pos,
            "widget-time",
            time_cfg.enabled,
            time_cfg.offset,
            self.widget_time_offset,
            self.widget_time_parallax,
        )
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

    fn apply_reloaded_config(&mut self, new_cfg: HorizonConfig) {
        let kb_changed = new_cfg.keyboard != self.config.keyboard;
        let ui_changed = new_cfg.ui.enabled != self.config.ui.enabled;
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
        if ui_changed && self.mode == Mode::Tiling {
            self.relayout_tiling(true);
        }
    }

    /// Updates config hot-reload, camera inertia, target centering, notifications, and window animations.
    pub fn update_frame_state(&mut self) {
        if let Some((idx, size)) = self.pending_resize_size {
            if idx >= self.windows.len() || size == self.last_resize_size {
                self.pending_resize_size = None;
            } else {
                const RESIZE_MIN_INTERVAL: std::time::Duration =
                    std::time::Duration::from_millis(8);
                const RESIZE_IN_FLIGHT_TIMEOUT: std::time::Duration =
                    std::time::Duration::from_millis(50);
                let elapsed = self.last_resize_configure_time.elapsed();
                let ready = if self.resize_in_flight {
                    elapsed >= RESIZE_IN_FLIGHT_TIMEOUT
                } else {
                    elapsed >= RESIZE_MIN_INTERVAL
                };
                if ready {
                    self.pending_resize_size = None;
                    self.last_resize_size = size;
                    self.resize_in_flight = true;
                    self.last_resize_configure_time = Instant::now();
                    if let Some(toplevel) = self.windows[idx].window.toplevel() {
                        toplevel.with_pending_state(|s| {
                            s.states.set(xdg_toplevel::State::Resizing);
                            s.size = Some(size.into());
                        });
                        toplevel.send_configure();
                    } else if let Some(x11) = self.windows[idx].window.x11_surface() {
                        let pos = self.windows[idx].canvas_pos;
                        let _ = x11.configure(Rectangle::new(
                            (pos.0.round() as i32, pos.1.round() as i32).into(),
                            size.into(),
                        ));
                    }
                }
            }
        }
        if let Some(new_cfg) = self.config_watcher.poll_reload() {
            self.apply_reloaded_config(new_cfg);
        }
        if let Some(new_shell_cfg) = self.shell_config_watcher.poll_reload() {
            self.shell_config = new_shell_cfg;
        }
        self.wallpapers.poll_thumbnails();
        self.notifications.tick();
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame_time).as_secs_f64().min(0.05);
        self.last_frame_time = now;

        let anim_enabled = self.config.animations.enabled;
        let anim_speed = self.config.animations.speed.max(0.1);
        self.launcher.tick(dt * anim_speed, anim_enabled);
        self.wallpapers.tick(dt * anim_speed, anim_enabled);
        self.overview.tick(dt, anim_enabled, anim_speed);
        if self.overview.is_active() {
            self.overview.ensure_orbit_assignments(
                &mut self.windows,
                self.active_window_idx,
                self.output_size,
            );
        }
        if self.config.blur_off_when_active_enabled() {
            let is_moving = self.is_panning
                || self.camera_target.is_some()
                || self.camera_velocity.0.abs() > 2.0
                || self.camera_velocity.1.abs() > 2.0
                || (self.zoom - self.zoom_target).abs() > 1e-4
                || self.zoom_velocity.abs() > 1e-3
                || self.dragging_window.is_some()
                || self.resizing_window.is_some()
                || self.mode_anim.is_some();
            self.wallpaper_blur_target = if is_moving { 0.0 } else { 1.0 };

            let diff = self.wallpaper_blur_target - self.wallpaper_blur_t;
            let step = (dt * 4.0 * anim_speed) as f32;
            if !anim_enabled || diff.abs() <= step {
                self.wallpaper_blur_t = self.wallpaper_blur_target;
            } else {
                self.wallpaper_blur_t = (self.wallpaper_blur_t + diff.signum() * step).clamp(0.0, 1.0);
            }
            let t = self.wallpaper_blur_t;
            self.wallpaper_blur_factor = t * t * (3.0 - 2.0 * t);
        } else {
            self.wallpaper_blur_t = 1.0;
            self.wallpaper_blur_factor = 1.0;
            self.wallpaper_blur_target = 1.0;
        }
        self.sync_ui_panels();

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

        // Mode transition morphing between Infinite Canvas and Tiling (spring physics)
        if let Some((mut progress, mut velocity)) = self.mode_anim {
            if anim_enabled {
                let omega = 13.5 * anim_speed;
                let zeta = 0.72;
                let k = omega * omega;
                let c = 2.0 * zeta * omega;
                let sub_steps = ((dt / 0.002).ceil() as usize).clamp(1, 32);
                let sub_dt = dt / sub_steps as f64;
                for _ in 0..sub_steps {
                    let accel = -k * (progress - 1.0) - c * velocity;
                    velocity += accel * sub_dt;
                    progress += velocity * sub_dt;
                }
                if (1.0 - progress).abs() < 1e-3 && velocity.abs() < 1e-3 {
                    progress = 1.0;
                    self.mode_anim = None;
                } else {
                    self.mode_anim = Some((progress, velocity));
                }
            } else {
                progress = 1.0;
                self.mode_anim = None;
            }
            let k = progress;
            for win in &mut self.windows {
                if win.is_fullscreen
                    || win
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
                {
                    continue;
                }
                let target = match self.mode {
                    Mode::Tiling => win.tiling_rect,
                    Mode::Canvas => Rectangle::new(
                        win.canvas_pos.into(),
                        (win.canvas_size.0.max(1) as f64, win.canvas_size.1.max(1) as f64).into(),
                    ),
                };
                let start = win.anim_start_rect;
                let w = (start.size.w + (target.size.w - start.size.w) * k).max(1.0);
                let h = (start.size.h + (target.size.h - start.size.h) * k).max(1.0);
                win.current_rect = Rectangle::new(
                    (
                        start.loc.x + (target.loc.x - start.loc.x) * k,
                        start.loc.y + (target.loc.y - start.loc.y) * k,
                    )
                        .into(),
                    (w, h).into(),
                );
            }
        } else {
            for win in &mut self.windows {
                if win.is_fullscreen
                    || win
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
                {
                    continue;
                }
                win.current_rect = match self.mode {
                    Mode::Tiling => win.tiling_rect,
                    Mode::Canvas => Rectangle::new(
                        win.canvas_pos.into(),
                        (win.canvas_size.0.max(1) as f64, win.canvas_size.1.max(1) as f64).into(),
                    ),
                };
            }
        }

        if !self.is_panning {
            if let Some(target) = self.camera_target {
                if anim_enabled {
                    let omega = 13.5 * anim_speed;
                    let zeta = 0.78;
                    let k = omega * omega;
                    let c = 2.0 * zeta * omega;
                    let sub_steps = ((dt / 0.002).ceil() as usize).clamp(1, 32);
                    let sub_dt = dt / sub_steps as f64;
                    for _ in 0..sub_steps {
                        let ax =
                            -k * (self.camera_offset.0 - target.0) - c * self.camera_velocity.0;
                        let ay =
                            -k * (self.camera_offset.1 - target.1) - c * self.camera_velocity.1;
                        self.camera_velocity.0 += ax * sub_dt;
                        self.camera_velocity.1 += ay * sub_dt;
                        self.camera_offset.0 += self.camera_velocity.0 * sub_dt;
                        self.camera_offset.1 += self.camera_velocity.1 * sub_dt;
                    }
                    if (target.0 - self.camera_offset.0).abs() < 0.5
                        && (target.1 - self.camera_offset.1).abs() < 0.5
                        && self.camera_velocity.0.abs() < 4.0
                        && self.camera_velocity.1.abs() < 4.0
                    {
                        self.camera_offset = target;
                        self.camera_velocity = (0.0, 0.0);
                        self.camera_target = None;
                    }
                } else {
                    self.camera_offset = target;
                    self.camera_velocity = (0.0, 0.0);
                    self.camera_target = None;
                }
            } else if !self.config.inertia.enabled {
                self.camera_velocity = (0.0, 0.0);
            } else if self.camera_velocity.0.abs() > 2.0 || self.camera_velocity.1.abs() > 2.0 {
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

        self.update_wallpaper_parallax();
    }

    fn update_wallpaper_parallax(&mut self) {
        let dx = (self.camera_offset.0 - self.prev_camera_offset.0) * self.zoom;
        let dy = (self.camera_offset.1 - self.prev_camera_offset.1) * self.zoom;
        self.prev_camera_offset = self.camera_offset;

        self.visualizer
            .update(&self.config.visualizer, dx, dy, self.output_size);

        let cfg = &self.config.effects.wallpaper_parallax;
        let scale = cfg.scale.clamp(1.0, 2.0);
        if !cfg.enabled || scale <= 1.0 {
            self.wallpaper_parallax = (0.0, 0.0);
            return;
        }

        let out_w = self.output_size.0.max(1) as f64;
        let out_h = self.output_size.1.max(1) as f64;
        let max_x = ((out_w * (scale - 1.0)) / 2.0 - 1.0).max(0.0);
        let max_y = ((out_h * (scale - 1.0)) / 2.0 - 1.0).max(0.0);

        self.wallpaper_parallax.0 =
            (self.wallpaper_parallax.0 - dx * cfg.strength).clamp(-max_x, max_x);
        self.wallpaper_parallax.1 =
            (self.wallpaper_parallax.1 - dy * cfg.strength).clamp(-max_y, max_y);

        let w_cfg = self.shell_config.widget.resolve_time();
        Self::step_widget_parallax(
            &mut self.widget_time_parallax,
            w_cfg.enabled,
            &w_cfg.parallax,
            dx,
            dy,
            out_w,
            out_h,
        );

        let cal_cfg = self.shell_config.widget.resolve_calendar();
        Self::step_widget_parallax(
            &mut self.widget_calendar_parallax,
            cal_cfg.enabled,
            &cal_cfg.parallax,
            dx,
            dy,
            out_w,
            out_h,
        );

        let lyrics_cfg = self.shell_config.widget.resolve_lyrics();
        Self::step_widget_parallax(
            &mut self.widget_lyrics_parallax,
            lyrics_cfg.enabled,
            &lyrics_cfg.parallax,
            dx,
            dy,
            out_w,
            out_h,
        );

        let text_cfg = self.shell_config.widget.resolve_text();
        Self::step_widget_parallax(
            &mut self.widget_text_parallax,
            text_cfg.enabled,
            &text_cfg.parallax,
            dx,
            dy,
            out_w,
            out_h,
        );

        let rec_cfg = self.shell_config.widget.resolve_recorder();
        Self::step_widget_parallax(
            &mut self.widget_recorder_parallax,
            rec_cfg.enabled,
            &rec_cfg.parallax,
            dx,
            dy,
            out_w,
            out_h,
        );
    }

    fn poll_recorder_process(&mut self) {
        let Some(ref mut child) = self.recorder_process else {
            return;
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    if let Some(ref path) = self.recorder_output_path {
                        info!(path = %path.display(), "Screen recording saved");
                    }
                } else {
                    let mut stderr_buf = String::new();
                    if let Some(mut err_pipe) = child.stderr.take() {
                        use std::io::Read;
                        let _ = err_pipe.read_to_string(&mut stderr_buf);
                    }
                    warn!(
                        status = %status,
                        stderr = %stderr_buf.trim(),
                        "gpu-screen-recorder exited with non-zero status"
                    );
                }
                self.recorder_process = None;
                self.recorder_paused = false;
                self.recorder_output_path = None;
            }
            Ok(None) => {}
            Err(err) => {
                warn!(error = %err, "Failed to poll gpu-screen-recorder process");
                self.recorder_process = None;
                self.recorder_paused = false;
                self.recorder_output_path = None;
            }
        }
    }

    fn recorder_output_dir(spec: &str) -> std::path::PathBuf {
        if let Some(rest) = spec.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return std::path::PathBuf::from(home).join(rest);
            }
        } else if spec == "~" {
            if let Ok(home) = std::env::var("HOME") {
                return std::path::PathBuf::from(home);
            }
        }
        std::path::PathBuf::from(spec)
    }

    fn unique_recording_path(dir: &std::path::Path) -> std::path::PathBuf {
        let stamp = Command::new("date")
            .arg("+%Y-%m-%d_%H-%M-%S")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "recording".to_string());
        let base = format!("recording-{stamp}");
        let candidate = dir.join(format!("{base}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
        for i in 1..1000 {
            let numbered = dir.join(format!("{base}-{i}.mp4"));
            if !numbered.exists() {
                return numbered;
            }
        }
        candidate
    }

    fn resolve_recorder_target(&self, configured: &str) -> String {
        let trimmed = configured.trim();
        if !trimmed.is_empty() && trimmed != "screen" && trimmed != "auto" {
            return trimmed.to_string();
        }
        if let Some(name) = self
            .space
            .outputs()
            .next()
            .map(|o| o.name())
            .filter(|n| n != "winit" && !n.is_empty())
        {
            return name;
        }
        "focused".to_string()
    }

    /// Starts screen recording via `gpu-screen-recorder`, saving to `~/Video/`.
    pub fn start_recording(&mut self) {
        if self.recorder_process.is_some() {
            return;
        }
        let rec_cfg = self.shell_config.widget.resolve_recorder();
        let dir = Self::recorder_output_dir(&rec_cfg.output_dir);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            warn!(dir = %dir.display(), error = %err, "Failed to create recording directory");
            return;
        }
        let out_path = Self::unique_recording_path(&dir);
        let target = self.resolve_recorder_target(&rec_cfg.target);
        let mut cmd = Command::new("gpu-screen-recorder");
        cmd.arg("-w")
            .arg(&target)
            .arg("-f")
            .arg(rec_cfg.fps.to_string());
        if !rec_cfg.audio.is_empty() && rec_cfg.audio != "none" {
            cmd.arg("-a").arg(&rec_cfg.audio);
        }
        cmd.arg("-o")
            .arg(&out_path)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        match cmd.spawn()
        {
            Ok(child) => {
                info!(pid = child.id(), target = %target, path = %out_path.display(), "Started gpu-screen-recorder");
                self.recorder_process = Some(child);
                self.recorder_paused = false;
                self.recorder_output_path = Some(out_path);
                self.sync_widget_panels(false);
            }
            Err(err) => {
                warn!(error = %err, "Failed to spawn gpu-screen-recorder");
            }
        }
    }

    /// Toggles pause/resume of the active `gpu-screen-recorder` process (`SIGUSR2`).
    pub fn toggle_pause_recording(&mut self) {
        let Some(ref child) = self.recorder_process else {
            return;
        };
        let pid = child.id().to_string();
        match Command::new("kill").args(["-USR2", &pid]).status() {
            Ok(status) if status.success() => {
                self.recorder_paused = !self.recorder_paused;
                info!(paused = self.recorder_paused, "Toggled gpu-screen-recorder pause");
                self.sync_widget_panels(false);
            }
            Ok(status) => {
                warn!(status = %status, "kill -USR2 gpu-screen-recorder failed");
            }
            Err(err) => {
                warn!(error = %err, "Failed to send SIGUSR2 to gpu-screen-recorder");
            }
        }
    }

    /// Stops the active `gpu-screen-recorder` process cleanly (`SIGINT`) so it finalizes the file.
    pub fn stop_recording(&mut self) {
        let Some(ref child) = self.recorder_process else {
            return;
        };
        let pid = child.id().to_string();
        match Command::new("kill").args(["-INT", &pid]).status() {
            Ok(status) if status.success() => {
                info!("Sent SIGINT to gpu-screen-recorder");
                self.recorder_paused = false;
            }
            Ok(status) => {
                warn!(status = %status, "kill -INT gpu-screen-recorder failed");
            }
            Err(err) => {
                warn!(error = %err, "Failed to send SIGINT to gpu-screen-recorder");
            }
        }
    }

    /// Handles pointer clicks on the `recorder` desktop widget buttons.
    /// Returns `true` if a button was clicked, `false` otherwise.
    pub fn handle_recorder_widget_click(&mut self, pos: (f64, f64)) -> bool {
        let rec_cfg = self.shell_config.widget.resolve_recorder();
        if !rec_cfg.enabled {
            return false;
        }
        let shift_x =
            rec_cfg.offset[0] as f64 + self.widget_recorder_offset.0 + self.widget_recorder_parallax.0;
        let shift_y =
            rec_cfg.offset[1] as f64 + self.widget_recorder_offset.1 + self.widget_recorder_parallax.1;
        let local_pos = (pos.0 - shift_x, pos.1 - shift_y);
        let Some(hit) = self.widget_ui_runtime.hit_test_panel("widget-recorder", local_pos) else {
            return false;
        };
        match hit.widget_id.as_deref() {
            Some("recorder:start") => {
                self.start_recording();
                true
            }
            Some("recorder:pause") => {
                self.toggle_pause_recording();
                true
            }
            Some("recorder:stop") => {
                self.stop_recording();
                true
            }
            _ => false,
        }
    }

    fn step_widget_parallax(
        parallax_val: &mut (f64, f64),
        enabled: bool,
        wp: &crate::config::WallpaperParallaxConfig,
        dx: f64,
        dy: f64,
        out_w: f64,
        out_h: f64,
    ) {
        let w_scale = wp.scale.clamp(1.0, 2.0);
        if !enabled || !wp.enabled || w_scale <= 1.0 {
            *parallax_val = (0.0, 0.0);
        } else {
            let max_wx = ((out_w * (w_scale - 1.0)) / 2.0 - 1.0).max(0.0);
            let max_wy = ((out_h * (w_scale - 1.0)) / 2.0 - 1.0).max(0.0);
            parallax_val.0 = (parallax_val.0 - dx * wp.strength).clamp(-max_wx, max_wx);
            parallax_val.1 = (parallax_val.1 - dy * wp.strength).clamp(-max_wy, max_wy);
        }
    }

    /// Returns top inset in logical pixels for Tiling mode (accounting for the UI top bar if enabled).
    pub fn tiling_top_inset(&self) -> f64 {
        if self.config.ui.enabled {
            52.0 + layout::CANVAS_GAP
        } else {
            layout::CANVAS_GAP
        }
    }

    fn configure_window_rect(win: &WindowState, pos: (i32, i32), size: (i32, i32)) {
        if win.is_fullscreen || win.is_closing {
            return;
        }
        if let Some(toplevel) = win.window.toplevel() {
            toplevel.with_pending_state(|s| {
                s.size = Some(size.into());
            });
            toplevel.send_configure();
        } else if let Some(x11) = win.window.x11_surface() {
            if !x11.is_override_redirect() {
                let _ = x11.configure(Rectangle::new(pos.into(), size.into()));
            }
        }
    }

    /// Recomputes Niri-style horizontal tiling rectangles and optionally configures all clients.
    pub fn relayout_tiling(&mut self, configure_clients: bool) {
        let top_inset = self.tiling_top_inset();
        layout::compute_tiling_rects(&mut self.windows, self.output_size, top_inset);
        if configure_clients {
            for win in &self.windows {
                let pos = (
                    win.tiling_rect.loc.x.round() as i32,
                    win.tiling_rect.loc.y.round() as i32,
                );
                let size = (
                    win.tiling_rect.size.w.round().max(1.0) as i32,
                    win.tiling_rect.size.h.round().max(1.0) as i32,
                );
                Self::configure_window_rect(win, pos, size);
            }
        }
        if self.mode_anim.is_none() {
            for win in &mut self.windows {
                if !win.is_fullscreen
                    && !win
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
                {
                    win.current_rect = win.tiling_rect;
                }
            }
        }
        self.scroll_tiling_camera_to_active();
    }

    /// Scrolls the Tiling mode horizontal camera so that `idx` is fully visible within the viewport.
    pub fn scroll_tiling_camera_to_window(&mut self, idx: usize) {
        if self.mode != Mode::Tiling || idx >= self.windows.len() {
            return;
        }
        let win = &self.windows[idx];
        if win.is_closing
            || win
                .window
                .x11_surface()
                .is_some_and(|x| x.is_override_redirect())
        {
            return;
        }

        let gap = layout::CANVAS_GAP;
        let out_w = self.output_size.0.max(1) as f64;
        let win_left = win.tiling_rect.loc.x;
        let win_right = win_left + win.tiling_rect.size.w;

        let cur_cam_x = self.camera_target.map(|t| t.0).unwrap_or(self.camera_offset.0);
        let mut target_x = cur_cam_x;

        if win.tiling_rect.size.w + 2.0 * gap >= out_w {
            target_x = win_left - gap;
        } else if win_left - gap < cur_cam_x {
            target_x = win_left - gap;
        } else if win_right + gap > cur_cam_x + out_w {
            target_x = win_right + gap - out_w;
        }
        target_x = target_x.max(0.0);

        if !self.config.animations.enabled {
            self.camera_velocity = (0.0, 0.0);
            self.camera_offset = (target_x, 0.0);
            self.camera_target = None;
        } else {
            self.camera_target = Some((target_x, 0.0));
        }
    }

    /// Scrolls the Tiling mode camera to the currently active window (or resets to `(0, 0)` if none).
    pub fn scroll_tiling_camera_to_active(&mut self) {
        if self.mode != Mode::Tiling {
            return;
        }
        if let Some(idx) = self.active_window_idx {
            self.scroll_tiling_camera_to_window(idx);
        } else {
            self.camera_velocity = (0.0, 0.0);
            if !self.config.animations.enabled {
                self.camera_offset = (0.0, 0.0);
                self.camera_target = None;
            } else {
                self.camera_target = Some((0.0, 0.0));
            }
        }
    }

    /// Switches focus in Tiling mode to the previous (`delta < 0`) or next (`delta > 0`) window in the strip.
    pub fn focus_tiling_neighbor(&mut self, delta: isize) {
        if self.mode != Mode::Tiling || delta == 0 {
            return;
        }
        let mut order: Vec<(usize, usize)> = self
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(idx, w)| (w.tile_index, idx))
            .collect();
        if order.is_empty() {
            return;
        }
        order.sort_by_key(|&(tile_idx, idx)| (tile_idx, idx));

        let current_pos = self
            .active_window_idx
            .and_then(|active| order.iter().position(|&(_, idx)| idx == active))
            .unwrap_or(order.len() - 1);

        let target_pos = if delta < 0 {
            current_pos.saturating_sub((-delta) as usize)
        } else {
            (current_pos + delta as usize).min(order.len() - 1)
        };

        let target_idx = order[target_pos].1;
        self.focus_window_idx(Some(target_idx));
        if let Some(active) = self.active_window_idx {
            self.scroll_tiling_camera_to_window(active);
        }
    }

    /// Switches focus in Infinite Canvas mode to the best neighbor in `dir` and smoothly centers the camera on it.
    pub fn focus_canvas_direction(&mut self, dir: crate::layout::FocusDirection) {
        if self.mode != Mode::Canvas {
            return;
        }
        let candidates: Vec<(usize, (f64, f64))> = self
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(idx, w)| {
                let cx = w.current_rect.loc.x + w.current_rect.size.w.max(1.0) / 2.0;
                let cy = w.current_rect.loc.y + w.current_rect.size.h.max(1.0) / 2.0;
                (idx, (cx, cy))
            })
            .collect();
        if candidates.is_empty() {
            return;
        }

        let current = self
            .active_window_idx
            .and_then(|active| candidates.iter().find(|&&(idx, _)| idx == active).copied());

        let target_idx = if let Some((cur_idx, cur_center)) = current {
            crate::layout::pick_canvas_neighbor(&candidates, cur_idx, cur_center, dir)
        } else {
            let view_cx =
                self.camera_offset.0 + (self.output_size.0.max(1) as f64 / 2.0) / self.zoom;
            let view_cy =
                self.camera_offset.1 + (self.output_size.1.max(1) as f64 / 2.0) / self.zoom;
            candidates
                .iter()
                .min_by(|(_, a), (_, b)| {
                    let da = (a.0 - view_cx).hypot(a.1 - view_cy);
                    let db = (b.0 - view_cx).hypot(b.1 - view_cy);
                    da.total_cmp(&db)
                })
                .map(|&(idx, _)| idx)
        };

        if let Some(idx) = target_idx {
            self.focus_camera_on_window(idx);
        }
    }

    /// Switches between `Mode::Canvas` and `Mode::Tiling` with smooth rect & camera morphing.
    pub fn set_mode(&mut self, new_mode: Mode) {
        if self.mode == new_mode {
            return;
        }

        let anim_enabled = self.config.animations.enabled;
        match new_mode {
            Mode::Tiling => {
                self.saved_canvas_camera = Some((self.camera_offset, self.zoom));
                self.is_panning = false;
                self.dragging_window = None;
                self.resizing_window = None;
                self.pending_resize_size = None;
                self.resize_in_flight = false;
                self.camera_velocity = (0.0, 0.0);
                self.zoom_anchor = (
                    self.output_size.0.max(1) as f64 / 2.0,
                    self.output_size.1.max(1) as f64 / 2.0,
                );
                self.zoom_target = 1.0;
                if !anim_enabled {
                    self.zoom = 1.0;
                    self.zoom_velocity = 0.0;
                }
            }
            Mode::Canvas => {
                self.camera_velocity = (0.0, 0.0);
                if let Some((saved_cam, saved_zoom)) = self.saved_canvas_camera.take() {
                    if !anim_enabled {
                        self.camera_offset = saved_cam;
                        self.camera_target = None;
                        self.zoom = saved_zoom;
                        self.zoom_target = saved_zoom;
                        self.zoom_velocity = 0.0;
                    } else {
                        self.camera_target = Some(saved_cam);
                        self.zoom_target = saved_zoom;
                    }
                }
            }
        }

        self.mode = new_mode;
        for win in &mut self.windows {
            win.anim_start_rect = win.current_rect;
        }
        if anim_enabled {
            self.mode_anim = Some((0.0, 0.0));
        } else {
            self.mode_anim = None;
        }

        if new_mode == Mode::Tiling {
            self.relayout_tiling(true);
        } else {
            for win in &self.windows {
                let pos = (
                    win.canvas_pos.0.round() as i32,
                    win.canvas_pos.1.round() as i32,
                );
                let size = (win.canvas_size.0.max(1), win.canvas_size.1.max(1));
                Self::configure_window_rect(win, pos, size);
            }
        }

        if !anim_enabled {
            for win in &mut self.windows {
                if win.is_fullscreen
                    || win
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
                {
                    continue;
                }
                win.current_rect = match new_mode {
                    Mode::Tiling => win.tiling_rect,
                    Mode::Canvas => Rectangle::new(
                        win.canvas_pos.into(),
                        (win.canvas_size.0.max(1) as f64, win.canvas_size.1.max(1) as f64).into(),
                    ),
                };
            }
        }
        info!(mode = ?self.mode, "Switched window management mode");
    }

    /// Toggles between `Mode::Canvas` and `Mode::Tiling`.
    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            Mode::Tiling => Mode::Canvas,
            Mode::Canvas => Mode::Tiling,
        };
        self.set_mode(next);
    }

    /// Smoothly pans the camera so that window `idx` is centered on screen.
    pub fn focus_camera_on_window(&mut self, idx: usize) {
        if idx >= self.windows.len() {
            return;
        }
        let idx = self.raise_window(idx);
        self.focus_window_idx(Some(idx));

        if self.mode == Mode::Tiling {
            if let Some(active) = self.active_window_idx {
                self.scroll_tiling_camera_to_window(active);
            }
            return;
        }

        let win = &self.windows[idx];
        let win_center_x = win.current_rect.loc.x + win.current_rect.size.w.max(1.0) / 2.0;
        let win_center_y = win.current_rect.loc.y + win.current_rect.size.h.max(1.0) / 2.0;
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
            let (restore_pos, restore_size) = if self.mode == Mode::Tiling {
                let rect = self.windows[idx].tiling_rect;
                (
                    (rect.loc.x.round() as i32, rect.loc.y.round() as i32),
                    (rect.size.w.round().max(1.0) as i32, rect.size.h.round().max(1.0) as i32),
                )
            } else {
                (
                    (saved_pos.0.round() as i32, saved_pos.1.round() as i32),
                    saved_size,
                )
            };
            if let Some(toplevel) = self.windows[idx].window.toplevel() {
                toplevel.with_pending_state(|s| {
                    s.states.unset(xdg_toplevel::State::Fullscreen);
                    s.size = Some(restore_size.into());
                });
                toplevel.send_configure();
            } else if let Some(x11) = self.windows[idx].window.x11_surface() {
                let _ = x11.set_fullscreen(false);
                let _ = x11.configure(Rectangle::new(restore_pos.into(), restore_size.into()));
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
        if self.overview.is_open {
            let (_, poses) = self.overview.compute_layout(
                &self.windows,
                self.active_window_idx,
                self.output_size,
                self.camera_offset,
                self.zoom,
            );
            for pose in poses {
                let r = pose.screen_rect;
                if screen_pos.0 >= r.loc.x
                    && screen_pos.0 < r.loc.x + r.size.w
                    && screen_pos.1 >= r.loc.y
                    && screen_pos.1 < r.loc.y + r.size.h
                {
                    return Some((
                        pose.win_idx,
                        (screen_pos.0 - r.loc.x, screen_pos.1 - r.loc.y),
                    ));
                }
            }
            return None;
        }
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

            let wx = win.current_rect.loc.x;
            let wy = win.current_rect.loc.y;
            let ww = win.current_rect.size.w.max(1.0);
            let wh = win.current_rect.size.h.max(1.0);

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
                (win.current_rect.loc.x, win.current_rect.loc.y, world)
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

    /// Spawns configured launcher or toggles the built-in UI launcher.
    pub fn spawn_launcher(&mut self) {
        self.wallpapers.close();
        let cmd = self.config.keybinds.launcher_cmd.trim().to_ascii_lowercase();
        if cmd.is_empty() || matches!(cmd.as_str(), "internal" | "ui" | "horizon-launcher") {
            self.launcher.toggle();
        } else {
            let line = self.config.keybinds.launcher_cmd.clone();
            self.spawn_shell_command(&line);
        }
    }

    /// Toggles the wallpaper wheel overlay.
    pub fn toggle_wallpapers(&mut self) {
        if self.launcher.is_open {
            self.launcher.close();
        }
        self.wallpapers.toggle(&self.config);
    }

    /// Applies the currently focused wallpaper by running `set-wallpaper <path>` and closes the wheel.
    pub fn apply_selected_wallpaper(&mut self) {
        let Some(path) = self.wallpapers.selected_path() else {
            self.wallpapers.close();
            return;
        };
        let script = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .map(|h| h.join(".local/bin/set-wallpaper"))
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "set-wallpaper".to_string());
        info!(wallpaper = %path, "Applying wallpaper");
        self.spawn_program(&script, &[path]);
        self.wallpapers.close();
    }

    /// Launches a desktop application entry and closes the UI launcher.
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
                self.wallpapers.close();
                self.launcher.toggle();
                if self.launcher.is_open {
                    "ok: launcher opened".to_string()
                } else {
                    "ok: launcher closed".to_string()
                }
            }
            IpcCommand::LauncherOpen => {
                self.wallpapers.close();
                self.launcher.open();
                "ok: launcher opened".to_string()
            }
            IpcCommand::LauncherClose => {
                self.launcher.close();
                "ok: launcher closed".to_string()
            }
            IpcCommand::WallpapersToggle => {
                self.toggle_wallpapers();
                if self.wallpapers.is_open {
                    "ok: wallpapers opened".to_string()
                } else {
                    "ok: wallpapers closed".to_string()
                }
            }
            IpcCommand::WallpapersOpen => {
                if self.launcher.is_open {
                    self.launcher.close();
                }
                self.wallpapers.open(&self.config);
                "ok: wallpapers opened".to_string()
            }
            IpcCommand::WallpapersClose => {
                self.wallpapers.close();
                "ok: wallpapers closed".to_string()
            }
            IpcCommand::ModeTiling => {
                self.set_mode(Mode::Tiling);
                "ok: mode tiling".to_string()
            }
            IpcCommand::ModeCanvas => {
                self.set_mode(Mode::Canvas);
                "ok: mode canvas".to_string()
            }
            IpcCommand::ModeToggle => {
                self.toggle_mode();
                format!("ok: mode {:?}", self.mode)
            }
            IpcCommand::OverviewToggle => {
                self.launcher.close();
                self.wallpapers.close();
                self.overview.toggle();
                if self.overview.is_open {
                    "ok: overview opened".to_string()
                } else {
                    "ok: overview closed".to_string()
                }
            }
            IpcCommand::OverviewOpen => {
                self.launcher.close();
                self.wallpapers.close();
                self.overview.open(None);
                "ok: overview opened".to_string()
            }
            IpcCommand::OverviewClose => {
                self.overview.close();
                "ok: overview closed".to_string()
            }
            IpcCommand::Overview3dToggle => {
                self.launcher.close();
                self.wallpapers.close();
                self.overview.toggle_3d();
                if self.overview.is_3d {
                    "ok: overview 3d on".to_string()
                } else {
                    "ok: overview 3d off".to_string()
                }
            }
            IpcCommand::Overview2d => {
                self.launcher.close();
                self.wallpapers.close();
                self.overview.open(Some(false));
                "ok: overview 2d".to_string()
            }
            IpcCommand::ReloadConfig => match self.config_watcher.reload_now() {
                Ok(new_cfg) => {
                    self.apply_reloaded_config(new_cfg);
                    if let Ok(new_shell_cfg) = self.shell_config_watcher.reload_now() {
                        self.shell_config = new_shell_cfg;
                    }
                    "ok: config reloaded".to_string()
                }
                Err(err) => format!("error: {err}"),
            },
            IpcCommand::Spawn(cmdline) => {
                self.spawn_shell_command(&cmdline);
                "ok: spawned".to_string()
            }
        };
        let _ = req.reply_tx.send(reply);
    }

    /// Spawns a program directly with `WAYLAND_DISPLAY` pointing to this compositor's socket.
    pub fn spawn_program(&self, prog: &str, args: &[String]) {
        info!(wayland_display = %self.socket_name, prog = %prog, args = ?args, "Spawning program");
        let mut cmd = Command::new(prog);
        cmd.args(args)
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

    /// Spawns a shell command via `sh -c` with `WAYLAND_DISPLAY` pointing to this compositor's socket.
    pub fn spawn_sh(&self, script: &str) {
        info!(wayland_display = %self.socket_name, script = %script, "Spawning shell command");
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(script)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env_remove("LD_LIBRARY_PATH");
        if let Some(ref sock) = self.ipc_socket_path {
            cmd.env("HORIZON_IPC_SOCK", sock);
        }
        match cmd.spawn() {
            Ok(child) => info!(pid = child.id(), "Spawned shell command"),
            Err(err) => error!(error = %err, script, "Failed to spawn shell command"),
        }
    }

    fn spawn_shell_command(&self, cmdline: &str) {
        let mut parts = cmdline.split_whitespace();
        let Some(prog) = parts.next() else {
            return;
        };
        let args: Vec<String> = parts.map(str::to_string).collect();
        self.spawn_program(prog, &args);
    }

    /// Restores the last wallpaper saved by `set-wallpaper` from `~/.cache/`.
    pub fn restore_wallpaper(&self) {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let home = std::path::PathBuf::from(home);
        let Some(wallpaper) = resolve_saved_wallpaper(&home) else {
            debug!("No saved wallpaper found in ~/.cache");
            return;
        };

        let local_script = home.join(".local/bin/set-wallpaper");
        let script = if local_script.is_file() {
            local_script.to_string_lossy().into_owned()
        } else {
            "set-wallpaper".to_string()
        };

        info!(wallpaper = %wallpaper, "Restoring saved wallpaper");
        self.spawn_program(&script, &[wallpaper, "none".to_string()]);
    }
    /// Computes the initial Infinite Canvas position for a new window of `size`:
    /// centered under the cursor in world coordinates, or placed next to an
    /// existing window if the cursor/window would overlap one.
    fn new_window_canvas_pos(&self, size: (i32, i32)) -> (f64, f64) {
        let cursor_world =
            layout::screen_to_world(self.pointer_location, self.camera_offset, self.zoom);
        let desired_pos = (
            cursor_world.0 - size.0.max(1) as f64 / 2.0,
            cursor_world.1 - size.1.max(1) as f64 / 2.0,
        );
        layout::find_non_overlapping_pos(&self.windows, desired_pos, size)
    }
}

fn resolve_saved_wallpaper(home: &std::path::Path) -> Option<String> {
    let cache_dir = home.join(".cache");

    // `set-wallpaper` stores the realpath of the active image or video in `current_wallpaper`.
    let state_file = cache_dir.join("current_wallpaper");
    if let Ok(contents) = std::fs::read_to_string(&state_file) {
        let trimmed = contents.trim();
        if !trimmed.is_empty() && std::path::Path::new(trimmed).is_file() {
            return Some(trimmed.to_string());
        }
    }

    for link_name in ["current_wallpaper_link", "wallpaper_link"] {
        let link_path = cache_dir.join(link_name);
        if let Ok(target) = std::fs::canonicalize(&link_path) {
            if target.is_file() {
                return Some(target.to_string_lossy().into_owned());
            }
        }
    }

    None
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
            let is_resizing_this = self
                .resizing_window
                .is_some_and(|(r_idx, _, _)| r_idx == idx);
            if is_resizing_this {
                self.resize_in_flight = false;
            }
            let geo_size = self.windows[idx].window.geometry().size;
            if geo_size.w > 0 && geo_size.h > 0 {
                let new_size = (geo_size.w, geo_size.h);
                if self.mode == Mode::Canvas && self.windows[idx].canvas_size != new_size {
                    self.windows[idx].canvas_size = new_size;
                    self.windows[idx].current_rect.size =
                        (new_size.0 as f64, new_size.1 as f64).into();
                    if !self.windows[idx].user_placed && !self.windows[idx].is_fullscreen {
                        layout::resolve_overlaps(&mut self.windows, idx);
                        for win in &self.windows {
                            Self::sync_x11_geometry(win);
                        }
                    }
                } else if self.mode == Mode::Tiling
                    && is_resizing_this
                    && self.windows[idx].tile_width != new_size.0
                {
                    self.windows[idx].tile_width = new_size.0;
                    self.relayout_tiling(false);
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
        let tiling_size = if self.mode == Mode::Tiling {
            let gap = layout::CANVAS_GAP;
            let top_inset = self.tiling_top_inset();
            let tile_w = layout::default_tiling_width(bounds.0, gap);
            let tile_h = (bounds.1 as f64 - top_inset - gap).round().max(100.0) as i32;
            Some((tile_w, tile_h))
        } else {
            None
        };
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Activated);
            state.bounds = Some(bounds.into());
            if let Some(size) = tiling_size {
                state.size = Some(size.into());
            }
            if prefer_no_csd {
                state.decoration_mode = Some(DecorationMode::ServerSide);
            }
        });
        surface.send_configure();
        for output in self.space.outputs() {
            output.enter(surface.wl_surface());
        }

        let window = Window::new_wayland_window(surface);
        let pos = self.new_window_canvas_pos(DEFAULT_WINDOW_SIZE);
        let tile_index = self.windows.len();

        self.windows.push(WindowState::new(window, pos, tile_index));
        self.focus_window_idx(Some(tile_index));
        if self.mode == Mode::Tiling {
            self.relayout_tiling(true);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let Some(idx) = self
            .windows
            .iter()
            .position(|w| w.window.toplevel() == Some(&surface))
        else {
            return;
        };

        let removed_tile_idx = self.windows[idx].tile_index;
        self.windows.remove(idx);
        for win in &mut self.windows {
            if win.tile_index > removed_tile_idx {
                win.tile_index -= 1;
            }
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
                self.pending_resize_size = None;
                self.resize_in_flight = false;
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
        if self.mode == Mode::Tiling {
            self.relayout_tiling(true);
        }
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
        let pos = self.new_window_canvas_pos(size);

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
        if self.mode == Mode::Tiling {
            self.relayout_tiling(true);
        }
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

        let removed_tile_idx = self.windows[idx].tile_index;
        self.windows.remove(idx);
        for win in &mut self.windows {
            if win.tile_index > removed_tile_idx {
                win.tile_index -= 1;
            }
        }
        let next = self.windows.iter().rposition(|w| !w.is_closing);
        self.focus_window_idx(next);
        if self.mode == Mode::Tiling {
            self.relayout_tiling(true);
        }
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
type BuildWallpaperWheelFn = unsafe extern "C" fn(*const u8, usize, *mut *mut u8, *mut usize) -> bool;
type BuildWidgetsFn = unsafe extern "C" fn(*const u8, usize, *mut *mut u8, *mut usize) -> bool;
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
        theme: &horizon_ui::M3Theme,
    ) -> Option<Vec<horizon_ui::UiPanel>> {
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
            let parsed = serde_json::from_slice::<Vec<horizon_ui::UiPanel>>(bytes).ok();
            free_fn(out_ptr, out_len);
            parsed
        }
    }

    pub fn build_widgets(&self, spec_json: &[u8]) -> Option<Vec<horizon_ui::UiPanel>> {
        let lib = self.lib.as_ref()?;
        unsafe {
            let build_fn: libloading::Symbol<BuildWidgetsFn> =
                lib.get(b"horizon_shell_build_widgets_json\0").ok()?;
            let free_fn: libloading::Symbol<FreeBufferFn> =
                lib.get(b"horizon_shell_free_buffer\0").ok()?;

            let mut out_ptr: *mut u8 = std::ptr::null_mut();
            let mut out_len: usize = 0;
            let ok = build_fn(
                spec_json.as_ptr(),
                spec_json.len(),
                &mut out_ptr,
                &mut out_len,
            );
            if !ok || out_ptr.is_null() || out_len == 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(out_ptr, out_len);
            let parsed = serde_json::from_slice::<Vec<horizon_ui::UiPanel>>(bytes).ok();
            free_fn(out_ptr, out_len);
            parsed
        }
    }

    pub fn build_wallpaper_wheel(&self, spec_json: &[u8]) -> Option<horizon_ui::UiPanel> {
        let lib = self.lib.as_ref()?;
        unsafe {
            let build_fn: libloading::Symbol<BuildWallpaperWheelFn> =
                lib.get(b"horizon_shell_build_wallpaper_wheel_json\0").ok()?;
            let free_fn: libloading::Symbol<FreeBufferFn> =
                lib.get(b"horizon_shell_free_buffer\0").ok()?;

            let mut out_ptr: *mut u8 = std::ptr::null_mut();
            let mut out_len: usize = 0;
            let ok = build_fn(
                spec_json.as_ptr(),
                spec_json.len(),
                &mut out_ptr,
                &mut out_len,
            );
            if !ok || out_ptr.is_null() || out_len == 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(out_ptr, out_len);
            let parsed = serde_json::from_slice::<horizon_ui::UiPanel>(bytes).ok();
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
