use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
};

use horizon_glass::{Anchor, GlassNode, GlassPanel, M3Theme};

const MAX_VISIBLE_ITEMS: usize = 6;
const ICON_RENDER_PX: u32 = 38;
const SEARCH_BAR_HEIGHT: f32 = 56.0;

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

    /// Advances the damped harmonic oscillator; returns `true` while still moving.
    fn step(&mut self, dt: f64) -> bool {
        const STIFFNESS: f64 = 380.0;
        const DAMPING: f64 = 22.0;

        let disp = self.pos - self.target;
        if disp.abs() < 0.15 && self.vel.abs() < 0.5 {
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
            let accel = -STIFFNESS * (self.pos - self.target) - DAMPING * self.vel;
            self.vel += accel * sub_dt;
            self.pos += self.vel * sub_dt;
        }
        true
    }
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

/// Interactive glass application launcher state.
pub struct LauncherState {
    pub is_open: bool,
    pub is_closing: bool,
    pub query: String,
    pub selected_idx: usize,
    apps: Vec<AppEntry>,
    filtered: Vec<usize>,
    icon_index: HashMap<String, (u8, PathBuf)>,
    icon_cache: HashMap<String, Option<(Vec<u8>, u32, u32)>>,
    height_spring: Spring1D,
    gap_spring: Spring1D,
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
            icon_index: HashMap::new(),
            icon_cache: HashMap::new(),
            height_spring: Spring1D::new(SEARCH_BAR_HEIGHT as f64),
            gap_spring: Spring1D::new(6.0),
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
            && ((self.height_spring.pos - self.height_spring.target).abs() >= 0.15
                || self.height_spring.vel.abs() >= 0.5
                || (self.gap_spring.pos - self.gap_spring.target).abs() >= 0.15
                || self.gap_spring.vel.abs() >= 0.5)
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
        self.refilter();
        self.ensure_visible_icons();
        self.trigger_search_spring();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn pop_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected_idx = 0;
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
            self.refilter();
            self.ensure_visible_icons();
            self.trigger_search_spring();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.filtered.is_empty() {
            self.selected_idx = 0;
            return;
        }
        let len = self.filtered.len() as isize;
        let next = (self.selected_idx as isize + delta).rem_euclid(len) as usize;
        if next != self.selected_idx {
            self.selected_idx = next;
            self.ensure_visible_icons();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn select_visible(&mut self, vis_idx: usize) {
        let target = self.scroll_offset() + vis_idx;
        if target < self.filtered.len() && target != self.selected_idx {
            self.selected_idx = target;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn selected_app(&self) -> Option<&AppEntry> {
        self.filtered
            .get(self.selected_idx)
            .and_then(|&idx| self.apps.get(idx))
    }

    pub fn visible_app(&self, vis_idx: usize) -> Option<&AppEntry> {
        let start = self.scroll_offset();
        self.filtered
            .get(start + vis_idx)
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
                self.height_spring.snap(SEARCH_BAR_HEIGHT as f64);
                self.gap_spring.snap(12.0);
                self.revision = self.revision.wrapping_add(1);
                return;
            }
            let target_h = self.target_panel_height() as f64;
            let changed = (self.height_spring.pos - target_h).abs() > 0.1
                || (self.gap_spring.pos - 6.0).abs() > 0.1;
            self.height_spring.snap(target_h);
            self.gap_spring.snap(6.0);
            if changed {
                self.revision = self.revision.wrapping_add(1);
            }
            return;
        }

        let moved_h = self.height_spring.step(dt);
        let moved_g = self.gap_spring.step(dt);
        if self.is_closing && self.height_spring.pos <= SEARCH_BAR_HEIGHT as f64 + 1.0 {
            self.is_closing = false;
            self.query.clear();
            self.selected_idx = 0;
            self.height_spring.snap(SEARCH_BAR_HEIGHT as f64);
            self.gap_spring.snap(12.0);
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if moved_h || moved_g {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn is_search_mode(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn target_panel_height(&self) -> f32 {
        let visible_count = self.filtered.len().min(MAX_VISIBLE_ITEMS);
        if self.is_search_mode() {
            let card_h = 58.0;
            let gap = 6.0;
            let count = visible_count.max(1);
            let cards_h = count as f32 * card_h + (count.saturating_sub(1)) as f32 * gap;
            SEARCH_BAR_HEIGHT + gap + cards_h
        } else {
            let rows_h = if self.filtered.is_empty() {
                54.0
            } else {
                visible_count as f32 * 54.0 + (visible_count.saturating_sub(1)) as f32 * 2.0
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

    fn scroll_offset(&self) -> usize {
        if self.selected_idx >= MAX_VISIBLE_ITEMS {
            self.selected_idx - MAX_VISIBLE_ITEMS + 1
        } else {
            0
        }
    }

    fn refilter(&mut self) {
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
        let start = self.scroll_offset();
        let icon_names: Vec<String> = self
            .filtered
            .iter()
            .skip(start)
            .take(MAX_VISIBLE_ITEMS)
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

    fn make_app_icon(&self, app: &AppEntry, fallback_color: [u8; 4]) -> GlassNode {
        let mut node = GlassNode::icon(38.0, app.badge_char, fallback_color);
        if let Some(ref icon_name) = app.icon_name {
            if let Some(Some((pixels, w, h))) = self.icon_cache.get(icon_name) {
                node = node.rgba_pixels(pixels.clone(), *w, *h);
            }
        }
        node
    }

    /// Builds the centered Material Design 3 Search View launcher panel.
    pub fn build_panel(&self, theme: &M3Theme) -> GlassPanel {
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

        let search_bar = GlassNode::card()
            .padding_x(18.0)
            .padding_y(16.0)
            .gap(14.0)
            .corner_radius(28.0)
            .bg_color(theme.surface_container_high)
            .border_color([0, 0, 0, 0])
            .child(
                GlassNode::text("←")
                    .font_size(18.0)
                    .color(theme.on_surface_variant)
                    .interactive_id("back"),
            )
            .child(
                GlassNode::text(search_line)
                    .font_size(15.5)
                    .color(search_color),
            )
            .child(GlassNode::spacer())
            .child(
                GlassNode::text("×")
                    .font_size(20.0)
                    .color(theme.on_surface_variant)
                    .interactive_id("clear"),
            );

        let start = self.scroll_offset();
        let tonal_palette = [
            theme.surface_container_highest,
            theme.primary_container,
            theme.secondary_container,
            theme.tertiary_container,
        ];

        let animated_gap = (self.gap_spring.pos as f32).clamp(2.0, 18.0);
        let mut root_col = GlassNode::column()
            .padding_x(0.0)
            .padding_y(0.0)
            .gap(if self.is_search_mode() { animated_gap } else { 6.0 })
            .child(search_bar);

        if self.is_search_mode() {
            if self.filtered.is_empty() {
                root_col = root_col.child(
                    GlassNode::card()
                        .padding_x(16.0)
                        .padding_y(18.0)
                        .corner_radius(18.0)
                        .bg_color(theme.surface_container_high)
                        .border_color([0, 0, 0, 0])
                        .child(
                            GlassNode::text("No matching applications")
                                .font_size(14.0)
                                .color(theme.on_surface_variant),
                        ),
                );
            } else {
                for (vis_idx, &app_idx) in self
                    .filtered
                    .iter()
                    .skip(start)
                    .take(MAX_VISIBLE_ITEMS)
                    .enumerate()
                {
                    let app = &self.apps[app_idx];
                    let is_selected = start + vis_idx == self.selected_idx;

                    let (bg_color, title_color, sub_color, icon_color) = if is_selected {
                        (
                            theme.secondary_container,
                            theme.on_secondary_container,
                            theme.on_secondary_container,
                            theme.primary_container,
                        )
                    } else {
                        (
                            theme.surface_container_high,
                            theme.on_surface,
                            theme.on_surface_variant,
                            tonal_palette[app.color_index % tonal_palette.len()],
                        )
                    };

                    let text_col = GlassNode::column()
                        .gap(2.0)
                        .child(
                            GlassNode::text(truncate_str(&app.name, 38))
                                .font_size(14.5)
                                .color(title_color),
                        )
                        .child(
                            GlassNode::text(truncate_str(&app.subtitle, 48))
                                .font_size(12.0)
                                .color(sub_color),
                        );

                    let card = GlassNode::card()
                        .padding_x(14.0)
                        .padding_y(10.0)
                        .gap(14.0)
                        .corner_radius(18.0)
                        .bg_color(bg_color)
                        .border_color([0, 0, 0, 0])
                        .interactive_id(format!("app:{vis_idx}"))
                        .child(self.make_app_icon(app, icon_color))
                        .child(text_col);

                    root_col = root_col.child(card);
                }
            }
        } else {
            let mut results_col = GlassNode::column()
                .padding_x(4.0)
                .padding_y(2.0)
                .gap(2.0);

            if self.filtered.is_empty() {
                results_col = results_col.child(
                    GlassNode::card()
                        .padding_x(14.0)
                        .padding_y(16.0)
                        .corner_radius(14.0)
                        .bg_color([0, 0, 0, 0])
                        .border_color([0, 0, 0, 0])
                        .child(
                            GlassNode::text("No matching applications")
                                .font_size(14.0)
                                .color(theme.on_surface_variant),
                        ),
                );
            } else {
                for (vis_idx, &app_idx) in self
                    .filtered
                    .iter()
                    .skip(start)
                    .take(MAX_VISIBLE_ITEMS)
                    .enumerate()
                {
                    let app = &self.apps[app_idx];
                    let is_selected = start + vis_idx == self.selected_idx;

                    let (bg_color, title_color, sub_color, icon_color) = if is_selected {
                        (
                            theme.secondary_container,
                            theme.on_secondary_container,
                            theme.on_secondary_container,
                            theme.primary_container,
                        )
                    } else {
                        (
                            [0, 0, 0, 0],
                            theme.on_surface,
                            theme.on_surface_variant,
                            tonal_palette[app.color_index % tonal_palette.len()],
                        )
                    };

                    let text_col = GlassNode::column()
                        .gap(2.0)
                        .child(
                            GlassNode::text(truncate_str(&app.name, 38))
                                .font_size(14.5)
                                .color(title_color),
                        )
                        .child(
                            GlassNode::text(truncate_str(&app.subtitle, 48))
                                .font_size(12.0)
                                .color(sub_color),
                        );

                    let row_card = GlassNode::card()
                        .padding_x(12.0)
                        .padding_y(8.0)
                        .gap(14.0)
                        .corner_radius(14.0)
                        .bg_color(bg_color)
                        .border_color([0, 0, 0, 0])
                        .interactive_id(format!("app:{vis_idx}"))
                        .child(self.make_app_icon(app, icon_color))
                        .child(text_col);

                    results_col = results_col.child(row_card);
                }
            }

            let results_card = GlassNode::card()
                .padding_x(8.0)
                .padding_y(10.0)
                .gap(0.0)
                .corner_radius(20.0)
                .bg_color(theme.surface_container_high)
                .border_color([0, 0, 0, 0])
                .child(results_col);

            root_col = root_col.child(results_card);
        }

        let panel_h = (self.height_spring.pos as f32).max(SEARCH_BAR_HEIGHT);

        GlassPanel::new("launcher")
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
