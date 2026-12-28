use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Device, Event, InputBackend,
        InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent,
        PointerMotionEvent,
    },
    input::{
        keyboard::{xkb, keysyms, FilterResult, Keysym},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent},
    },
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel,
    utils::{Point, SERIAL_COUNTER},
    wayland::{
        pointer_constraints::{with_pointer_constraint, PointerConstraint},
        seat::WaylandFocus,
    },
};
use tracing::{debug, info};

use crate::{
    config::ParsedKeybind,
    layout::{self, Mode},
    state::HorizonState,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const KEYBOARD_PAN_STEP: f64 = 120.0;
const ZOOM_STEP: f64 = 1.1;

/// Actions triggered by compositor keybindings.
#[derive(Debug, Clone, Copy)]
enum KeyAction {
    SpawnTerminal,
    SpawnLauncher,
    CloseActiveWindow,
    ToggleFullscreen,
    PanCamera(f64, f64),
    Zoom(f64),
    ZoomReset,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    SwitchVt(i32),
    Quit,
    LauncherClose,
    LauncherConfirm,
    LauncherMove(isize),
    LauncherBackspace,
    LauncherChar(char),
    ScreenshotStart,
    ScreenshotConfirm,
    ScreenshotCancel,
    ScreenshotConsume,
}

/// Processes input events from the active backend (winit or libinput).
pub fn handle_input_event<I: InputBackend>(state: &mut HorizonState, event: InputEvent<I>) {
    match event {
        InputEvent::DeviceAdded { device } => {
            info!(device = %device.name(), "Input device added");
        }
        InputEvent::Keyboard { event } => handle_keyboard::<I>(state, event),
        InputEvent::PointerMotion { event } => handle_pointer_motion_rel::<I>(state, event),
        InputEvent::PointerMotionAbsolute { event } => handle_pointer_motion_abs::<I>(state, event),
        InputEvent::PointerButton { event } => handle_pointer_button::<I>(state, event),
        InputEvent::PointerAxis { event } => handle_pointer_axis::<I>(state, event),
        _ => {}
    }
}

fn handle_keyboard<I: InputBackend>(state: &mut HorizonState, event: I::KeyboardKeyEvent) {
    let Some(keyboard) = state.seat.get_keyboard() else {
        return;
    };

    let serial = SERIAL_COUNTER.next_serial();
    let time = Event::time_msec(&event);
    let mode = state.mode;

    let action = keyboard.input::<KeyAction, _>(
        state,
        event.key_code(),
        event.state(),
        serial,
        time,
        |state, modifiers, handle| {
            state.modifiers = *modifiers;

            if event.state() != KeyState::Pressed {
                return FilterResult::Forward;
            }

            let modified = handle.modified_sym();
            let raw = modified.raw();
            if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&raw) {
                let vt = (raw - keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
                return FilterResult::Intercept(KeyAction::SwitchVt(vt));
            }

            let keysym = handle
                .raw_latin_sym_or_raw_current_sym()
                .unwrap_or(modified);
            let super_key = state.config.super_key;
            let kb = &state.config.keybinds;

            let matches = |spec: &str| {
                ParsedKeybind::parse(spec)
                    .map(|p| p.matches(modifiers, keysym, super_key))
                    .unwrap_or(false)
            };

            if state.screenshot.active {
                return match raw {
                    keysyms::KEY_Escape => FilterResult::Intercept(KeyAction::ScreenshotCancel),
                    keysyms::KEY_space => FilterResult::Intercept(KeyAction::ScreenshotConfirm),
                    _ => FilterResult::Intercept(KeyAction::ScreenshotConsume),
                };
            }

            if matches(&kb.spawn_launcher) {
                return FilterResult::Intercept(KeyAction::SpawnLauncher);
            }

            if state.launcher.is_open {
                return match raw {
                    keysyms::KEY_Escape => FilterResult::Intercept(KeyAction::LauncherClose),
                    keysyms::KEY_Return | keysyms::KEY_KP_Enter => {
                        FilterResult::Intercept(KeyAction::LauncherConfirm)
                    }
                    keysyms::KEY_Up => FilterResult::Intercept(KeyAction::LauncherMove(-1)),
                    keysyms::KEY_Down | keysyms::KEY_Tab => {
                        FilterResult::Intercept(KeyAction::LauncherMove(1))
                    }
                    keysyms::KEY_BackSpace => {
                        FilterResult::Intercept(KeyAction::LauncherBackspace)
                    }
                    _ => {
                        if !modifiers.logo && !modifiers.ctrl && !modifiers.alt {
                            let s = xkb::keysym_to_utf8(modified);
                            if let Some(ch) = s.chars().next() {
                                if !ch.is_control() {
                                    return FilterResult::Intercept(KeyAction::LauncherChar(ch));
                                }
                            }
                        }
                        FilterResult::Intercept(KeyAction::LauncherMove(0))
                    }
                };
            }

            if matches(&kb.spawn_terminal) {
                FilterResult::Intercept(KeyAction::SpawnTerminal)
            } else if matches(&kb.close_window) {
                FilterResult::Intercept(KeyAction::CloseActiveWindow)
            } else if matches(&kb.toggle_fullscreen) {
                FilterResult::Intercept(KeyAction::ToggleFullscreen)
            } else if matches(&kb.screenshot)
                || raw == keysyms::KEY_Print
                || raw == keysyms::KEY_Sys_Req
            {
                FilterResult::Intercept(KeyAction::ScreenshotStart)
            } else if matches(&kb.quit) {
                FilterResult::Intercept(KeyAction::Quit)
            } else if matches(&kb.volume_up)
                || raw == keysyms::KEY_XF86AudioRaiseVolume
            {
                FilterResult::Intercept(KeyAction::VolumeUp)
            } else if matches(&kb.volume_down)
                || raw == keysyms::KEY_XF86AudioLowerVolume
            {
                FilterResult::Intercept(KeyAction::VolumeDown)
            } else if matches(&kb.volume_mute) || raw == keysyms::KEY_XF86AudioMute {
                FilterResult::Intercept(KeyAction::VolumeMute)
            } else if mode == Mode::Canvas && matches(&kb.zoom_in) {
                FilterResult::Intercept(KeyAction::Zoom(ZOOM_STEP))
            } else if mode == Mode::Canvas && matches(&kb.zoom_out) {
                FilterResult::Intercept(KeyAction::Zoom(1.0 / ZOOM_STEP))
            } else if mode == Mode::Canvas && matches(&kb.zoom_reset) {
                FilterResult::Intercept(KeyAction::ZoomReset)
            } else if mode == Mode::Canvas && super_key.is_pressed(modifiers) {
                if keysym == Keysym::from(keysyms::KEY_Left) {
                    FilterResult::Intercept(KeyAction::PanCamera(-KEYBOARD_PAN_STEP, 0.0))
                } else if keysym == Keysym::from(keysyms::KEY_Right) {
                    FilterResult::Intercept(KeyAction::PanCamera(KEYBOARD_PAN_STEP, 0.0))
                } else if keysym == Keysym::from(keysyms::KEY_Up) {
                    FilterResult::Intercept(KeyAction::PanCamera(0.0, -KEYBOARD_PAN_STEP))
                } else if keysym == Keysym::from(keysyms::KEY_Down) {
                    FilterResult::Intercept(KeyAction::PanCamera(0.0, KEYBOARD_PAN_STEP))
                } else {
                    FilterResult::Forward
                }
            } else {
                FilterResult::Forward
            }
        },
    );

    if let Some(action) = action {
        debug!(?action, "Executed compositor keybinding");
        match action {
            KeyAction::SpawnTerminal => state.spawn_terminal(),
            KeyAction::SpawnLauncher => state.spawn_launcher(),
            KeyAction::CloseActiveWindow => state.close_active_window(),
            KeyAction::ToggleFullscreen => state.toggle_fullscreen(),
            KeyAction::PanCamera(dx, dy) => {
                state.camera_target = None;
                state.camera_offset.0 += (dx * 0.4) / state.zoom;
                state.camera_offset.1 += (dy * 0.4) / state.zoom;
                state.camera_velocity.0 += (dx * 6.5) / state.zoom;
                state.camera_velocity.1 += (dy * 6.5) / state.zoom;
            }
            KeyAction::Zoom(factor) => {
                state.apply_zoom(factor, state.pointer_location);
            }
            KeyAction::ZoomReset => {
                state.reset_zoom(state.pointer_location);
            }
            KeyAction::VolumeUp => {
                let step = state.config.keybinds.volume_step.max(1);
                state.adjust_volume(step);
            }
            KeyAction::VolumeDown => {
                let step = state.config.keybinds.volume_step.max(1);
                state.adjust_volume(-step);
            }
            KeyAction::VolumeMute => state.toggle_mute(),
            KeyAction::SwitchVt(vt) => state.pending_vt_switch = Some(vt),
            KeyAction::Quit => state.running = false,
            KeyAction::LauncherClose => state.launcher.close(),
            KeyAction::LauncherConfirm => {
                if let Some((exec, terminal)) =
                    state.launcher.selected_app().map(|a| (a.exec.clone(), a.terminal))
                {
                    state.launch_app(&exec, terminal);
                } else {
                    state.launcher.close();
                }
            }
            KeyAction::LauncherMove(delta) => {
                if delta != 0 {
                    state.launcher.move_selection(delta);
                }
            }
            KeyAction::LauncherBackspace => state.launcher.pop_char(),
            KeyAction::LauncherChar(ch) => state.launcher.push_char(ch),
            KeyAction::ScreenshotStart => {
                if state.launcher.is_open {
                    state.launcher.close();
                }
                state.screenshot.open();
            }
            KeyAction::ScreenshotConfirm => {
                let _ = state.screenshot.confirm_capture();
            }
            KeyAction::ScreenshotCancel => state.screenshot.cancel(),
            KeyAction::ScreenshotConsume => {}
        }
    }
}

fn handle_pointer_motion_rel<I: InputBackend>(
    state: &mut HorizonState,
    event: I::PointerMotionEvent,
) {
    let dx = event.delta_x();
    let dy = event.delta_y();
    let delta_unaccel = event.delta_unaccel();
    let utime = Event::time(&event);
    let time_msec = Event::time_msec(&event);
    let max_x = state.output_size.0.max(1) as f64;
    let max_y = state.output_size.1.max(1) as f64;

    if !state.is_panning && state.dragging_window.is_none() && state.resizing_window.is_none() {
        if let Some(pointer) = state.seat.get_pointer() {
            if let Some(focused) = pointer.current_focus() {
                let mut is_locked = false;
                let mut is_confined = false;
                with_pointer_constraint(&focused, &pointer, |constraint| {
                    if let Some(c) = constraint {
                        if c.is_active() {
                            match &*c {
                                PointerConstraint::Locked(_) => is_locked = true,
                                PointerConstraint::Confined(_) => is_confined = true,
                            }
                        }
                    }
                });

                if is_locked {
                    let world_pos = layout::screen_to_world(
                        state.pointer_location,
                        state.camera_offset,
                        state.zoom,
                    );
                    pointer.relative_motion(
                        state,
                        Some((focused, world_pos.into())),
                        &RelativeMotionEvent {
                            delta: (dx, dy).into(),
                            delta_unaccel,
                            utime,
                        },
                    );
                    pointer.frame(state);
                    return;
                }

                if is_confined {
                    if let Some(win) = state
                        .windows
                        .iter()
                        .find(|w| w.window.wl_surface().as_deref() == Some(&focused))
                    {
                        let (min_s, max_s) = if win.is_fullscreen {
                            ((0.0, 0.0), (max_x, max_y))
                        } else {
                            let tl = layout::world_to_screen(
                                win.canvas_pos,
                                state.camera_offset,
                                state.zoom,
                            );
                            let br = layout::world_to_screen(
                                (
                                    win.canvas_pos.0 + win.canvas_size.0.max(1) as f64,
                                    win.canvas_pos.1 + win.canvas_size.1.max(1) as f64,
                                ),
                                state.camera_offset,
                                state.zoom,
                            );
                            (
                                (tl.0.max(0.0), tl.1.max(0.0)),
                                (br.0.min(max_x), br.1.min(max_y)),
                            )
                        };
                        state.pointer_location.0 =
                            (state.pointer_location.0 + dx).clamp(min_s.0, max_s.0.max(min_s.0));
                        state.pointer_location.1 =
                            (state.pointer_location.1 + dy).clamp(min_s.1, max_s.1.max(min_s.1));
                        on_pointer_moved(state, (dx, dy), time_msec);
                        let world_pos = layout::screen_to_world(
                            state.pointer_location,
                            state.camera_offset,
                            state.zoom,
                        );
                        pointer.relative_motion(
                            state,
                            Some((focused, world_pos.into())),
                            &RelativeMotionEvent {
                                delta: (dx, dy).into(),
                                delta_unaccel,
                                utime,
                            },
                        );
                        pointer.frame(state);
                        return;
                    }
                }
            }
        }
    }

    state.pointer_location.0 = (state.pointer_location.0 + dx).clamp(0.0, max_x);
    state.pointer_location.1 = (state.pointer_location.1 + dy).clamp(0.0, max_y);

    on_pointer_moved(state, (dx, dy), time_msec);

    if !state.is_panning && state.dragging_window.is_none() && state.resizing_window.is_none() {
        if let Some(pointer) = state.seat.get_pointer() {
            if let Some(focused) = pointer.current_focus() {
                let world_pos = layout::screen_to_world(
                    state.pointer_location,
                    state.camera_offset,
                    state.zoom,
                );
                pointer.relative_motion(
                    state,
                    Some((focused, world_pos.into())),
                    &RelativeMotionEvent {
                        delta: (dx, dy).into(),
                        delta_unaccel,
                        utime,
                    },
                );
                pointer.frame(state);
            }
        }
    }
}

fn handle_pointer_motion_abs<I: InputBackend>(
    state: &mut HorizonState,
    event: I::PointerMotionAbsoluteEvent,
) {
    let new_x = event.x();
    let new_y = event.y();
    let dx = new_x - state.pointer_location.0;
    let dy = new_y - state.pointer_location.1;
    state.pointer_location = (new_x, new_y);

    on_pointer_moved(state, (dx, dy), Event::time_msec(&event));
}

fn on_pointer_moved(state: &mut HorizonState, delta: (f64, f64), time: u32) {
    if state.screenshot.active {
        if state.screenshot.selecting {
            state.screenshot.update_drag(state.pointer_location, state.output_size);
        }
        return;
    }

    if state.is_panning && state.mode == Mode::Canvas {
        state.camera_target = None;
        let dx = -delta.0 / state.zoom;
        let dy = -delta.1 / state.zoom;
        state.camera_offset.0 += dx;
        state.camera_offset.1 += dy;
        state.record_pan_sample(dx, dy);
        return;
    }

    if let Some((idx, grab_offset)) = state.dragging_window {
        if idx < state.windows.len() {
            let world = layout::screen_to_world(state.pointer_location, state.camera_offset, state.zoom);
            let candidate = (world.0 - grab_offset.0, world.1 - grab_offset.1);
            state.windows[idx].canvas_pos = candidate;
            state.windows[idx].current_rect.loc = candidate.into();
            state.windows[idx].user_placed = true;
            return;
        }
    }

    if let Some((idx, start_world, start_size)) = state.resizing_window {
        if idx < state.windows.len() {
            let world = layout::screen_to_world(state.pointer_location, state.camera_offset, state.zoom);
            let dw = (world.0 - start_world.0).round() as i32;
            let dh = (world.1 - start_world.1).round() as i32;
            let new_w = (start_size.0 + dw).max(200);
            let new_h = (start_size.1 + dh).max(120);
            state.windows[idx].user_placed = true;
            if (new_w, new_h) != state.last_resize_size
                && state.last_resize_configure.elapsed().as_millis() >= 16
            {
                state.last_resize_size = (new_w, new_h);
                state.last_resize_configure = std::time::Instant::now();
                if let Some(toplevel) = state.windows[idx].window.toplevel() {
                    toplevel.with_pending_state(|s| {
                        s.states.set(xdg_toplevel::State::Resizing);
                        s.size = Some((new_w, new_h).into());
                    });
                    toplevel.send_configure();
                } else if let Some(x11) = state.windows[idx].window.x11_surface() {
                    let pos = state.windows[idx].canvas_pos;
                    let _ = x11.configure(smithay::utils::Rectangle::new(
                        (pos.0.round() as i32, pos.1.round() as i32).into(),
                        (new_w, new_h).into(),
                    ));
                }
            }
            return;
        }
    }

    if state.launcher.is_open {
        if let Some(hit) = state.glass_runtime.hit_test(state.pointer_location) {
            if hit.panel_id == "launcher" {
                if let Some(wid) = hit.widget_id {
                    if let Some(idx_str) = wid.strip_prefix("app:") {
                        if let Ok(vis_idx) = idx_str.parse::<usize>() {
                            state.launcher.select_visible(vis_idx);
                        }
                    }
                }
            }
        }
    }

    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let world_pos = layout::screen_to_world(state.pointer_location, state.camera_offset, state.zoom);
    let hit = state.surface_under_screen_pos(state.pointer_location);
    let mut motion_loc = world_pos;
    let under = hit.map(|(surface, origin, idx)| {
        if let Some(i) = idx {
            if state.windows[i].is_fullscreen {
                motion_loc = state.pointer_location;
            }
        }
        (surface, Point::<f64, _>::from(origin))
    });

    let serial = SERIAL_COUNTER.next_serial();
    let focused_surface = under.as_ref().map(|(s, _)| s.clone());
    pointer.motion(
        state,
        under,
        &MotionEvent {
            location: motion_loc.into(),
            serial,
            time,
        },
    );
    pointer.frame(state);

    if let Some(surf) = focused_surface {
        with_pointer_constraint(&surf, &pointer, |constraint| {
            if let Some(c) = constraint {
                if !c.is_active() {
                    c.activate();
                }
            }
        });
    }
}

fn handle_pointer_button<I: InputBackend>(
    state: &mut HorizonState,
    event: I::PointerButtonEvent,
) {
    let button = event.button_code();
    let button_state = event.state();

    if state.screenshot.active {
        if button == BTN_LEFT {
            match button_state {
                ButtonState::Pressed => {
                    state.screenshot.start_drag(state.pointer_location, state.output_size);
                }
                ButtonState::Released => state.screenshot.finish_drag(),
            }
        } else if button == BTN_RIGHT && button_state == ButtonState::Pressed {
            state.screenshot.cancel();
        }
        return;
    }

    let super_pressed = state.config.super_key.is_pressed(&state.modifiers);

    if button == BTN_LEFT {
        match button_state {
            ButtonState::Pressed if super_pressed && state.mode == Mode::Canvas => {
                if state.modifiers.shift {
                    if let Some((idx, local)) = state.window_under_screen_pos(state.pointer_location)
                    {
                        let raised = state.raise_window(idx);
                        state.focus_window_idx(Some(raised));
                        state.dragging_window = Some((raised, local));
                    }
                } else {
                    state.camera_target = None;
                    state.camera_velocity = (0.0, 0.0);
                    state.pan_samples.clear();
                    state.is_panning = true;
                }
                return;
            }
            ButtonState::Pressed if state.modifiers.shift && !super_pressed => {
                if let Some((idx, _)) = state.window_under_screen_pos(state.pointer_location) {
                    let raised = state.raise_window(idx);
                    state.focus_window_idx(Some(raised));
                    let world = layout::screen_to_world(
                        state.pointer_location,
                        state.camera_offset,
                        state.zoom,
                    );
                    let start_size = state.windows[raised].canvas_size;
                    state.last_resize_size = start_size;
                    state.last_resize_configure = std::time::Instant::now();
                    state.resizing_window = Some((raised, world, start_size));
                    return;
                }
            }
            ButtonState::Pressed => {
                if let Some(hit) = state.glass_runtime.hit_test(state.pointer_location) {
                    if hit.panel_id == "launcher" {
                        if let Some(wid) = hit.widget_id {
                            if let Some(idx_str) = wid.strip_prefix("app:") {
                                if let Ok(vis_idx) = idx_str.parse::<usize>() {
                                    if let Some((exec, terminal)) = state
                                        .launcher
                                        .visible_app(vis_idx)
                                        .map(|a| (a.exec.clone(), a.terminal))
                                    {
                                        state.launch_app(&exec, terminal);
                                    }
                                }
                            } else if wid == "back" {
                                state.launcher.close();
                            } else if wid == "clear" {
                                if state.launcher.query.is_empty() {
                                    state.launcher.close();
                                } else {
                                    state.launcher.clear_query();
                                }
                            }
                        }
                    }
                    return;
                }
                if state.launcher.is_open {
                    state.launcher.close();
                    return;
                }
                if state
                    .notifications
                    .handle_click(state.pointer_location, state.output_size)
                {
                    return;
                }
                if let Some((surf, origin, Some(idx))) =
                    state.surface_under_screen_pos(state.pointer_location)
                {
                    if let Some(pointer) = state.seat.get_pointer() {
                        if pointer.current_focus().as_ref() != Some(&surf) {
                            let motion_loc = if state.windows[idx].is_fullscreen {
                                state.pointer_location
                            } else {
                                layout::screen_to_world(
                                    state.pointer_location,
                                    state.camera_offset,
                                    state.zoom,
                                )
                            };
                            pointer.motion(
                                state,
                                Some((surf, Point::<f64, _>::from(origin))),
                                &MotionEvent {
                                    location: motion_loc.into(),
                                    serial: SERIAL_COUNTER.next_serial(),
                                    time: Event::time_msec(&event),
                                },
                            );
                            pointer.frame(state);
                        }
                    }
                    let is_or = state.windows[idx]
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect());
                    if !is_or && state.active_window_idx != Some(idx) {
                        state.focus_window_idx(Some(idx));
                    }
                }
            }
            ButtonState::Released => {
                if let Some((idx, start_world, start_size)) = state.resizing_window.take() {
                    let world = layout::screen_to_world(
                        state.pointer_location,
                        state.camera_offset,
                        state.zoom,
                    );
                    let dw = (world.0 - start_world.0).round() as i32;
                    let dh = (world.1 - start_world.1).round() as i32;
                    let final_w = (start_size.0 + dw).max(200);
                    let final_h = (start_size.1 + dh).max(120);
                    if let Some(win) = state.windows.get(idx) {
                        if let Some(toplevel) = win.window.toplevel() {
                            toplevel.with_pending_state(|s| {
                                s.states.unset(xdg_toplevel::State::Resizing);
                                s.size = Some((final_w, final_h).into());
                            });
                            toplevel.send_configure();
                        } else if let Some(x11) = win.window.x11_surface() {
                            let pos = win.canvas_pos;
                            let _ = x11.configure(smithay::utils::Rectangle::new(
                                (pos.0.round() as i32, pos.1.round() as i32).into(),
                                (final_w, final_h).into(),
                            ));
                        }
                    }
                    return;
                }
                if state.is_panning {
                    state.finish_panning();
                    return;
                }
                if let Some((idx, _)) = state.dragging_window.take() {
                    if let Some(win) = state.windows.get(idx) {
                        HorizonState::sync_x11_geometry(win);
                    }
                    return;
                }
            }
        }
    } else if button == BTN_RIGHT {
        match button_state {
            ButtonState::Pressed if super_pressed && state.mode == Mode::Canvas => {
                if let Some((idx, _)) = state.window_under_screen_pos(state.pointer_location) {
                    state.focus_camera_on_window(idx);
                }
                return;
            }
            ButtonState::Pressed => {
                if let Some((idx, _)) = state.window_under_screen_pos(state.pointer_location) {
                    state.focus_window_idx(Some(idx));
                }
            }
            ButtonState::Released if super_pressed => {
                return;
            }
            _ => {}
        }
    } else if button_state == ButtonState::Pressed {
        if let Some((idx, _)) = state.window_under_screen_pos(state.pointer_location) {
            state.focus_window_idx(Some(idx));
        }
    }

    if state.launcher.is_open {
        if let Some(hit) = state.glass_runtime.hit_test(state.pointer_location) {
            if hit.panel_id == "launcher" {
                if let Some(wid) = hit.widget_id {
                    if let Some(idx_str) = wid.strip_prefix("app:") {
                        if let Ok(vis_idx) = idx_str.parse::<usize>() {
                            state.launcher.select_visible(vis_idx);
                        }
                    }
                }
            }
        }
    }

    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let serial = SERIAL_COUNTER.next_serial();
    pointer.button(
        state,
        &ButtonEvent {
            button,
            state: button_state,
            serial,
            time: Event::time_msec(&event),
        },
    );
    pointer.frame(state);
}

fn handle_pointer_axis<I: InputBackend>(
    state: &mut HorizonState,
    event: I::PointerAxisEvent,
) {
    let source = event.source();
    let v = event.amount(Axis::Vertical).unwrap_or(0.0);
    let h = event.amount(Axis::Horizontal).unwrap_or(0.0);

    if state.launcher.is_open {
        let scroll = if v != 0.0 {
            v
        } else {
            event
                .amount_v120(Axis::Vertical)
                .map(|d| d / 120.0)
                .unwrap_or(0.0)
        };
        if scroll > 0.0 {
            state.launcher.move_selection(1);
        } else if scroll < 0.0 {
            state.launcher.move_selection(-1);
        }
        return;
    }

    if state.config.super_key.is_pressed(&state.modifiers) && state.mode == Mode::Canvas {
        let steps = if let Some(v120) = event.amount_v120(Axis::Vertical).filter(|&d| d != 0.0) {
            -v120 / 120.0
        } else if v != 0.0 {
            if source == AxisSource::Wheel && v.abs() <= 3.0 {
                -v
            } else {
                -v / 15.0
            }
        } else {
            0.0
        };
        if steps != 0.0 {
            let factor = ZOOM_STEP.powf(steps.clamp(-3.0, 3.0));
            state.apply_zoom(factor, state.pointer_location);
        }
        return;
    }

    if state.launcher.is_open {
        if let Some(hit) = state.glass_runtime.hit_test(state.pointer_location) {
            if hit.panel_id == "launcher" {
                if let Some(wid) = hit.widget_id {
                    if let Some(idx_str) = wid.strip_prefix("app:") {
                        if let Ok(vis_idx) = idx_str.parse::<usize>() {
                            state.launcher.select_visible(vis_idx);
                        }
                    }
                }
            }
        }
    }

    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };

    let mut frame = AxisFrame::new(Event::time_msec(&event)).source(source);
    if h != 0.0 {
        frame = frame.value(Axis::Horizontal, h);
    }
    if v != 0.0 {
        frame = frame.value(Axis::Vertical, v);
    }
    if let Some(v120) = event.amount_v120(Axis::Vertical) {
        frame = frame.v120(Axis::Vertical, v120 as i32);
    }
    if let Some(h120) = event.amount_v120(Axis::Horizontal) {
        frame = frame.v120(Axis::Horizontal, h120 as i32);
    }
    if source == AxisSource::Finger {
        if event.amount(Axis::Horizontal) == Some(0.0) {
            frame = frame.stop(Axis::Horizontal);
        }
        if event.amount(Axis::Vertical) == Some(0.0) {
            frame = frame.stop(Axis::Vertical);
        }
    }

    pointer.axis(state, frame);
    pointer.frame(state);
}
