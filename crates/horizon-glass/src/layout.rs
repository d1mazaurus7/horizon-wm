use crate::node::{Anchor, GlassNode, GlassPanel};

/// Axis-aligned rectangle in logical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Positioned rounded card background produced by layout.
#[derive(Debug, Clone)]
pub struct CardDraw {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub corner_radius: f32,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
}

/// Positioned icon produced by layout.
#[derive(Debug, Clone)]
pub struct IconDraw {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub rgba: Option<Vec<u8>>,
    pub rgba_size: (u32, u32),
    pub fallback_char: char,
    pub fallback_color: [u8; 4],
}

/// Positioned text run produced by layout.
#[derive(Debug, Clone)]
pub struct TextDraw {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub font_size: f32,
    pub color: [u8; 4],
}

/// Interactive hit region inside a panel.
#[derive(Debug, Clone)]
pub struct InteractiveRegion {
    pub id: String,
    pub rect: Rect,
}

/// Resolved screen-space layout for a single [`GlassPanel`].
#[derive(Debug, Clone)]
pub struct PanelLayout {
    pub panel_rect: Rect,
    pub cards: Vec<CardDraw>,
    pub icons: Vec<IconDraw>,
    pub texts: Vec<TextDraw>,
    pub interactive: Vec<InteractiveRegion>,
}

/// Computes the screen-space [`PanelLayout`] for a [`GlassPanel`].
pub fn compute_panel_layout(
    panel: &GlassPanel,
    screen_size: (i32, i32),
    measure_text: &dyn Fn(&str, f32) -> (f32, f32),
) -> PanelLayout {
    let sw = screen_size.0.max(1) as f32;
    let sh = screen_size.1.max(1) as f32;
    let m = panel.margin;

    let default_w = match panel.anchor {
        Anchor::Top | Anchor::Bottom => (sw - m * 2.0).max(120.0),
        _ => 240.0_f32.min((sw - m * 2.0).max(80.0)),
    };
    let default_h = match panel.anchor {
        Anchor::Left | Anchor::Right => (sh - m * 2.0).max(120.0),
        _ => 40.0,
    };

    let pw = panel.width.unwrap_or(default_w).max(1.0);
    let ph = panel.height.unwrap_or(default_h).max(1.0);

    let (px, py) = match panel.anchor {
        Anchor::Top => ((sw - pw) * 0.5, m),
        Anchor::Bottom => ((sw - pw) * 0.5, sh - ph - m),
        Anchor::Left => (m, (sh - ph) * 0.5),
        Anchor::Right => (sw - pw - m, (sh - ph) * 0.5),
        Anchor::Center => ((sw - pw) * 0.5, (sh - ph) * 0.5),
        Anchor::TopLeft => (m, m),
        Anchor::TopRight => (sw - pw - m, m),
        Anchor::BottomLeft => (m, sh - ph - m),
        Anchor::BottomRight => (sw - pw - m, sh - ph - m),
    };

    let panel_rect = Rect {
        x: px,
        y: py,
        w: pw,
        h: ph,
    };

    let mut cards = Vec::new();
    let mut icons = Vec::new();
    let mut texts = Vec::new();
    let mut interactive = Vec::new();

    if let Some(ref root) = panel.child {
        layout_node(
            root,
            panel_rect,
            measure_text,
            &mut cards,
            &mut icons,
            &mut texts,
            &mut interactive,
        );
    }

    PanelLayout {
        panel_rect,
        cards,
        icons,
        texts,
        interactive,
    }
}

fn measure_node(node: &GlassNode, measure_text: &dyn Fn(&str, f32) -> (f32, f32)) -> (f32, f32) {
    match node {
        GlassNode::Text {
            content, font_size, ..
        } => measure_text(content, *font_size),
        GlassNode::Icon { size, .. } => (*size, *size),
        GlassNode::Spacer => (0.0, 0.0),
        GlassNode::Row {
            padding_x,
            padding_y,
            gap,
            children,
        }
        | GlassNode::Card {
            padding_x,
            padding_y,
            gap,
            children,
            ..
        } => {
            let mut total_w = 0.0_f32;
            let mut max_h = 0.0_f32;
            for (i, ch) in children.iter().enumerate() {
                let (cw, ch_h) = measure_node(ch, measure_text);
                total_w += cw;
                if i > 0 {
                    total_w += *gap;
                }
                max_h = max_h.max(ch_h);
            }
            (total_w + padding_x * 2.0, max_h + padding_y * 2.0)
        }
        GlassNode::Column {
            padding_x,
            padding_y,
            gap,
            children,
        } => {
            let mut max_w = 0.0_f32;
            let mut total_h = 0.0_f32;
            for (i, ch) in children.iter().enumerate() {
                let (cw, ch_h) = measure_node(ch, measure_text);
                max_w = max_w.max(cw);
                total_h += ch_h;
                if i > 0 {
                    total_h += *gap;
                }
            }
            (max_w + padding_x * 2.0, total_h + padding_y * 2.0)
        }
    }
}

fn layout_node(
    node: &GlassNode,
    bounds: Rect,
    measure_text: &dyn Fn(&str, f32) -> (f32, f32),
    cards: &mut Vec<CardDraw>,
    icons: &mut Vec<IconDraw>,
    texts: &mut Vec<TextDraw>,
    interactive: &mut Vec<InteractiveRegion>,
) {
    match node {
        GlassNode::Spacer => {}
        GlassNode::Icon {
            size,
            rgba,
            rgba_size,
            fallback_char,
            fallback_color,
        } => {
            let x = bounds.x;
            let y = bounds.y + (bounds.h - *size) * 0.5;
            icons.push(IconDraw {
                x,
                y,
                size: *size,
                rgba: rgba.clone(),
                rgba_size: *rgba_size,
                fallback_char: *fallback_char,
                fallback_color: *fallback_color,
            });
        }
        GlassNode::Text {
            content,
            font_size,
            color,
            interactive_id,
        } => {
            let (tw, th) = measure_text(content, *font_size);
            let x = bounds.x;
            let y = bounds.y + (bounds.h - th) * 0.5;
            let rect = Rect {
                x,
                y,
                w: tw,
                h: th,
            };
            if let Some(id) = interactive_id {
                interactive.push(InteractiveRegion {
                    id: id.clone(),
                    rect,
                });
            }
            texts.push(TextDraw {
                text: content.clone(),
                x,
                y,
                w: tw,
                h: th,
                font_size: *font_size,
                color: *color,
            });
        }
        GlassNode::Card {
            padding_x,
            padding_y,
            gap,
            corner_radius,
            bg_color,
            border_color,
            interactive_id,
            children,
        } => {
            cards.push(CardDraw {
                x: bounds.x,
                y: bounds.y,
                w: bounds.w,
                h: bounds.h,
                corner_radius: *corner_radius,
                bg_color: *bg_color,
                border_color: *border_color,
            });
            if let Some(id) = interactive_id {
                interactive.push(InteractiveRegion {
                    id: id.clone(),
                    rect: bounds,
                });
            }
            layout_row_children(
                bounds,
                *padding_x,
                *padding_y,
                *gap,
                children,
                measure_text,
                cards,
                icons,
                texts,
                interactive,
            );
        }
        GlassNode::Row {
            padding_x,
            padding_y,
            gap,
            children,
        } => {
            layout_row_children(
                bounds,
                *padding_x,
                *padding_y,
                *gap,
                children,
                measure_text,
                cards,
                icons,
                texts,
                interactive,
            );
        }
        GlassNode::Column {
            padding_x,
            padding_y,
            gap,
            children,
        } => {
            let inner_x = bounds.x + padding_x;
            let inner_y = bounds.y + padding_y;
            let inner_w = (bounds.w - padding_x * 2.0).max(0.0);
            let inner_h = (bounds.h - padding_y * 2.0).max(0.0);

            let mut fixed_h = 0.0_f32;
            let mut spacer_count = 0usize;
            let mut child_sizes = Vec::with_capacity(children.len());

            for ch in children {
                if matches!(ch, GlassNode::Spacer) {
                    spacer_count += 1;
                    child_sizes.push((0.0, 0.0));
                } else {
                    let sz = measure_node(ch, measure_text);
                    fixed_h += sz.1;
                    child_sizes.push(sz);
                }
            }
            let total_gaps = if children.len() > 1 {
                *gap * (children.len() - 1) as f32
            } else {
                0.0
            };
            let spacer_h = if spacer_count > 0 {
                ((inner_h - fixed_h - total_gaps) / spacer_count as f32).max(0.0)
            } else {
                0.0
            };

            let mut cursor_y = inner_y;
            for (i, ch) in children.iter().enumerate() {
                let ch_h = if matches!(ch, GlassNode::Spacer) {
                    spacer_h
                } else {
                    child_sizes[i].1
                };
                layout_node(
                    ch,
                    Rect {
                        x: inner_x,
                        y: cursor_y,
                        w: inner_w,
                        h: ch_h,
                    },
                    measure_text,
                    cards,
                    icons,
                    texts,
                    interactive,
                );
                cursor_y += ch_h + gap;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_row_children(
    bounds: Rect,
    padding_x: f32,
    padding_y: f32,
    gap: f32,
    children: &[GlassNode],
    measure_text: &dyn Fn(&str, f32) -> (f32, f32),
    cards: &mut Vec<CardDraw>,
    icons: &mut Vec<IconDraw>,
    texts: &mut Vec<TextDraw>,
    interactive: &mut Vec<InteractiveRegion>,
) {
    let inner_x = bounds.x + padding_x;
    let inner_y = bounds.y + padding_y;
    let inner_w = (bounds.w - padding_x * 2.0).max(0.0);
    let inner_h = (bounds.h - padding_y * 2.0).max(0.0);

    let mut fixed_w = 0.0_f32;
    let mut spacer_count = 0usize;
    let mut child_sizes = Vec::with_capacity(children.len());

    for ch in children {
        if matches!(ch, GlassNode::Spacer) {
            spacer_count += 1;
            child_sizes.push((0.0, 0.0));
        } else {
            let sz = measure_node(ch, measure_text);
            fixed_w += sz.0;
            child_sizes.push(sz);
        }
    }
    let total_gaps = if children.len() > 1 {
        gap * (children.len() - 1) as f32
    } else {
        0.0
    };
    let spacer_w = if spacer_count > 0 {
        ((inner_w - fixed_w - total_gaps) / spacer_count as f32).max(0.0)
    } else {
        0.0
    };

    let mut cursor_x = inner_x;
    for (i, ch) in children.iter().enumerate() {
        let cw = if matches!(ch, GlassNode::Spacer) {
            spacer_w
        } else if children.len() == 1 && matches!(ch, GlassNode::Column { .. }) {
            inner_w
        } else {
            child_sizes[i].0
        };
        layout_node(
            ch,
            Rect {
                x: cursor_x,
                y: inner_y,
                w: cw,
                h: inner_h,
            },
            measure_text,
            cards,
            icons,
            texts,
            interactive,
        );
        cursor_x += cw + gap;
    }
}
