use crate::node::{Anchor, UiNode, UiPanel};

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
    pub clip: Option<Rect>,
}

/// Positioned rounded image card produced by layout.
#[derive(Debug, Clone)]
pub struct ImageCardDraw {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub opacity: f32,
    pub dim: f32,
    pub rgba: Option<Vec<u8>>,
    pub rgba_size: (u32, u32),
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
    pub clip: Option<Rect>,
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
    pub clip: Option<Rect>,
}

/// Interactive hit region inside a panel.
#[derive(Debug, Clone)]
pub struct InteractiveRegion {
    pub id: String,
    pub rect: Rect,
}

/// Resolved screen-space layout for a single [`UiPanel`].
#[derive(Debug, Clone)]
pub struct PanelLayout {
    pub panel_rect: Rect,
    pub cards: Vec<CardDraw>,
    pub image_cards: Vec<ImageCardDraw>,
    pub icons: Vec<IconDraw>,
    pub texts: Vec<TextDraw>,
    pub interactive: Vec<InteractiveRegion>,
}

/// Computes the screen-space [`PanelLayout`] for a [`UiPanel`].
pub fn compute_panel_layout(
    panel: &UiPanel,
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
    let mut image_cards = Vec::new();
    let mut icons = Vec::new();
    let mut texts = Vec::new();
    let mut interactive = Vec::new();

    if let Some(ref root) = panel.child {
        layout_node(
            root,
            panel_rect,
            measure_text,
            &mut cards,
            &mut image_cards,
            &mut icons,
            &mut texts,
            &mut interactive,
        );
    }

    PanelLayout {
        panel_rect,
        cards,
        image_cards,
        icons,
        texts,
        interactive,
    }
}

fn measure_node(node: &UiNode, measure_text: &dyn Fn(&str, f32) -> (f32, f32)) -> (f32, f32) {
    match node {
        UiNode::Text {
            content, font_size, ..
        } => measure_text(content, *font_size),
        UiNode::Icon { size, .. } => (*size, *size),
        UiNode::ImageCard { .. } => (0.0, 0.0),
        UiNode::Spacer => (0.0, 0.0),
        UiNode::Row {
            padding_x,
            padding_y,
            gap,
            children,
        }
        | UiNode::Card {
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
        UiNode::ScrollArea {
            padding_x,
            viewport_height,
            children,
            ..
        } => {
            let mut max_w = 0.0_f32;
            for ch in children {
                let (cw, _) = measure_node(ch, measure_text);
                max_w = max_w.max(cw);
            }
            (max_w + padding_x * 2.0, *viewport_height)
        }
        UiNode::Column {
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

#[allow(clippy::too_many_arguments)]
fn layout_node(
    node: &UiNode,
    bounds: Rect,
    measure_text: &dyn Fn(&str, f32) -> (f32, f32),
    cards: &mut Vec<CardDraw>,
    image_cards: &mut Vec<ImageCardDraw>,
    icons: &mut Vec<IconDraw>,
    texts: &mut Vec<TextDraw>,
    interactive: &mut Vec<InteractiveRegion>,
) {
    match node {
        UiNode::Spacer => {}
        UiNode::ImageCard {
            x,
            y,
            w,
            h,
            corner_radius,
            border_width,
            bg_color,
            border_color,
            opacity,
            dim,
            rgba,
            rgba_size,
            interactive_id,
        } => {
            let rect = Rect {
                x: bounds.x + *x,
                y: bounds.y + *y,
                w: *w,
                h: *h,
            };
            if let Some(id) = interactive_id {
                interactive.push(InteractiveRegion {
                    id: id.clone(),
                    rect,
                });
            }
            image_cards.push(ImageCardDraw {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
                corner_radius: *corner_radius,
                border_width: *border_width,
                bg_color: *bg_color,
                border_color: *border_color,
                opacity: *opacity,
                dim: *dim,
                rgba: rgba.clone(),
                rgba_size: *rgba_size,
            });
        }
        UiNode::Icon {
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
                clip: None,
            });
        }
        UiNode::Text {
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
                clip: None,
            });
        }
        UiNode::Card {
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
                clip: None,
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
                image_cards,
                icons,
                texts,
                interactive,
            );
        }
        UiNode::Row {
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
                image_cards,
                icons,
                texts,
                interactive,
            );
        }
        UiNode::Column {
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
                if matches!(ch, UiNode::Spacer) {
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
                let ch_h = if matches!(ch, UiNode::Spacer) {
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
                    image_cards,
                    icons,
                    texts,
                    interactive,
                );
                cursor_y += ch_h + gap;
            }
        }
        UiNode::ScrollArea {
            padding_x,
            padding_y,
            gap,
            scroll_y,
            highlight,
            children,
            ..
        } => {
            let inner_x = bounds.x + padding_x;
            let inner_y = bounds.y + padding_y;
            let inner_w = (bounds.w - padding_x * 2.0).max(0.0);
            let clip_rect = bounds;

            if let Some(hl) = highlight {
                let hy = inner_y + hl.y - scroll_y;
                if hy + hl.h >= clip_rect.y && hy <= clip_rect.y + clip_rect.h {
                    cards.push(CardDraw {
                        x: inner_x,
                        y: hy,
                        w: inner_w,
                        h: hl.h,
                        corner_radius: hl.corner_radius,
                        bg_color: hl.bg_color,
                        border_color: [0, 0, 0, 0],
                        clip: Some(clip_rect),
                    });
                }
            }

            let cards_start = cards.len();
            let icons_start = icons.len();
            let texts_start = texts.len();
            let inter_start = interactive.len();

            let mut cursor_y = inner_y - scroll_y;
            for ch in children {
                let (_, ch_h) = measure_node(ch, measure_text);
                if cursor_y + ch_h >= clip_rect.y - 2.0 && cursor_y <= clip_rect.y + clip_rect.h + 2.0 {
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
                        image_cards,
                        icons,
                        texts,
                        interactive,
                    );
                }
                cursor_y += ch_h + gap;
            }

            for c in &mut cards[cards_start..] {
                c.clip = Some(intersect_rect(c.clip, clip_rect));
            }
            for ic in &mut icons[icons_start..] {
                ic.clip = Some(intersect_rect(ic.clip, clip_rect));
            }
            for t in &mut texts[texts_start..] {
                t.clip = Some(intersect_rect(t.clip, clip_rect));
            }
            let clip_y0 = clip_rect.y;
            let clip_y1 = clip_rect.y + clip_rect.h;
            interactive[inter_start..].iter_mut().for_each(|ir| {
                let ny0 = ir.rect.y.max(clip_y0);
                let ny1 = (ir.rect.y + ir.rect.h).min(clip_y1);
                ir.rect.y = ny0;
                ir.rect.h = (ny1 - ny0).max(0.0);
            });
        }
    }
}

fn intersect_rect(existing: Option<Rect>, other: Rect) -> Rect {
    match existing {
        None => other,
        Some(a) => {
            let x0 = a.x.max(other.x);
            let y0 = a.y.max(other.y);
            let x1 = (a.x + a.w).min(other.x + other.w);
            let y1 = (a.y + a.h).min(other.y + other.h);
            Rect {
                x: x0,
                y: y0,
                w: (x1 - x0).max(0.0),
                h: (y1 - y0).max(0.0),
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
    children: &[UiNode],
    measure_text: &dyn Fn(&str, f32) -> (f32, f32),
    cards: &mut Vec<CardDraw>,
    image_cards: &mut Vec<ImageCardDraw>,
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
        if matches!(ch, UiNode::Spacer) {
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
        let cw = if matches!(ch, UiNode::Spacer) {
            spacer_w
        } else if children.len() == 1
            && matches!(ch, UiNode::Column { .. } | UiNode::ScrollArea { .. })
        {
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
            image_cards,
            icons,
            texts,
            interactive,
        );
        cursor_x += cw + gap;
    }
}
