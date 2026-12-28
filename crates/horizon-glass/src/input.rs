use crate::layout::PanelLayout;

/// Result of hit-testing a screen-space pointer position against active glass panels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitResult {
    pub panel_id: String,
    pub widget_id: Option<String>,
}

/// Checks whether a screen-space point `(x, y)` hits any visible glass panel or interactive widget.
pub fn hit_test(panels: &[(String, PanelLayout)], pos: (f64, f64)) -> Option<HitResult> {
    let px = pos.0 as f32;
    let py = pos.1 as f32;

    for (panel_id, layout) in panels.iter().rev() {
        if layout.panel_rect.contains(px, py) {
            let widget_id = layout
                .interactive
                .iter()
                .rev()
                .find(|region| region.rect.contains(px, py))
                .map(|region| region.id.clone());

            return Some(HitResult {
                panel_id: panel_id.clone(),
                widget_id,
            });
        }
    }

    None
}
