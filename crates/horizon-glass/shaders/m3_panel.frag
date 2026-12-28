#version 100
precision highp float;

varying vec2 v_uv;

uniform vec2 u_panel_pos;       // Top-left of panel in screen pixels
uniform vec2 u_panel_size;      // Size of panel in screen pixels
uniform vec2 u_render_pos;      // Top-left of render quad (panel_pos - shadow_pad)
uniform vec2 u_render_size;     // Size of render quad (panel_size + 2 * shadow_pad)

uniform float u_corner_radius;
uniform vec4 u_fill_color;      // Normalized RGBA tonal fill (e.g. surface_container)
uniform vec4 u_border_color;    // Normalized RGBA border (e.g. outline_variant)
uniform float u_border_width;   // Border thickness in pixels (0.0 disables)
uniform vec3 u_shadow_color;    // Normalized RGB shadow color (e.g. shadow)
uniform float u_shadow_opacity; // Drop shadow alpha
uniform float u_shadow_radius;  // Drop shadow spread in pixels
uniform vec2 u_shadow_offset;   // Drop shadow offset in pixels

float rounded_box_sdf(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - (half_size - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 pixel_pos = u_render_pos + v_uv * u_render_size;
    vec2 panel_center = u_panel_pos + u_panel_size * 0.5;
    vec2 half_size = u_panel_size * 0.5;
    float radius = clamp(u_corner_radius, 0.0, min(half_size.x, half_size.y));

    vec2 local_p = pixel_pos - panel_center;
    float dist = rounded_box_sdf(local_p, half_size, radius);

    // Soft elevation shadow under the panel
    float shadow_alpha = 0.0;
    if (u_shadow_opacity > 0.001 && u_shadow_radius > 0.001) {
        float shadow_dist = rounded_box_sdf(local_p - u_shadow_offset, half_size, radius);
        float shadow_t = 1.0 - smoothstep(-2.0, u_shadow_radius, shadow_dist);
        shadow_alpha = shadow_t * shadow_t * u_shadow_opacity;
    }

    // Smooth anti-aliased panel mask
    float panel_mask = 1.0 - smoothstep(-0.6, 0.6, dist);

    // Solid tonal fill
    vec4 panel_col = u_fill_color;

    // Optional thin border (outline_variant)
    if (u_border_width > 0.0 && u_border_color.a > 0.001) {
        float inner_edge = dist + u_border_width;
        float border_mask = smoothstep(-0.6, 0.6, inner_edge) * panel_mask;
        vec3 blended_rgb = mix(panel_col.rgb, u_border_color.rgb, u_border_color.a);
        panel_col.rgb = mix(panel_col.rgb, blended_rgb, border_mask);
        panel_col.a = mix(panel_col.a, max(panel_col.a, u_border_color.a), border_mask);
    }

    // Premultiplied alpha output
    float out_a = mix(shadow_alpha, panel_col.a, panel_mask);
    vec3 shadow_premul = u_shadow_color * shadow_alpha;
    vec3 panel_premul = panel_col.rgb * panel_col.a;
    vec3 out_rgb = mix(shadow_premul, panel_premul, panel_mask);

    gl_FragColor = vec4(out_rgb, out_a);
}
