use serde::{Deserialize, Serialize};

/// Screen edge/corner anchor for a [`UiPanel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Anchor {
    Top,
    Bottom,
    Left,
    Right,
    Center,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Top-level Material 3 surface panel positioned in screen-space.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPanel {
    pub id: String,
    pub anchor: Anchor,
    pub margin: f32,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub corner_radius: f32,
    /// Optional fill color override; defaults to `M3Theme::surface_container` when `None`.
    pub bg_color: Option<[u8; 4]>,
    /// Optional border color override; defaults to `M3Theme::outline_variant` when `None`.
    pub border_color: Option<[u8; 4]>,
    /// Border thickness in logical pixels (`0.0` disables the border).
    pub border_width: f32,
    pub shadow_opacity: f32,
    pub shadow_radius: f32,
    pub shadow_offset: [f32; 2],
    pub child: Option<UiNode>,
    pub visible: bool,
}

impl UiPanel {
    /// Creates a new visible panel with the given identifier and default Material 3 settings.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            anchor: Anchor::Top,
            margin: 12.0,
            width: None,
            height: None,
            corner_radius: 20.0,
            bg_color: None,
            border_color: None,
            border_width: 1.0,
            shadow_opacity: 0.28,
            shadow_radius: 14.0,
            shadow_offset: [0.0, 4.0],
            child: None,
            visible: true,
        }
    }

    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius.max(0.0);
        self
    }

    pub fn bg_color(mut self, color: [u8; 4]) -> Self {
        self.bg_color = Some(color);
        self
    }

    pub fn border_color(mut self, color: [u8; 4]) -> Self {
        self.border_color = Some(color);
        self
    }

    pub fn border_width(mut self, width: f32) -> Self {
        self.border_width = width.max(0.0);
        self
    }

    pub fn shadow(mut self, opacity: f32, radius: f32, offset: [f32; 2]) -> Self {
        self.shadow_opacity = opacity.clamp(0.0, 1.0);
        self.shadow_radius = radius.max(0.0);
        self.shadow_offset = offset;
        self
    }

    pub fn child(mut self, child: UiNode) -> Self {
        self.child = Some(child);
        self
    }

    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Attaches decoded RGBA pixels to any [`UiNode::ImageCard`] matching `target_id`.
    pub fn inject_image_rgba(&mut self, target_id: &str, pixels: Vec<u8>, w: u32, h: u32) {
        if let Some(ref mut child) = self.child {
            child.inject_image_rgba(target_id, &pixels, w, h);
        }
    }
}

/// Optional sliding selection highlight drawn behind children of a [`UiNode::ScrollArea`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrollHighlight {
    pub y: f32,
    pub h: f32,
    pub corner_radius: f32,
    pub bg_color: [u8; 4],
}

/// Declarative UI node inside a [`UiPanel`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UiNode {
    Row {
        padding_x: f32,
        padding_y: f32,
        gap: f32,
        children: Vec<UiNode>,
    },
    Column {
        padding_x: f32,
        padding_y: f32,
        gap: f32,
        children: Vec<UiNode>,
    },
    ScrollArea {
        padding_x: f32,
        padding_y: f32,
        gap: f32,
        scroll_y: f32,
        viewport_height: f32,
        highlight: Option<ScrollHighlight>,
        children: Vec<UiNode>,
    },
    Text {
        content: String,
        font_size: f32,
        color: [u8; 4],
        interactive_id: Option<String>,
    },
    Icon {
        size: f32,
        rgba: Option<Vec<u8>>,
        rgba_size: (u32, u32),
        fallback_char: char,
        fallback_color: [u8; 4],
    },
    Card {
        padding_x: f32,
        padding_y: f32,
        gap: f32,
        corner_radius: f32,
        bg_color: [u8; 4],
        border_color: [u8; 4],
        interactive_id: Option<String>,
        children: Vec<UiNode>,
    },
    ImageCard {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        corner_radius: f32,
        border_width: f32,
        bg_color: [u8; 4],
        border_color: [u8; 4],
        opacity: f32,
        dim: f32,
        rgba: Option<Vec<u8>>,
        rgba_size: (u32, u32),
        interactive_id: Option<String>,
    },
    Spacer,
}

impl UiNode {
    /// Horizontal container node.
    pub fn row() -> Self {
        Self::Row {
            padding_x: 0.0,
            padding_y: 0.0,
            gap: 0.0,
            children: Vec::new(),
        }
    }

    /// Vertical container node.
    pub fn column() -> Self {
        Self::Column {
            padding_x: 0.0,
            padding_y: 0.0,
            gap: 0.0,
            children: Vec::new(),
        }
    }

    /// Clipped, vertically scrollable container node with an optional sliding selection highlight.
    pub fn scroll_area(viewport_height: f32) -> Self {
        Self::ScrollArea {
            padding_x: 0.0,
            padding_y: 0.0,
            gap: 0.0,
            scroll_y: 0.0,
            viewport_height: viewport_height.max(0.0),
            highlight: None,
            children: Vec::new(),
        }
    }

    pub fn scroll_y(mut self, offset: f32) -> Self {
        if let Self::ScrollArea { scroll_y, .. } = &mut self {
            *scroll_y = offset;
        }
        self
    }

    pub fn highlight(mut self, y: f32, h: f32, corner_radius: f32, bg_color: [u8; 4]) -> Self {
        if let Self::ScrollArea { highlight, .. } = &mut self {
            *highlight = Some(ScrollHighlight {
                y,
                h,
                corner_radius,
                bg_color,
            });
        }
        self
    }

    /// Text label node.
    pub fn text(content: impl Into<String>) -> Self {
        Self::Text {
            content: content.into(),
            font_size: 14.0,
            color: [242, 245, 252, 240],
            interactive_id: None,
        }
    }

    /// Flexible spacer that expands to fill available space along the container's main axis.
    pub fn spacer() -> Self {
        Self::Spacer
    }

    /// Square icon node (decoded RGBA image or colored rounded-square badge with fallback character).
    pub fn icon(size: f32, fallback_char: char, fallback_color: [u8; 4]) -> Self {
        Self::Icon {
            size,
            rgba: None,
            rgba_size: (0, 0),
            fallback_char,
            fallback_color,
        }
    }

    /// Rounded card container node (lays out children horizontally like a Row).
    pub fn card() -> Self {
        Self::Card {
            padding_x: 12.0,
            padding_y: 8.0,
            gap: 12.0,
            corner_radius: 12.0,
            bg_color: [255, 255, 255, 18],
            border_color: [255, 255, 255, 36],
            interactive_id: None,
            children: Vec::new(),
        }
    }

    /// Positioned rounded image card with configurable border width and corner radius.
    pub fn image_card(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self::ImageCard {
            x,
            y,
            w,
            h,
            corner_radius: 10.0,
            border_width: 2.0,
            bg_color: [30, 32, 42, 230],
            border_color: [122, 162, 247, 255],
            opacity: 1.0,
            dim: 0.0,
            rgba: None,
            rgba_size: (0, 0),
            interactive_id: None,
        }
    }

    pub fn opacity(mut self, alpha: f32) -> Self {
        if let Self::ImageCard { opacity, .. } = &mut self {
            *opacity = alpha.clamp(0.0, 1.0);
        }
        self
    }

    pub fn dim(mut self, amount: f32) -> Self {
        if let Self::ImageCard { dim, .. } = &mut self {
            *dim = amount.clamp(0.0, 1.0);
        }
        self
    }

    pub fn rgba_pixels(mut self, pixels: Vec<u8>, w: u32, h: u32) -> Self {
        match &mut self {
            Self::Icon {
                rgba, rgba_size, ..
            }
            | Self::ImageCard {
                rgba, rgba_size, ..
            } => {
                *rgba = Some(pixels);
                *rgba_size = (w, h);
            }
            _ => {}
        }
        self
    }

    pub fn bg_color(mut self, color: [u8; 4]) -> Self {
        match &mut self {
            Self::Card { bg_color, .. } | Self::ImageCard { bg_color, .. } => {
                *bg_color = color;
            }
            _ => {}
        }
        self
    }

    pub fn border_color(mut self, color: [u8; 4]) -> Self {
        match &mut self {
            Self::Card { border_color, .. } | Self::ImageCard { border_color, .. } => {
                *border_color = color;
            }
            _ => {}
        }
        self
    }

    pub fn border_width(mut self, width: f32) -> Self {
        if let Self::ImageCard { border_width, .. } = &mut self {
            *border_width = width.max(0.0);
        }
        self
    }

    pub fn corner_radius(mut self, radius: f32) -> Self {
        match &mut self {
            Self::Card { corner_radius, .. } | Self::ImageCard { corner_radius, .. } => {
                *corner_radius = radius.max(0.0);
            }
            _ => {}
        }
        self
    }

    pub fn padding_x(mut self, px: f32) -> Self {
        match &mut self {
            Self::Row { padding_x, .. }
            | Self::Column { padding_x, .. }
            | Self::ScrollArea { padding_x, .. }
            | Self::Card { padding_x, .. } => *padding_x = px,
            _ => {}
        }
        self
    }

    pub fn padding_y(mut self, py: f32) -> Self {
        match &mut self {
            Self::Row { padding_y, .. }
            | Self::Column { padding_y, .. }
            | Self::ScrollArea { padding_y, .. }
            | Self::Card { padding_y, .. } => *padding_y = py,
            _ => {}
        }
        self
    }

    pub fn gap(mut self, gap_px: f32) -> Self {
        match &mut self {
            Self::Row { gap, .. }
            | Self::Column { gap, .. }
            | Self::ScrollArea { gap, .. }
            | Self::Card { gap, .. } => *gap = gap_px,
            _ => {}
        }
        self
    }

    pub fn child(mut self, child: UiNode) -> Self {
        match &mut self {
            Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::ScrollArea { children, .. }
            | Self::Card { children, .. } => children.push(child),
            _ => {}
        }
        self
    }

    pub fn font_size(mut self, size: f32) -> Self {
        if let Self::Text { font_size, .. } = &mut self {
            *font_size = size;
        }
        self
    }

    pub fn color(mut self, rgba: [u8; 4]) -> Self {
        if let Self::Text { color, .. } = &mut self {
            *color = rgba;
        }
        self
    }

    pub fn interactive_id(mut self, id: impl Into<String>) -> Self {
        match &mut self {
            Self::Text { interactive_id, .. }
            | Self::Card { interactive_id, .. }
            | Self::ImageCard { interactive_id, .. } => {
                *interactive_id = Some(id.into());
            }
            _ => {}
        }
        self
    }

    fn inject_image_rgba(&mut self, target_id: &str, pixels: &[u8], w: u32, h: u32) {
        match self {
            Self::ImageCard {
                rgba,
                rgba_size,
                interactive_id,
                ..
            } => {
                if interactive_id.as_deref() == Some(target_id) {
                    *rgba = Some(pixels.to_vec());
                    *rgba_size = (w, h);
                }
            }
            Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::Card { children, .. } => {
                for ch in children {
                    ch.inject_image_rgba(target_id, pixels, w, h);
                }
            }
            _ => {}
        }
    }
}
