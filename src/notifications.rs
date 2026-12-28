use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use calloop::channel as calloop_channel;
use fontdue::{Font, FontSettings};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::memory::MemoryRenderBuffer,
    },
    utils::{Logical, Rectangle, Transform},
};
use tracing::{error, info, warn};
use zbus::{
    fdo::{RequestNameFlags, RequestNameReply},
    interface,
    object_server::SignalEmitter,
};

const NOTIF_WIDTH: i32 = 340;
const NOTIF_MARGIN_RIGHT: i32 = 20;
const NOTIF_MARGIN_TOP: i32 = 20;
const NOTIF_GAP: i32 = 12;
const NOTIF_PADDING: i32 = 12;
const BUTTON_HEIGHT: i32 = 28;
const DEFAULT_EXPIRE_MS: u64 = 6000;

/// Inbound event from the D-Bus notification thread to the compositor main thread.
#[derive(Debug, Clone)]
pub enum NotificationEvent {
    Notify(IncomingNotification),
    Close(u32),
}

/// Outbound signal request from the compositor main thread to the D-Bus thread.
#[derive(Debug, Clone)]
pub enum OutboundSignal {
    ActionInvoked { id: u32, action_key: String },
    Closed { id: u32, reason: u32 },
}

#[derive(Debug, Clone)]
pub struct IncomingNotification {
    pub id: u32,
    pub replaces_id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<(String, String)>,
    pub expire_timeout_ms: i32,
}

#[derive(Debug, Clone)]
struct RenderedButton {
    rect: Rectangle<f64, Logical>,
    action_key: String,
}

/// Active on-screen notification card.
pub struct ActiveNotification {
    pub id: u32,
    pub buffer: MemoryRenderBuffer,
    pub size: (i32, i32),
    pub default_action: Option<String>,
    buttons: Vec<RenderedButton>,
    created_at: Instant,
    expires_after: Duration,
}

/// Manages active notifications, text rendering, and D-Bus communication.
pub struct NotificationManager {
    pub items: Vec<ActiveNotification>,
    font: Option<Font>,
    outbound_tx: Sender<OutboundSignal>,
}

impl NotificationManager {
    /// Starts the `org.freedesktop.Notifications` D-Bus service on a background thread.
    pub fn start() -> (Self, calloop_channel::Channel<NotificationEvent>) {
        let (event_tx, event_rx) = calloop_channel::channel::<NotificationEvent>();
        let (outbound_tx, outbound_rx) = mpsc::channel::<OutboundSignal>();

        std::thread::Builder::new()
            .name("horizon-dbus-notif".into())
            .spawn(move || {
                if let Err(err) = run_dbus_server(event_tx, outbound_rx) {
                    error!(error = %err, "Notification D-Bus server stopped");
                }
            })
            .ok();

        let font = load_system_font();
        if font.is_none() {
            warn!("No TTF font found for notifications; text will be omitted");
        }

        (
            Self {
                items: Vec::new(),
                font,
                outbound_tx,
            },
            event_rx,
        )
    }

    /// Handles an incoming D-Bus notification event on the compositor thread.
    pub fn handle_event(&mut self, event: NotificationEvent) {
        match event {
            NotificationEvent::Notify(data) => self.push_notification(data),
            NotificationEvent::Close(id) => self.remove_notification(id, 3),
        }
    }

    /// Expires timed-out notifications.
    pub fn tick(&mut self) {
        let now = Instant::now();
        let mut expired = Vec::new();
        for item in &self.items {
            if now.duration_since(item.created_at) >= item.expires_after {
                expired.push(item.id);
            }
        }
        for id in expired {
            self.remove_notification(id, 1);
        }
    }

    /// Computes screen positions `(x, y)` for all active notification cards.
    pub fn card_positions(&self, output_size: (i32, i32)) -> Vec<(i32, i32)> {
        let x = (output_size.0 - NOTIF_WIDTH - NOTIF_MARGIN_RIGHT).max(10);
        let mut y = NOTIF_MARGIN_TOP;
        let mut positions = Vec::with_capacity(self.items.len());
        for item in &self.items {
            positions.push((x, y));
            y += item.size.1 + NOTIF_GAP;
        }
        positions
    }

    /// Handles a left click at `screen_pos`. Returns `true` if a notification consumed the click.
    pub fn handle_click(&mut self, screen_pos: (f64, f64), output_size: (i32, i32)) -> bool {
        let positions = self.card_positions(output_size);
        for (idx, item) in self.items.iter().enumerate() {
            let (cx, cy) = positions[idx];
            let local_x = screen_pos.0 - cx as f64;
            let local_y = screen_pos.1 - cy as f64;

            if local_x < 0.0
                || local_y < 0.0
                || local_x >= item.size.0 as f64
                || local_y >= item.size.1 as f64
            {
                continue;
            }

            let id = item.id;
            let clicked_action = item
                .buttons
                .iter()
                .find(|btn| {
                    local_x >= btn.rect.loc.x
                        && local_x < btn.rect.loc.x + btn.rect.size.w
                        && local_y >= btn.rect.loc.y
                        && local_y < btn.rect.loc.y + btn.rect.size.h
                })
                .map(|btn| btn.action_key.clone())
                .or_else(|| item.default_action.clone());

            if let Some(action_key) = clicked_action {
                info!(id, action = %action_key, "Notification action invoked");
                let _ = self
                    .outbound_tx
                    .send(OutboundSignal::ActionInvoked { id, action_key });
            }

            self.remove_notification(id, 2);
            return true;
        }
        false
    }

    fn push_notification(&mut self, data: IncomingNotification) {
        if data.replaces_id != 0 {
            self.items.retain(|n| n.id != data.replaces_id);
        } else {
            self.items.retain(|n| n.id != data.id);
        }

        let default_action = data
            .actions
            .iter()
            .find(|(k, _)| k == "default")
            .map(|(k, _)| k.clone());

        let visible_buttons: Vec<(String, String)> = data
            .actions
            .iter()
            .filter(|(k, label)| k != "default" && !label.is_empty())
            .cloned()
            .collect();

        let (buffer, size, buttons) = render_card_buffer(
            self.font.as_ref(),
            &data.app_name,
            &data.summary,
            &data.body,
            &visible_buttons,
        );

        let expire_ms = if data.expire_timeout_ms > 0 {
            data.expire_timeout_ms as u64
        } else {
            DEFAULT_EXPIRE_MS
        };

        self.items.push(ActiveNotification {
            id: data.id,
            buffer,
            size,
            default_action,
            buttons,
            created_at: Instant::now(),
            expires_after: Duration::from_millis(expire_ms),
        });

        // Keep at most 5 visible notifications on screen.
        while self.items.len() > 5 {
            let removed = self.items.remove(0);
            let _ = self.outbound_tx.send(OutboundSignal::Closed {
                id: removed.id,
                reason: 1,
            });
        }
    }

    fn remove_notification(&mut self, id: u32, reason: u32) {
        let before = self.items.len();
        self.items.retain(|n| n.id != id);
        if self.items.len() != before {
            let _ = self
                .outbound_tx
                .send(OutboundSignal::Closed { id, reason });
        }
    }
}

struct NotificationsDbus {
    next_id: std::sync::atomic::AtomicU32,
    tx: calloop_channel::Sender<NotificationEvent>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationsDbus {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            replaces_id
        } else {
            self.next_id
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        };

        let paired_actions: Vec<(String, String)> = actions
            .chunks_exact(2)
            .map(|c| (c[0].clone(), c[1].clone()))
            .collect();

        let _ = self.tx.send(NotificationEvent::Notify(IncomingNotification {
            id,
            replaces_id,
            app_name,
            summary,
            body,
            actions: paired_actions,
            expire_timeout_ms: expire_timeout,
        }));

        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(NotificationEvent::Close(id));
    }

    fn get_capabilities(&self) -> Vec<&'static str> {
        vec!["actions", "body", "persistence"]
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("Horizon-WM", "Horizon", "0.1.0", "1.2")
    }

    #[zbus(signal)]
    async fn notification_closed(
        ctxt: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        ctxt: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
}

fn spawn_isolated_dbus() -> Result<(String, Child), Box<dyn std::error::Error>> {
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;

    let stdout = child
        .stdout
        .take()
        .ok_or("dbus-daemon stdout was not captured")?;
    let mut reader = BufReader::new(stdout);
    let mut addr = String::new();
    reader.read_line(&mut addr)?;
    let addr = addr.trim().to_string();
    if addr.is_empty() {
        let _ = child.kill();
        return Err("dbus-daemon printed an empty address".into());
    }
    Ok((addr, child))
}

fn run_dbus_server(
    event_tx: calloop_channel::Sender<NotificationEvent>,
    outbound_rx: Receiver<OutboundSignal>,
) -> Result<(), Box<dyn std::error::Error>> {
    let iface = NotificationsDbus {
        next_id: std::sync::atomic::AtomicU32::new(1),
        tx: event_tx.clone(),
    };

    let mut _isolated_dbus: Option<Child> = None;

    let conn = match zbus::blocking::connection::Builder::session()
        .and_then(|b| b.serve_at("/org/freedesktop/Notifications", iface))
        .and_then(|b| b.build())
    {
        Ok(c) => {
            let flags = RequestNameFlags::ReplaceExisting
                | RequestNameFlags::AllowReplacement
                | RequestNameFlags::DoNotQueue;
            match c.request_name_with_flags("org.freedesktop.Notifications", flags) {
                Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {
                    info!("Registered org.freedesktop.Notifications on session D-Bus");
                    c
                }
                other => {
                    warn!(
                        ?other,
                        "org.freedesktop.Notifications is held by another daemon; starting isolated session D-Bus"
                    );
                    let (addr, child) = spawn_isolated_dbus()?;
                    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &addr);
                    _isolated_dbus = Some(child);
                    let iface2 = NotificationsDbus {
                        next_id: std::sync::atomic::AtomicU32::new(1),
                        tx: event_tx,
                    };
                    let iso_conn = zbus::blocking::connection::Builder::address(addr.as_str())?
                        .serve_at("/org/freedesktop/Notifications", iface2)?
                        .name("org.freedesktop.Notifications")?
                        .build()?;
                    info!(address = %addr, "Registered org.freedesktop.Notifications on isolated D-Bus");
                    iso_conn
                }
            }
        }
        Err(err) => {
            warn!(error = %err, "Failed to connect to session D-Bus; starting isolated session D-Bus");
            let (addr, child) = spawn_isolated_dbus()?;
            std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &addr);
            _isolated_dbus = Some(child);
            let iface2 = NotificationsDbus {
                next_id: std::sync::atomic::AtomicU32::new(1),
                tx: event_tx,
            };
            let iso_conn = zbus::blocking::connection::Builder::address(addr.as_str())?
                .serve_at("/org/freedesktop/Notifications", iface2)?
                .name("org.freedesktop.Notifications")?
                .build()?;
            info!(address = %addr, "Registered org.freedesktop.Notifications on isolated D-Bus");
            iso_conn
        }
    };

    while let Ok(msg) = outbound_rx.recv() {
        let Ok(iface_ref) = conn
            .object_server()
            .interface::<_, NotificationsDbus>("/org/freedesktop/Notifications")
        else {
            continue;
        };
        let emitter = iface_ref.signal_emitter();
        match msg {
            OutboundSignal::ActionInvoked { id, action_key } => {
                if let Err(err) = zbus::block_on(NotificationsDbus::action_invoked(
                    emitter,
                    id,
                    &action_key,
                )) {
                    warn!(error = %err, "Failed to emit ActionInvoked");
                }
            }
            OutboundSignal::Closed { id, reason } => {
                if let Err(err) =
                    zbus::block_on(NotificationsDbus::notification_closed(emitter, id, reason))
                {
                    warn!(error = %err, "Failed to emit NotificationClosed");
                }
            }
        }
    }

    if let Some(mut child) = _isolated_dbus {
        let _ = child.kill();
        let _ = child.wait();
    }

    Ok(())
}

pub(crate) fn load_system_font() -> Option<Font> {
    if let Ok(path) = std::env::var("HORIZON_FONT_PATH") {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(font);
            }
        }
    }

    if let Ok(out) = Command::new("fc-match")
        .args(["-f", "%{file}", "sans"])
        .output()
    {
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !path.is_empty() {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                    return Some(font);
                }
            }
        }
    }

    None
}

fn render_card_buffer(
    font: Option<&Font>,
    app_name: &str,
    summary: &str,
    body: &str,
    buttons: &[(String, String)],
) -> (MemoryRenderBuffer, (i32, i32), Vec<RenderedButton>) {
    let content_w = NOTIF_WIDTH - NOTIF_PADDING * 2;
    let title = if summary.is_empty() { app_name } else { summary };
    let title_lines = wrap_text(font, title, 15.0, content_w, 2);
    let body_lines = if body.is_empty() {
        Vec::new()
    } else {
        wrap_text(font, body, 13.0, content_w, 3)
    };

    let mut height = NOTIF_PADDING * 2;
    height += (title_lines.len().max(1) as i32) * 20;
    if !body_lines.is_empty() {
        height += 6 + (body_lines.len() as i32) * 17;
    }
    if !buttons.is_empty() {
        height += 10 + BUTTON_HEIGHT;
    }

    let w = NOTIF_WIDTH as usize;
    let h = height as usize;
    let mut rgba = vec![0u8; w * h * 4];

    // Background + 1px subtle border
    for y in 0..h {
        for x in 0..w {
            let is_border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let color = if is_border {
                [85, 92, 118, 240]
            } else {
                [24, 26, 36, 236]
            };
            let idx = (y * w + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }

    let mut cursor_y = NOTIF_PADDING;
    if let Some(f) = font {
        for line in &title_lines {
            draw_text(&mut rgba, w, h, f, line, 15.0, NOTIF_PADDING, cursor_y, [245, 247, 255]);
            cursor_y += 20;
        }
        if !body_lines.is_empty() {
            cursor_y += 6;
            for line in &body_lines {
                draw_text(&mut rgba, w, h, f, line, 13.0, NOTIF_PADDING, cursor_y, [195, 200, 218]);
                cursor_y += 17;
            }
        }
    }

    let mut rendered_buttons = Vec::new();
    if !buttons.is_empty() {
        let btn_y = height - NOTIF_PADDING - BUTTON_HEIGHT;
        let count = buttons.len() as i32;
        let gap = 8;
        let btn_w = ((content_w - gap * (count - 1)) / count).max(40);

        for (i, (key, label)) in buttons.iter().enumerate() {
            let bx = NOTIF_PADDING + (i as i32) * (btn_w + gap);
            fill_rect(&mut rgba, w, h, bx, btn_y, btn_w, BUTTON_HEIGHT, [52, 62, 92, 255]);
            if let Some(f) = font {
                draw_text(
                    &mut rgba,
                    w,
                    h,
                    f,
                    label,
                    13.0,
                    bx + 10,
                    btn_y + 7,
                    [240, 244, 255],
                );
            }
            rendered_buttons.push(RenderedButton {
                rect: Rectangle::new(
                    (bx as f64, btn_y as f64).into(),
                    (btn_w as f64, BUTTON_HEIGHT as f64).into(),
                ),
                action_key: key.clone(),
            });
        }
    }

    let buffer = MemoryRenderBuffer::from_slice(
        &rgba,
        Fourcc::Abgr8888,
        (NOTIF_WIDTH, height),
        1,
        Transform::Normal,
        None,
    );
    (buffer, (NOTIF_WIDTH, height), rendered_buttons)
}

fn fill_rect(
    rgba: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
    color: [u8; 4],
) {
    let x0 = rx.max(0) as usize;
    let y0 = ry.max(0) as usize;
    let x1 = (rx + rw).min(buf_w as i32).max(0) as usize;
    let y1 = (ry + rh).min(buf_h as i32).max(0) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y * buf_w + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

fn wrap_text(
    font: Option<&Font>,
    text: &str,
    size: f32,
    max_width: i32,
    max_lines: usize,
) -> Vec<String> {
    let Some(font) = font else {
        return vec![text.to_string()];
    };
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_w = 0.0f32;
    let space_w = font.metrics(' ', size).advance_width;

    for word in text.split_whitespace() {
        let word_w: f32 = word
            .chars()
            .map(|c| font.metrics(c, size).advance_width)
            .sum();
        if !current.is_empty() && current_w + space_w + word_w > max_width as f32 {
            lines.push(current);
            if lines.len() >= max_lines {
                return lines;
            }
            current = word.to_string();
            current_w = word_w;
        } else {
            if !current.is_empty() {
                current.push(' ');
                current_w += space_w;
            }
            current.push_str(word);
            current_w += word_w;
        }
    }
    if !current.is_empty() && lines.len() < max_lines {
        lines.push(current);
    }
    lines
}

pub(crate) fn draw_text(
    rgba: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    font: &Font,
    text: &str,
    size: f32,
    x: i32,
    y: i32,
    rgb: [u8; 3],
) {
    let mut pen_x = x as f32;
    let baseline_y = y as f32 + size * 0.85;

    for ch in text.chars() {
        let (metrics, bitmap) = font.rasterize(ch, size);
        let gx = pen_x.round() as i32 + metrics.xmin;
        let gy = baseline_y.round() as i32 - metrics.height as i32 - metrics.ymin;

        for row in 0..metrics.height {
            let py = gy + row as i32;
            if py < 0 || py >= buf_h as i32 {
                continue;
            }
            for col in 0..metrics.width {
                let px = gx + col as i32;
                if px < 0 || px >= buf_w as i32 {
                    continue;
                }
                let cov = bitmap[row * metrics.width + col] as u16;
                if cov == 0 {
                    continue;
                }
                let idx = (py as usize * buf_w + px as usize) * 4;
                let inv = 255 - cov;
                rgba[idx] = ((rgba[idx] as u16 * inv + rgb[0] as u16 * cov) / 255) as u8;
                rgba[idx + 1] = ((rgba[idx + 1] as u16 * inv + rgb[1] as u16 * cov) / 255) as u8;
                rgba[idx + 2] = ((rgba[idx + 2] as u16 * inv + rgb[2] as u16 * cov) / 255) as u8;
                rgba[idx + 3] = 255;
            }
        }
        pen_x += metrics.advance_width;
    }
}
