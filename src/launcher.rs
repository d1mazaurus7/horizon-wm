use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
};

use horizon_ui::{Anchor, UiNode, UiPanel, M3Theme};

use crate::shell_config::ResolvedShellStyle;

fn scale_alpha(mut color: [u8; 4], opacity: f32) -> [u8; 4] {
    color[3] = ((color[3] as f32 / 255.0) * opacity.clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    color
}

fn lerp_color(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8,
        (a[3] as f32 + (b[3] as f32 - a[3] as f32) * t).round() as u8,
    ]
}

const MAX_VISIBLE_ITEMS: usize = 6;
const ICON_RENDER_PX: u32 = 38;
const SEARCH_BAR_HEIGHT: f32 = 56.0;
const ROW_HEIGHT: f32 = 54.0;
const ROW_GAP: f32 = 2.0;
const ROW_STEP: f32 = ROW_HEIGHT + ROW_GAP;
const CARD_HEIGHT: f32 = 58.0;
const CARD_GAP: f32 = 6.0;
const CARD_STEP: f32 = CARD_HEIGHT + CARD_GAP;

#[derive(Debug, Clone, Copy)]
struct Spring1D {
    pos: f64,
    vel: f64,
    target: f64,
}

impl Spring1D {
    fn new(initial: f64) -> Self {
        Self {
            pos: initial,
            vel: 0.0,
            target: initial,
        }
    }

    fn snap(&mut self, value: f64) {
        self.pos = value;
        self.vel = 0.0;
        self.target = value;
    }

    fn set_target(&mut self, target: f64) {
        self.target = target;
    }

    fn kick(&mut self, impulse: f64) {
        self.vel += impulse;
    }

    fn is_active(&self, settle_disp: f64, settle_vel: f64) -> bool {
        (self.pos - self.target).abs() >= settle_disp || self.vel.abs() >= settle_vel
    }

    /// Advances the damped harmonic oscillator; returns `true` while still moving.
    fn step(&mut self, dt: f64) -> bool {
        self.step_with(dt, 380.0, 22.0, 0.15, 0.5)
    }

    fn step_with(
        &mut self,
        dt: f64,
        stiffness: f64,
        damping: f64,
        settle_disp: f64,
        settle_vel: f64,
    ) -> bool {
        let disp = self.pos - self.target;
        if disp.abs() < settle_disp && self.vel.abs() < settle_vel {
            if (self.pos - self.target).abs() > f64::EPSILON || self.vel != 0.0 {
                self.pos = self.target;
                self.vel = 0.0;
                return true;
            }
            return false;
        }

        // Sub-step for numerical stability at any frame rate
        let substeps = 2;
        let sub_dt = (dt / substeps as f64).min(0.02);
        for _ in 0..substeps {
            let accel = -stiffness * (self.pos - self.target) - damping * self.vel;
            self.vel += accel * sub_dt;
            self.pos += self.vel * sub_dt;
        }
        true
    }
}

/// Built-in `/` launcher command kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    SearchWeb,
    Calc,
    Cmd,
}

#[derive(Debug, Clone, Copy)]
struct CommandSpec {
    kind: CommandKind,
    name: &'static str,
    prefix: &'static str,
    subtitle: &'static str,
    aliases: &'static [&'static str],
    badge_char: char,
    color_index: usize,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        kind: CommandKind::SearchWeb,
        name: "search in web",
        prefix: "/search ",
        subtitle: "Search the web in default browser (/search <query>)",
        aliases: &["search", "web", "google", "search in web"],
        badge_char: 'W',
        color_index: 1,
    },
    CommandSpec {
        kind: CommandKind::Calc,
        name: "calc",
        prefix: "/calc ",
        subtitle: "Evaluate math expression (/calc <expr>)",
        aliases: &["calc", "math", "="],
        badge_char: '=',
        color_index: 2,
    },
    CommandSpec {
        kind: CommandKind::Cmd,
        name: "cmd",
        prefix: "/cmd ",
        subtitle: "Run shell command (/cmd <command>)",
        aliases: &["cmd", "exec", "sh", "run"],
        badge_char: '>',
        color_index: 3,
    },
];

/// Action returned when confirming a launcher item or `/` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherConfirmAction {
    None,
    Close,
    LaunchApp { exec: String, terminal: bool },
    RunShellCommand(String),
    OpenUrl(String),
    CopyText(String),
}

/// Parsed `.desktop` application entry.
#[derive(Debug, Clone)]
pub struct AppEntry {
    pub name: String,
    pub subtitle: String,
    pub exec: String,
    pub icon_name: Option<String>,
    pub terminal: bool,
    pub badge_char: char,
    pub color_index: usize,
}

/// Interactive UI application launcher state.
pub struct LauncherState {
    pub is_open: bool,
    pub is_closing: bool,
    pub query: String,
    pub selected_idx: usize,
    apps: Vec<AppEntry>,
    filtered: Vec<usize>,
    filtered_commands: Vec<usize>,
    icon_index: HashMap<String, (u8, PathBuf)>,
    icon_cache: HashMap<String, Option<(Vec<u8>, u32, u32)>>,
    height_spring: Spring1D,
    gap_spring: Spring1D,
    selection_spring: Spring1D,
    scroll_spring: Spring1D,
    scroll_target: usize,
    scanned: bool,
    revision: u64,
}

impl Default for LauncherState {
    fn default() -> Self {
        Self::new()
    }
}

impl LauncherState {
    pub fn new() -> Self {
        Self {
            is_open: false,
            is_closing: false,
            query: String::new(),
            selected_idx: 0,
            apps: Vec::new(),
            filtered: Vec::new(),
            filtered_commands: (0..COMMANDS.len()).collect(),
            icon_index: HashMap::new(),
            icon_cache: HashMap::new(),
            height_spring: Spring1D::new(SEARCH_BAR_HEIGHT as f64),
            gap_spring: Spring1D::new(6.0),
            selection_spring: Spring1D::new(0.0),
            scroll_spring: Spring1D::new(0.0),
            scroll_target: 0,
            scanned: false,
            revision: 0,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_visible(&self) -> bool {
        self.is_open || self.is_closing
    }

    pub fn is_animating(&self) -> bool {
        self.is_visible()
            && (self.height_spring.is_active(0.15, 0.5)
                || self.gap_spring.is_active(0.15, 0.5)
                || self.selection_spring.is_active(0.002, 0.01)
                || self.scroll_spring.is_active(0.002, 0.01))
    }

    pub fn open(&mut self) {
        if !self.scanned {
            self.rescan();
        }
        let was_closing = self.is_closing;
        self.is_open = true;
        self.is_closing = false;
        self.query.clear();
        self.selected_idx = 0;
        self.scroll_target = 0;
        self.selection_spring.snap(0.0);
        self.scroll_spring.snap(0.0);
        self.refilter();
        self.ensure_visible_icons();
        if !was_closing {
            self.height_spring.snap(SEARCH_BAR_HEIGHT as f64);
            self.gap_spring.snap(12.0);
        }
        self.height_spring.set_target(self.target_panel_height() as f64);
        self.gap_spring.set_target(6.0);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn close(&mut self) {
        if self.is_open {
            self.is_open = false;
            self.is_closing = true;
            self.height_spring.set_target(SEARCH_BAR_HEIGHT as f64);
            self.gap_spring.set_target(12.0);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn toggle(&mut self) {
        if self.is_open {
            self.close();
        } else {
            self.open();
        }
    }

    pub fn rescan(&mut self) {
        self.apps = scan_desktop_entries();
        self.icon_index = scan_icon_index();
        self.icon_cache.clear();
        self.scanned = true;
        self.refilter();
        self.ensure_visible_icons();
    }

    pub fn push_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected_idx = 0;
        self.scroll_target = 0;
        self.selection_spring.snap(0.0);
        self.scroll_spring.snap(0.0);
        self.refilter();
        self.ensure_visible_icons();
        self.trigger_search_spring();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn pop_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected_idx = 0;
            self.scroll_target = 0;
            self.selection_spring.snap(0.0);
            self.scroll_spring.snap(0.0);
            self.refilter();
            self.ensure_visible_icons();
            self.trigger_search_spring();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn clear_query(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.selected_idx = 0;
            self.scroll_target = 0;
            self.selection_spring.snap(0.0);
            self.scroll_spring.snap(0.0);
            self.refilter();
            self.ensure_visible_icons();
            self.trigger_search_spring();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn current_item_count(&self) -> usize {
        if self.is_command_mode() {
            if self.parse_active_command().is_some() {
                1
            } else {
                self.filtered_commands.len()
            }
        } else {
            self.filtered.len()
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.current_item_count();
        if len == 0 {
            self.selected_idx = 0;
            self.scroll_target = 0;
            self.selection_spring.snap(0.0);
            self.scroll_spring.snap(0.0);
            return;
        }
        let next = (self.selected_idx as isize + delta).rem_euclid(len as isize) as usize;
        if next != self.selected_idx {
            let wrapped = (delta > 0 && next < self.selected_idx) || (delta < 0 && next > self.selected_idx);
            self.selected_idx = next;
            if next < self.scroll_target {
                self.scroll_target = next;
            } else if next >= self.scroll_target + MAX_VISIBLE_ITEMS {
                self.scroll_target = next - MAX_VISIBLE_ITEMS + 1;
            }
            self.selection_spring.set_target(self.selected_idx as f64);
            self.scroll_spring.set_target(self.scroll_target as f64);
            if !wrapped {
                self.selection_spring.kick((delta.signum() as f64) * 2.5);
            }
            self.ensure_visible_icons();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn select_visible(&mut self, idx: usize) {
        let len = self.current_item_count();
        if idx < len && idx != self.selected_idx {
            self.selected_idx = idx;
            if idx < self.scroll_target {
                self.scroll_target = idx;
            } else if idx >= self.scroll_target + MAX_VISIBLE_ITEMS {
                self.scroll_target = idx - MAX_VISIBLE_ITEMS + 1;
            }
            self.selection_spring.set_target(self.selected_idx as f64);
            self.scroll_spring.set_target(self.scroll_target as f64);
            self.ensure_visible_icons();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn confirm_selected(&mut self) -> LauncherConfirmAction {
        if self.is_command_mode() {
            if let Some((spec, arg)) = self.parse_active_command() {
                let arg = arg.trim();
                return match spec.kind {
                    CommandKind::SearchWeb => {
                        if arg.is_empty() {
                            LauncherConfirmAction::None
                        } else {
                            let url = format!(
                                "https://www.google.com/search?q={}",
                                url_encode(arg)
                            );
                            LauncherConfirmAction::OpenUrl(url)
                        }
                    }
                    CommandKind::Cmd => {
                        if arg.is_empty() {
                            LauncherConfirmAction::None
                        } else {
                            LauncherConfirmAction::RunShellCommand(arg.to_string())
                        }
                    }
                    CommandKind::Calc => {
                        if arg.is_empty() {
                            LauncherConfirmAction::None
                        } else if let Ok(val) = eval_math_expr(arg) {
                            LauncherConfirmAction::CopyText(format_calc_result(val))
                        } else {
                            LauncherConfirmAction::None
                        }
                    }
                };
            }

            if let Some(&cmd_idx) = self.filtered_commands.get(self.selected_idx) {
                let spec = COMMANDS[cmd_idx];
                self.query = spec.prefix.to_string();
                self.selected_idx = 0;
                self.scroll_target = 0;
                self.selection_spring.snap(0.0);
                self.scroll_spring.snap(0.0);
                self.refilter();
                self.trigger_search_spring();
                self.revision = self.revision.wrapping_add(1);
                return LauncherConfirmAction::None;
            }
            return LauncherConfirmAction::Close;
        }

        if let Some(app) = self.selected_app() {
            LauncherConfirmAction::LaunchApp {
                exec: app.exec.clone(),
                terminal: app.terminal,
            }
        } else {
            LauncherConfirmAction::Close
        }
    }

    pub fn confirm_visible(&mut self, idx: usize) -> LauncherConfirmAction {
        let len = self.current_item_count();
        if idx >= len {
            return LauncherConfirmAction::None;
        }
        self.selected_idx = idx;
        self.confirm_selected()
    }

    pub fn selected_app(&self) -> Option<&AppEntry> {
        if self.is_command_mode() {
            return None;
        }
        self.filtered
            .get(self.selected_idx)
            .and_then(|&idx| self.apps.get(idx))
    }

    /// Advances spring animations while the launcher is open or closing.
    pub fn tick(&mut self, dt: f64, anim_enabled: bool) {
        if !self.is_visible() {
            return;
        }
        if !anim_enabled {
            if self.is_closing {
                self.is_closing = false;
                self.query.clear();
                self.selected_idx = 0;
                self.scroll_target = 0;
                self.selection_spring.snap(0.0);
                self.scroll_spring.snap(0.0);
                self.height_spring.snap(SEARCH_BAR_HEIGHT as f64);
                self.gap_spring.snap(12.0);
                self.revision = self.revision.wrapping_add(1);
                return;
            }
            let target_h = self.target_panel_height() as f64;
            let changed = (self.height_spring.pos - target_h).abs() > 0.1
                || (self.gap_spring.pos - 6.0).abs() > 0.1
                || (self.selection_spring.pos - self.selected_idx as f64).abs() > 0.01
                || (self.scroll_spring.pos - self.scroll_target as f64).abs() > 0.01;
            self.height_spring.snap(target_h);
            self.gap_spring.snap(6.0);
            self.selection_spring.snap(self.selected_idx as f64);
            self.scroll_spring.snap(self.scroll_target as f64);
            if changed {
                self.revision = self.revision.wrapping_add(1);
            }
            return;
        }

        let moved_h = self.height_spring.step(dt);
        let moved_g = self.gap_spring.step(dt);
        let moved_sel = self.selection_spring.step_with(dt, 340.0, 20.0, 0.002, 0.01);
        let moved_scr = self.scroll_spring.step_with(dt, 320.0, 21.0, 0.002, 0.01);
        if self.is_closing && self.height_spring.pos <= SEARCH_BAR_HEIGHT as f64 + 1.0 {
            self.is_closing = false;
            self.query.clear();
            self.selected_idx = 0;
            self.scroll_target = 0;
            self.selection_spring.snap(0.0);
            self.scroll_spring.snap(0.0);
            self.height_spring.snap(SEARCH_BAR_HEIGHT as f64);
            self.gap_spring.snap(12.0);
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if moved_h || moved_g || moved_sel || moved_scr {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn is_command_mode(&self) -> bool {
        self.query.starts_with('/')
    }

    fn is_search_mode(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn parse_active_command(&self) -> Option<(CommandSpec, &str)> {
        let rest = self.query.strip_prefix('/')?;
        let (cmd_word, arg) = rest.split_once(char::is_whitespace)?;
        let lower = cmd_word.to_ascii_lowercase();
        let spec = COMMANDS
            .iter()
            .find(|c| c.aliases.iter().any(|a| *a == lower))?;
        Some((*spec, arg))
    }

    fn target_panel_height(&self) -> f32 {
        let visible_count = self.current_item_count().min(MAX_VISIBLE_ITEMS);
        if self.is_search_mode() {
            let count = visible_count.max(1);
            let cards_h = count as f32 * CARD_HEIGHT + (count.saturating_sub(1)) as f32 * CARD_GAP;
            SEARCH_BAR_HEIGHT + CARD_GAP + cards_h
        } else {
            let rows_h = if self.filtered.is_empty() {
                ROW_HEIGHT
            } else {
                visible_count as f32 * ROW_HEIGHT
                    + (visible_count.saturating_sub(1)) as f32 * ROW_GAP
            };
            SEARCH_BAR_HEIGHT + 6.0 + 24.0 + rows_h
        }
    }

    fn trigger_search_spring(&mut self) {
        self.height_spring
            .set_target(self.target_panel_height() as f64);
        self.gap_spring.set_target(6.0);
        self.gap_spring.kick(120.0);
    }

    fn refilter(&mut self) {
        if self.is_command_mode() {
            let rest = self.query.strip_prefix('/').unwrap_or("").trim().to_ascii_lowercase();
            if rest.is_empty() {
                self.filtered_commands = (0..COMMANDS.len()).collect();
            } else if let Some((spec, _)) = self.parse_active_command() {
                self.filtered_commands = COMMANDS
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.kind == spec.kind)
                    .map(|(i, _)| i)
                    .collect();
            } else {
                self.filtered_commands = COMMANDS
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        c.name.contains(&rest)
                            || c.aliases.iter().any(|a| a.starts_with(&rest))
                    })
                    .map(|(i, _)| i)
                    .collect();
            }
            if self.selected_idx >= self.current_item_count() {
                self.selected_idx = 0;
            }
            return;
        }

        let q = self.query.trim().to_ascii_lowercase();
        if q.is_empty() {
            self.filtered = (0..self.apps.len()).collect();
            return;
        }

        let mut prefix_matches = Vec::new();
        let mut substring_matches = Vec::new();
        for (idx, app) in self.apps.iter().enumerate() {
            let lower = app.name.to_ascii_lowercase();
            let sub_lower = app.subtitle.to_ascii_lowercase();
            if lower.starts_with(&q) {
                prefix_matches.push(idx);
            } else if lower.contains(&q) || sub_lower.contains(&q) {
                substring_matches.push(idx);
            }
        }
        prefix_matches.extend(substring_matches);
        self.filtered = prefix_matches;
        if self.selected_idx >= self.filtered.len() {
            self.selected_idx = 0;
        }
    }

    fn ensure_visible_icons(&mut self) {
        if self.is_command_mode() {
            return;
        }
        let min_start = (self.scroll_spring.pos.floor() as isize)
            .min(self.scroll_target as isize)
            .max(0) as usize;
        let max_end = (self.scroll_spring.pos.ceil() as usize)
            .max(self.scroll_target)
            .saturating_add(MAX_VISIBLE_ITEMS + 2);
        let icon_names: Vec<String> = self
            .filtered
            .iter()
            .skip(min_start)
            .take(max_end.saturating_sub(min_start))
            .filter_map(|&idx| self.apps.get(idx)?.icon_name.clone())
            .collect();

        for icon_name in icon_names {
            if self.icon_cache.contains_key(&icon_name) {
                continue;
            }
            let decoded = resolve_icon_path(&icon_name, &self.icon_index)
                .and_then(|path| decode_icon_rgba(&path, ICON_RENDER_PX));
            self.icon_cache.insert(icon_name, decoded);
        }
    }

    fn make_app_icon(&self, app: &AppEntry, fallback_color: [u8; 4]) -> UiNode {
        let mut node = UiNode::icon(38.0, app.badge_char, fallback_color);
        if let Some(ref icon_name) = app.icon_name {
            if let Some(Some((pixels, w, h))) = self.icon_cache.get(icon_name) {
                node = node.rgba_pixels(pixels.clone(), *w, *h);
            }
        }
        node
    }

    /// Builds the centered Material Design 3 Search View launcher panel.
    pub fn build_panel(&self, theme: &M3Theme, style: &ResolvedShellStyle) -> UiPanel {
        let opacity = style.opacity.clamp(0.0, 1.0);
        let corner_radius = style.corner_radius.max(0.0);
        let search_line = if self.query.is_empty() {
            "Search applications...".to_string()
        } else {
            format!("{}|", self.query)
        };
        let search_color = if self.query.is_empty() {
            theme.on_surface_variant
        } else {
            theme.on_surface
        };

        let search_bar = UiNode::card()
            .padding_x(18.0)
            .padding_y(16.0)
            .gap(14.0)
            .corner_radius(corner_radius)
            .bg_color(scale_alpha(theme.surface_container_high, opacity))
            .border_color([0, 0, 0, 0])
            .child(
                UiNode::text("←")
                    .font_size(18.0)
                    .color(theme.on_surface_variant)
                    .interactive_id("back"),
            )
            .child(
                UiNode::text(search_line)
                    .font_size(15.5)
                    .color(search_color),
            )
            .child(UiNode::spacer())
            .child(
                UiNode::text("×")
                    .font_size(20.0)
                    .color(theme.on_surface_variant)
                    .interactive_id("clear"),
            );

        let tonal_palette = [
            theme.surface_container_highest,
            theme.primary_container,
            theme.secondary_container,
            theme.tertiary_container,
        ];

        let animated_gap = (self.gap_spring.pos as f32).clamp(2.0, 18.0);
        let mut root_col = UiNode::column()
            .padding_x(0.0)
            .padding_y(0.0)
            .gap(if self.is_search_mode() { animated_gap } else { 6.0 })
            .child(search_bar);

        if self.is_command_mode() {
            if let Some((spec, arg)) = self.parse_active_command() {
                let arg_trimmed = arg.trim();
                let (title, subtitle) = match spec.kind {
                    CommandKind::SearchWeb => {
                        if arg_trimmed.is_empty() {
                            (
                                "search in web".to_string(),
                                "Type query and press Enter to search in browser".to_string(),
                            )
                        } else {
                            (
                                format!("search in web: {}", truncate_str(arg_trimmed, 26)),
                                "Press Enter to open Google search".to_string(),
                            )
                        }
                    }
                    CommandKind::Calc => {
                        if arg_trimmed.is_empty() {
                            (
                                "calc".to_string(),
                                "Type math expression (e.g. 2 + 2 * 5)".to_string(),
                            )
                        } else {
                            match eval_math_expr(arg_trimmed) {
                                Ok(val) => (
                                    format!("= {}", format_calc_result(val)),
                                    format!("{}  •  Press Enter to copy", truncate_str(arg_trimmed, 30)),
                                ),
                                Err(_) => (
                                    format!("calc: {}", truncate_str(arg_trimmed, 30)),
                                    "Enter a valid math expression".to_string(),
                                ),
                            }
                        }
                    }
                    CommandKind::Cmd => {
                        if arg_trimmed.is_empty() {
                            (
                                "cmd".to_string(),
                                "Type shell command and press Enter to run".to_string(),
                            )
                        } else {
                            (
                                format!("$ {}", truncate_str(arg_trimmed, 34)),
                                "Press Enter to run shell command".to_string(),
                            )
                        }
                    }
                };

                let icon_color = theme.primary_container;
                let text_col = UiNode::column()
                    .gap(2.0)
                    .child(
                        UiNode::text(title)
                            .font_size(14.5)
                            .color(theme.on_secondary_container),
                    )
                    .child(
                        UiNode::text(subtitle)
                            .font_size(12.0)
                            .color(theme.on_secondary_container),
                    );

                let card = UiNode::card()
                    .padding_x(14.0)
                    .padding_y(10.0)
                    .gap(14.0)
                    .corner_radius(corner_radius)
                    .bg_color(scale_alpha(theme.secondary_container, opacity))
                    .border_color([0, 0, 0, 0])
                    .interactive_id("app:0")
                    .child(UiNode::icon(38.0, spec.badge_char, icon_color))
                    .child(text_col);

                root_col = root_col.child(card);
            } else if self.filtered_commands.is_empty() {
                root_col = root_col.child(
                    UiNode::card()
                        .padding_x(16.0)
                        .padding_y(18.0)
                        .corner_radius(corner_radius)
                        .bg_color(scale_alpha(theme.surface_container_high, opacity))
                        .border_color([0, 0, 0, 0])
                        .child(
                            UiNode::text("No matching commands")
                                .font_size(14.0)
                                .color(theme.on_surface_variant),
                        ),
                );
            } else {
                let count = self.filtered_commands.len().min(MAX_VISIBLE_ITEMS).max(1);
                let viewport_h =
                    count as f32 * CARD_HEIGHT + (count.saturating_sub(1)) as f32 * CARD_GAP;
                let mut scroll = UiNode::scroll_area(viewport_h)
                    .padding_x(0.0)
                    .padding_y(0.0)
                    .gap(CARD_GAP)
                    .scroll_y((self.scroll_spring.pos as f32) * CARD_STEP);

                for (vis_idx, &cmd_idx) in self.filtered_commands.iter().enumerate() {
                    let spec = COMMANDS[cmd_idx];
                    let weight =
                        (1.0 - (vis_idx as f64 - self.selection_spring.pos).abs()).clamp(0.0, 1.0)
                            as f32;
                    let bg_color =
                        lerp_color(theme.surface_container_high, theme.secondary_container, weight);
                    let title_color =
                        lerp_color(theme.on_surface, theme.on_secondary_container, weight);
                    let sub_color = lerp_color(
                        theme.on_surface_variant,
                        theme.on_secondary_container,
                        weight,
                    );
                    let icon_color = lerp_color(
                        tonal_palette[spec.color_index % tonal_palette.len()],
                        theme.primary_container,
                        weight,
                    );

                    let text_col = UiNode::column()
                        .gap(2.0)
                        .child(
                            UiNode::text(spec.name)
                                .font_size(14.5)
                                .color(title_color),
                        )
                        .child(
                            UiNode::text(spec.subtitle)
                                .font_size(12.0)
                                .color(sub_color),
                        );

                    let card = UiNode::card()
                        .padding_x(14.0)
                        .padding_y(10.0)
                        .gap(14.0)
                        .corner_radius(corner_radius)
                        .bg_color(scale_alpha(bg_color, opacity))
                        .border_color([0, 0, 0, 0])
                        .interactive_id(format!("app:{vis_idx}"))
                        .child(UiNode::icon(38.0, spec.badge_char, icon_color))
                        .child(text_col);

                    scroll = scroll.child(card);
                }

                root_col = root_col.child(scroll);
            }
        } else if self.is_search_mode() {
            if self.filtered.is_empty() {
                root_col = root_col.child(
                    UiNode::card()
                        .padding_x(16.0)
                        .padding_y(18.0)
                        .corner_radius(corner_radius)
                        .bg_color(scale_alpha(theme.surface_container_high, opacity))
                        .border_color([0, 0, 0, 0])
                        .child(
                            UiNode::text("No matching applications")
                                .font_size(14.0)
                                .color(theme.on_surface_variant),
                        ),
                );
            } else {
                let count = self.filtered.len().min(MAX_VISIBLE_ITEMS).max(1);
                let viewport_h =
                    count as f32 * CARD_HEIGHT + (count.saturating_sub(1)) as f32 * CARD_GAP;
                let mut scroll = UiNode::scroll_area(viewport_h)
                    .padding_x(0.0)
                    .padding_y(0.0)
                    .gap(CARD_GAP)
                    .scroll_y((self.scroll_spring.pos as f32) * CARD_STEP);

                for (vis_idx, &app_idx) in self.filtered.iter().enumerate() {
                    let app = &self.apps[app_idx];
                    let weight =
                        (1.0 - (vis_idx as f64 - self.selection_spring.pos).abs()).clamp(0.0, 1.0)
                            as f32;

                    let bg_color =
                        lerp_color(theme.surface_container_high, theme.secondary_container, weight);
                    let title_color =
                        lerp_color(theme.on_surface, theme.on_secondary_container, weight);
                    let sub_color = lerp_color(
                        theme.on_surface_variant,
                        theme.on_secondary_container,
                        weight,
                    );
                    let icon_color = lerp_color(
                        tonal_palette[app.color_index % tonal_palette.len()],
                        theme.primary_container,
                        weight,
                    );

                    let text_col = UiNode::column()
                        .gap(2.0)
                        .child(
                            UiNode::text(truncate_str(&app.name, 38))
                                .font_size(14.5)
                                .color(title_color),
                        )
                        .child(
                            UiNode::text(truncate_str(&app.subtitle, 48))
                                .font_size(12.0)
                                .color(sub_color),
                        );

                    let card = UiNode::card()
                        .padding_x(14.0)
                        .padding_y(10.0)
                        .gap(14.0)
                        .corner_radius(corner_radius)
                        .bg_color(scale_alpha(bg_color, opacity))
                        .border_color([0, 0, 0, 0])
                        .interactive_id(format!("app:{vis_idx}"))
                        .child(self.make_app_icon(app, icon_color))
                        .child(text_col);

                    scroll = scroll.child(card);
                }

                root_col = root_col.child(scroll);
            }
        } else {
            let visible_count = self.filtered.len().min(MAX_VISIBLE_ITEMS);
            let rows_h = if self.filtered.is_empty() {
                ROW_HEIGHT
            } else {
                visible_count as f32 * ROW_HEIGHT
                    + (visible_count.saturating_sub(1)) as f32 * ROW_GAP
            };
            let mut results_scroll = UiNode::scroll_area(rows_h + 4.0)
                .padding_x(4.0)
                .padding_y(2.0)
                .gap(ROW_GAP)
                .scroll_y((self.scroll_spring.pos as f32) * ROW_STEP);

            if !self.filtered.is_empty() {
                results_scroll = results_scroll.highlight(
                    (self.selection_spring.pos as f32) * ROW_STEP,
                    ROW_HEIGHT,
                    14.0,
                    theme.secondary_container,
                );
            }

            if self.filtered.is_empty() {
                results_scroll = results_scroll.child(
                    UiNode::card()
                        .padding_x(14.0)
                        .padding_y(16.0)
                        .corner_radius(14.0)
                        .bg_color([0, 0, 0, 0])
                        .border_color([0, 0, 0, 0])
                        .child(
                            UiNode::text("No matching applications")
                                .font_size(14.0)
                                .color(theme.on_surface_variant),
                        ),
                );
            } else {
                for (vis_idx, &app_idx) in self.filtered.iter().enumerate() {
                    let app = &self.apps[app_idx];
                    let weight =
                        (1.0 - (vis_idx as f64 - self.selection_spring.pos).abs()).clamp(0.0, 1.0)
                            as f32;

                    let title_color =
                        lerp_color(theme.on_surface, theme.on_secondary_container, weight);
                    let sub_color = lerp_color(
                        theme.on_surface_variant,
                        theme.on_secondary_container,
                        weight,
                    );
                    let icon_color = lerp_color(
                        tonal_palette[app.color_index % tonal_palette.len()],
                        theme.primary_container,
                        weight,
                    );

                    let text_col = UiNode::column()
                        .gap(2.0)
                        .child(
                            UiNode::text(truncate_str(&app.name, 38))
                                .font_size(14.5)
                                .color(title_color),
                        )
                        .child(
                            UiNode::text(truncate_str(&app.subtitle, 48))
                                .font_size(12.0)
                                .color(sub_color),
                        );

                    let row_card = UiNode::card()
                        .padding_x(12.0)
                        .padding_y(8.0)
                        .gap(14.0)
                        .corner_radius(14.0)
                        .bg_color([0, 0, 0, 0])
                        .border_color([0, 0, 0, 0])
                        .interactive_id(format!("app:{vis_idx}"))
                        .child(self.make_app_icon(app, icon_color))
                        .child(text_col);

                    results_scroll = results_scroll.child(row_card);
                }
            }

            let results_card = UiNode::card()
                .padding_x(8.0)
                .padding_y(10.0)
                .gap(0.0)
                .corner_radius(corner_radius)
                .bg_color(scale_alpha(theme.surface_container_high, opacity))
                .border_color([0, 0, 0, 0])
                .child(results_scroll);

            root_col = root_col.child(results_card);
        }

        let panel_h = (self.height_spring.pos as f32).max(SEARCH_BAR_HEIGHT);

        UiPanel::new("launcher")
            .anchor(Anchor::Center)
            .width(480.0)
            .height(panel_h)
            .corner_radius(0.0)
            .bg_color([0, 0, 0, 0])
            .border_color([0, 0, 0, 0])
            .border_width(0.0)
            .shadow(0.0, 0.0, [0.0, 0.0])
            .child(root_col)
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/share"));
        dirs.push(home.join(".nix-profile/share"));
    }
    if let Some(user) = env::var_os("USER") {
        dirs.push(
            PathBuf::from("/etc/profiles/per-user")
                .join(user)
                .join("share"),
        );
    }
    dirs.push(PathBuf::from("/run/current-system/sw/share"));
    dirs.push(PathBuf::from("/usr/local/share"));
    dirs.push(PathBuf::from("/usr/share"));

    if let Some(xdg_dirs) = env::var_os("XDG_DATA_DIRS") {
        for base in env::split_paths(&xdg_dirs) {
            dirs.push(base);
        }
    }
    dirs
}

fn scan_desktop_entries() -> Vec<AppEntry> {
    let dirs: Vec<PathBuf> = xdg_data_dirs()
        .into_iter()
        .map(|d| d.join("applications"))
        .collect();

    let mut seen_names = HashSet::new();
    let mut entries = Vec::new();

    for dir in dirs {
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read_dir.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Some(entry) = parse_desktop_file(&path) {
                let key = entry.name.to_ascii_lowercase();
                if seen_names.insert(key) {
                    entries.push(entry);
                }
            }
        }
    }

    entries.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    entries
}

fn parse_desktop_file(path: &Path) -> Option<AppEntry> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_desktop_entry = false;
    let mut is_app = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut terminal = false;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut generic_name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon_name: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "Type" => is_app = val == "Application",
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "Terminal" => terminal = val.eq_ignore_ascii_case("true"),
            "Name" if name.is_none() => name = Some(val.to_string()),
            "Comment" if comment.is_none() => comment = Some(val.to_string()),
            "GenericName" if generic_name.is_none() => generic_name = Some(val.to_string()),
            "Exec" if exec.is_none() => exec = Some(clean_exec(val)),
            "Icon" if icon_name.is_none() && !val.is_empty() => icon_name = Some(val.to_string()),
            _ => {}
        }
    }

    if !is_app || no_display || hidden {
        return None;
    }
    let name = name?;
    let exec = exec?;
    if name.is_empty() || exec.is_empty() {
        return None;
    }

    let subtitle = comment
        .or(generic_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| exec.split_whitespace().next().unwrap_or(&exec).to_string());

    let badge_char = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('A')
        .to_ascii_uppercase();
    let hash = name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));

    Some(AppEntry {
        name,
        subtitle,
        exec,
        icon_name,
        terminal,
        badge_char,
        color_index: hash,
    })
}

fn clean_exec(raw: &str) -> String {
    raw.split_whitespace()
        .filter(|tok| {
            !matches!(
                *tok,
                "%u" | "%U" | "%f" | "%F" | "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn scan_icon_index() -> HashMap<String, (u8, PathBuf)> {
    let mut index: HashMap<String, (u8, PathBuf)> = HashMap::new();
    let mut icon_roots = Vec::new();
    if let Some(home) = env::var_os("HOME") {
        icon_roots.push(PathBuf::from(home).join(".icons"));
    }
    for data_dir in xdg_data_dirs() {
        icon_roots.push(data_dir.join("icons"));
    }

    let size_tiers: &[(&str, u8)] = &[
        ("scalable", 0),
        ("128x128", 1),
        ("256x256", 1),
        ("64x64", 1),
        ("48x48", 2),
        ("32x32", 4),
    ];

    for root in icon_roots {
        let Ok(themes) = fs::read_dir(&root) else {
            continue;
        };
        for theme_entry in themes.flatten() {
            let theme_path = theme_entry.path();
            if !theme_path.is_dir() {
                continue;
            }
            let theme_name = theme_entry.file_name();
            let is_hicolor = theme_name == "hicolor";
            let theme_penalty: u8 = if is_hicolor { 0 } else { 2 };

            for &(size_dir, base_prio) in size_tiers {
                let apps_dir = theme_path.join(size_dir).join("apps");
                index_icon_dir(&apps_dir, base_prio + theme_penalty, &mut index);
                let apps_alt = theme_path.join("apps").join(size_dir);
                index_icon_dir(&apps_alt, base_prio + theme_penalty, &mut index);
            }
        }
    }

    for data_dir in xdg_data_dirs() {
        index_icon_dir(&data_dir.join("pixmaps"), 6, &mut index);
    }

    index
}

fn index_icon_dir(dir: &Path, priority: u8, index: &mut HashMap<String, (u8, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        let is_supported = matches!(ext.as_deref(), Some("svg" | "png"));
        if !is_supported {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let key = stem.to_string();
        let svg_bonus = if ext.as_deref() == Some("svg") { 0 } else { 1 };
        let prio = priority.saturating_mul(2).saturating_add(svg_bonus);
        match index.get(&key) {
            Some((existing_prio, _)) if *existing_prio <= prio => {}
            _ => {
                index.insert(key, (prio, path));
            }
        }
    }
}

fn resolve_icon_path(icon_name: &str, index: &HashMap<String, (u8, PathBuf)>) -> Option<PathBuf> {
    let as_path = Path::new(icon_name);
    if as_path.is_absolute() && as_path.is_file() {
        return Some(as_path.to_path_buf());
    }
    if let Some((_, p)) = index.get(icon_name) {
        return Some(p.clone());
    }
    let stem = Path::new(icon_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(icon_name);
    index.get(stem).map(|(_, p)| p.clone())
}

fn decode_icon_rgba(path: &Path, target_size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("svg") => decode_svg_rgba(path, target_size),
        Some("png") => decode_png_rgba(path, target_size),
        _ => None,
    }
}

fn decode_svg_rgba(path: &Path, target_size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = fs::read(path).ok()?;
    let opt = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_data(&bytes, &opt, &resolvers).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_size, target_size)?;
    let svg_size = tree.size();
    let scale = (target_size as f32 / svg_size.width().max(1.0))
        .min(target_size as f32 / svg_size.height().max(1.0));
    let tx = (target_size as f32 - svg_size.width() * scale) * 0.5;
    let ty = (target_size as f32 - svg_size.height() * scale) * 0.5;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // Unpremultiply tiny-skia RGBA to straight RGBA8 for draw_rgba_icon.
    let mut rgba = pixmap.take();
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            px[0] = ((px[0] as f32 / af).min(255.0)).round() as u8;
            px[1] = ((px[1] as f32 / af).min(255.0)).round() as u8;
            px[2] = ((px[2] as f32 / af).min(255.0)).round() as u8;
        }
    }
    Some((rgba, target_size, target_size))
}

fn decode_png_rgba(path: &Path, target_size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let file = fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let src = &buf[..info.buffer_size()];
    let w = info.width;
    let h = info.height;
    if w == 0 || h == 0 {
        return None;
    }

    let rgba = match info.color_type {
        png::ColorType::Rgba => src.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for c in src.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for c in src.chunks_exact(2) {
                out.extend_from_slice(&[c[0], c[0], c[0], c[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for &g in src {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return None,
    };

    if w == target_size && h == target_size {
        Some((rgba, w, h))
    } else {
        Some((
            resample_rgba_bilinear(&rgba, w, h, target_size, target_size),
            target_size,
            target_size,
        ))
    }
}

fn resample_rgba_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for dx in 0..dw {
            let sx = ((dx as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;

            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let di = ((dy * dw + dx) * 4) as usize;

            for c in 0..4 {
                let v0 = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                let v1 = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                dst[di + c] = (v0 * (1.0 - fy) + v1 * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn format_calc_result(val: f64) -> String {
    if (val - val.round()).abs() < 1e-10 && val.abs() < 1e15 {
        format!("{}", val.round() as i64)
    } else {
        let s = format!("{:.8}", val);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn eval_math_expr(input: &str) -> Result<f64, ()> {
    let bytes = input.as_bytes();
    let mut pos = 0;
    let val = parse_add_sub(bytes, &mut pos)?;
    skip_ws(bytes, &mut pos);
    if pos != bytes.len() || !val.is_finite() {
        return Err(());
    }
    Ok(val)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_add_sub(bytes: &[u8], pos: &mut usize) -> Result<f64, ()> {
    let mut left = parse_mul_div(bytes, pos)?;
    loop {
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            break;
        }
        match bytes[*pos] {
            b'+' => {
                *pos += 1;
                left += parse_mul_div(bytes, pos)?;
            }
            b'-' => {
                *pos += 1;
                left -= parse_mul_div(bytes, pos)?;
            }
            _ => break,
        }
    }
    Ok(left)
}

fn parse_mul_div(bytes: &[u8], pos: &mut usize) -> Result<f64, ()> {
    let mut left = parse_pow(bytes, pos)?;
    loop {
        skip_ws(bytes, pos);
        if *pos >= bytes.len() {
            break;
        }
        match bytes[*pos] {
            b'*' => {
                *pos += 1;
                left *= parse_pow(bytes, pos)?;
            }
            b'/' => {
                *pos += 1;
                let rhs = parse_pow(bytes, pos)?;
                if rhs == 0.0 {
                    return Err(());
                }
                left /= rhs;
            }
            b'%' => {
                *pos += 1;
                let rhs = parse_pow(bytes, pos)?;
                if rhs == 0.0 {
                    return Err(());
                }
                left %= rhs;
            }
            _ => break,
        }
    }
    Ok(left)
}

fn parse_pow(bytes: &[u8], pos: &mut usize) -> Result<f64, ()> {
    let base = parse_unary(bytes, pos)?;
    skip_ws(bytes, pos);
    if *pos < bytes.len() && bytes[*pos] == b'^' {
        *pos += 1;
        let exp = parse_pow(bytes, pos)?;
        return Ok(base.powf(exp));
    }
    Ok(base)
}

fn parse_unary(bytes: &[u8], pos: &mut usize) -> Result<f64, ()> {
    skip_ws(bytes, pos);
    if *pos >= bytes.len() {
        return Err(());
    }
    match bytes[*pos] {
        b'+' => {
            *pos += 1;
            parse_unary(bytes, pos)
        }
        b'-' => {
            *pos += 1;
            Ok(-parse_unary(bytes, pos)?)
        }
        _ => parse_primary(bytes, pos),
    }
}

fn parse_primary(bytes: &[u8], pos: &mut usize) -> Result<f64, ()> {
    skip_ws(bytes, pos);
    if *pos >= bytes.len() {
        return Err(());
    }
    if bytes[*pos] == b'(' {
        *pos += 1;
        let val = parse_add_sub(bytes, pos)?;
        skip_ws(bytes, pos);
        if *pos >= bytes.len() || bytes[*pos] != b')' {
            return Err(());
        }
        *pos += 1;
        return Ok(val);
    }

    let start = *pos;
    let mut saw_digit = false;
    let mut saw_dot = false;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b.is_ascii_digit() {
            saw_digit = true;
            *pos += 1;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
            *pos += 1;
        } else {
            break;
        }
    }
    if saw_digit {
        let s = std::str::from_utf8(&bytes[start..*pos]).map_err(|_| ())?;
        return s.parse::<f64>().map_err(|_| ());
    }

    // Named constants / functions
    let ident_start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_alphabetic() {
        *pos += 1;
    }
    if *pos > ident_start {
        let ident = std::str::from_utf8(&bytes[ident_start..*pos])
            .map_err(|_| ())?
            .to_ascii_lowercase();
        if ident == "pi" {
            return Ok(std::f64::consts::PI);
        } else if ident == "e" {
            return Ok(std::f64::consts::E);
        } else if ident == "sqrt" {
            skip_ws(bytes, pos);
            if *pos < bytes.len() && bytes[*pos] == b'(' {
                *pos += 1;
                let arg = parse_add_sub(bytes, pos)?;
                skip_ws(bytes, pos);
                if *pos >= bytes.len() || bytes[*pos] != b')' || arg < 0.0 {
                    return Err(());
                }
                *pos += 1;
                return Ok(arg.sqrt());
            }
        }
    }
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_evaluates_expressions() {
        assert_eq!(eval_math_expr("2 + 2 * 5").unwrap(), 12.0);
        assert_eq!(eval_math_expr("(2 + 2) * 5").unwrap(), 20.0);
        assert_eq!(eval_math_expr("-3 + 10 / 2").unwrap(), 2.0);
        assert_eq!(eval_math_expr("2 ^ 3 ^ 2").unwrap(), 512.0);
        assert_eq!(eval_math_expr("sqrt(16) + 1").unwrap(), 5.0);
        assert!(eval_math_expr("1 / 0").is_err());
    }

    #[test]
    fn slash_commands_filter_and_confirm() {
        let mut st = LauncherState::new();
        st.is_open = true;
        st.push_char('/');
        assert_eq!(st.filtered_commands.len(), 3);
        assert_eq!(COMMANDS[st.filtered_commands[0]].name, "search in web");
        assert_eq!(COMMANDS[st.filtered_commands[1]].name, "calc");
        assert_eq!(COMMANDS[st.filtered_commands[2]].name, "cmd");

        // Confirming `search in web` autocompletes `/search `
        assert_eq!(st.confirm_selected(), LauncherConfirmAction::None);
        assert_eq!(st.query, "/search ");

        for ch in "rust wayland".chars() {
            st.push_char(ch);
        }
        assert_eq!(
            st.confirm_selected(),
            LauncherConfirmAction::OpenUrl(
                "https://www.google.com/search?q=rust+wayland".to_string()
            )
        );
    }
}
