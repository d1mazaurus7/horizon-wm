use std::slice;

use horizon_glass::{Anchor, GlassNode, GlassPanel, M3Theme};

/// Builds the Material Design 3 floating pill `top-bar` panel.
pub fn build_top_bar(mode_label: &str, time: &str, theme: &M3Theme) -> GlassPanel {
    let bar_height = 40.0;
    let mode_pill = GlassNode::card()
        .padding_x(12.0)
        .padding_y(4.0)
        .corner_radius(14.0)
        .bg_color(theme.primary_container)
        .border_color([0, 0, 0, 0])
        .child(
            GlassNode::text(mode_label)
                .font_size(13.0)
                .color(theme.on_primary_container),
        );

    GlassPanel::new("top-bar")
        .anchor(Anchor::Top)
        .margin(12.0)
        .height(bar_height)
        .corner_radius(bar_height / 2.0)
        .bg_color(theme.surface_container)
        .border_color(theme.outline_variant)
        .border_width(1.0)
        .shadow(0.28, 14.0, [0.0, 4.0])
        .child(
            GlassNode::row()
                .padding_x(16.0)
                .padding_y(6.0)
                .gap(12.0)
                .child(mode_pill)
                .child(GlassNode::spacer())
                .child(
                    GlassNode::text(time)
                        .font_size(14.0)
                        .color(theme.on_surface),
                ),
        )
}

/// Declarative shell layout — edit this and run `cargo build -p horizon-shell` to hot-reload.
pub fn build_panels(mode_label: &str, time: &str, theme: &M3Theme) -> Vec<GlassPanel> {
    vec![build_top_bar(mode_label, time, theme)]
}

/// C-ABI entry point called by `horizon-wm` when hot-reloading `libhorizon_shell.so`.
///
/// # Safety
/// `mode_ptr`, `time_ptr`, `theme_ptr`, `out_ptr`, and `out_len` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn horizon_shell_build_panels_json(
    mode_ptr: *const u8,
    mode_len: usize,
    time_ptr: *const u8,
    time_len: usize,
    theme_ptr: *const u8,
    theme_len: usize,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    if mode_ptr.is_null() || time_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
        return false;
    }
    let mode_bytes = unsafe { slice::from_raw_parts(mode_ptr, mode_len) };
    let time_bytes = unsafe { slice::from_raw_parts(time_ptr, time_len) };
    let Ok(mode_str) = std::str::from_utf8(mode_bytes) else {
        return false;
    };
    let Ok(time_str) = std::str::from_utf8(time_bytes) else {
        return false;
    };

    let theme = if !theme_ptr.is_null() && theme_len > 0 {
        let theme_bytes = unsafe { slice::from_raw_parts(theme_ptr, theme_len) };
        serde_json::from_slice::<M3Theme>(theme_bytes).unwrap_or_else(|_| M3Theme::dark_default())
    } else {
        M3Theme::load_default()
    };

    let panels = build_panels(mode_str, time_str, &theme);
    let Ok(json) = serde_json::to_vec(&panels) else {
        return false;
    };

    let mut boxed = json.into_boxed_slice();
    let len = boxed.len();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);

    unsafe {
        *out_ptr = ptr;
        *out_len = len;
    }
    true
}

/// Frees a buffer allocated by [`horizon_shell_build_panels_json`].
///
/// # Safety
/// `ptr` and `len` must match a buffer returned by [`horizon_shell_build_panels_json`].
#[no_mangle]
pub unsafe extern "C" fn horizon_shell_free_buffer(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        let _ = unsafe { Box::from_raw(slice::from_raw_parts_mut(ptr, len)) };
    }
}
