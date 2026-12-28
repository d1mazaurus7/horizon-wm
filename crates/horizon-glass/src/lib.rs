pub mod input;
pub mod layout;
pub mod node;
pub mod renderer;
pub mod theme;

pub use input::{hit_test, HitResult};
pub use layout::{compute_panel_layout, PanelLayout, Rect};
pub use node::{Anchor, GlassNode, GlassPanel};
pub use renderer::{GlassRenderer, RenderedGlassPanel};
pub use theme::M3Theme;

use std::time::{Instant, SystemTime};

use smithay::backend::renderer::gles::GlesRenderer;

/// Runtime coordinator for Material Design 3 panels, `matugen` theming, layout, hit-testing, and GLES rendering.
pub struct GlassRuntime {
    panels: Vec<GlassPanel>,
    layouts: Vec<(String, PanelLayout)>,
    renderer: GlassRenderer,
    theme: M3Theme,
    theme_last_check: Instant,
    theme_mtime: Option<SystemTime>,
}

impl Default for GlassRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassRuntime {
    pub fn new() -> Self {
        let theme = M3Theme::load_default();
        let theme_mtime = M3Theme::default_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        Self {
            panels: Vec::new(),
            layouts: Vec::new(),
            renderer: GlassRenderer::new(),
            theme,
            theme_last_check: Instant::now(),
            theme_mtime,
        }
    }

    /// Returns the active Material Design 3 theme.
    pub fn theme(&self) -> &M3Theme {
        &self.theme
    }

    /// Replaces the active Material Design 3 theme.
    pub fn set_theme(&mut self, theme: M3Theme) {
        self.theme = theme;
    }

    /// Reloads `~/.config/horizon/colors.json` immediately, returning `true` if the theme changed.
    pub fn reload_theme(&mut self) -> bool {
        let next = M3Theme::load_default();
        self.theme_mtime = M3Theme::default_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        if next != self.theme {
            self.theme = next;
            true
        } else {
            false
        }
    }

    /// Polls `~/.config/horizon/colors.json` for modifications (throttled to ~500 ms).
    pub fn poll_theme_reload(&mut self) -> bool {
        if self.theme_last_check.elapsed().as_millis() < 500 {
            return false;
        }
        self.theme_last_check = Instant::now();
        let current = M3Theme::default_path()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        if current == self.theme_mtime {
            return false;
        }
        self.theme_mtime = current;
        let next = M3Theme::load_default();
        if next != self.theme {
            self.theme = next;
            true
        } else {
            false
        }
    }

    /// Replaces the active panel list and recomputes screen-space layouts.
    pub fn set_panels(&mut self, panels: Vec<GlassPanel>, screen_size: (i32, i32)) {
        self.panels = panels;
        self.recompute_layouts(screen_size);
    }

    /// Recomputes layouts for the current panels (e.g. on output resize).
    pub fn recompute_layouts(&mut self, screen_size: (i32, i32)) {
        self.layouts.clear();
        let renderer = &self.renderer;
        for panel in &self.panels {
            if !panel.visible {
                continue;
            }
            let layout = compute_panel_layout(panel, screen_size, &|text, size| {
                renderer.measure_text(text, size)
            });
            self.layouts.push((panel.id.clone(), layout));
        }
    }

    /// Returns whether any visible panels are currently active.
    pub fn has_visible_panels(&self) -> bool {
        self.panels.iter().any(|p| p.visible)
    }

    /// Hit-tests a screen-space pointer position against visible panels.
    pub fn hit_test(&self, pos: (f64, f64)) -> Option<HitResult> {
        hit_test(&self.layouts, pos)
    }

    /// Renders all visible Material 3 panels into offscreen textures with SDF rounded edges and elevation shadow.
    pub fn render(
        &mut self,
        renderer: &mut GlesRenderer,
        screen_size: (i32, i32),
    ) -> Vec<RenderedGlassPanel> {
        let mut pairs = Vec::new();
        for panel in &self.panels {
            if !panel.visible {
                continue;
            }
            if let Some((_, layout)) = self.layouts.iter().find(|(id, _)| id == &panel.id) {
                pairs.push((panel, layout));
            }
        }
        self.renderer
            .render_panels(renderer, screen_size, &self.theme, &pairs)
    }
}
