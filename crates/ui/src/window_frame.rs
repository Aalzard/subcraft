//! Frameless main window: SubCraft draws its own title bar (the header) like Substance Painter.
//!
//! The OS title bar is turned off in `lib.rs`; this module gives back what it provided:
//! - minimize, maximize / restore and close buttons at the right end of the header,
//! - dragging the window by any empty part of the header (the OS drag, so Windows snap and
//!   macOS / Linux window-manager moves keep working) and double-click to maximize / restore,
//! - resizing from the window edges and corners.
//!
//! Settings > General > Title bar (issue #822) picks the buttons: all three, the close button
//! only (as GNOME shows by default), or the system's own title bar, which brings the OS frame back
//! and hides the custom buttons. `SUBCRAFT_NATIVE_TITLE_BAR=1` forces the system title bar (for
//! window managers that misbehave with undecorated windows) whatever the setting says.

use std::sync::atomic::{AtomicU8, Ordering};

use egui::{Color32, CursorIcon, Id, Pos2, Rect, ResizeDirection, Sense, Stroke, Ui, ViewportCommand, vec2};
use serde::{Deserialize, Serialize};

use crate::theme;

/// Settings > General > Title bar: which window buttons the header shows, or the system's frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleBar {
    /// SubCraft's header with minimize, maximize and close.
    #[default]
    AllButtons,
    /// SubCraft's header with the close button only, as GNOME shows by default. Double-click on
    /// the header still maximizes and restores.
    CloseOnly,
    /// The operating system's title bar and frame (its own buttons, set by the desktop).
    System,
}

impl TitleBar {
    pub const ALL: [TitleBar; 3] = [TitleBar::AllButtons, TitleBar::CloseOnly, TitleBar::System];

    pub fn label(self) -> &'static str {
        match self {
            TitleBar::AllButtons => "Minimize, maximize and close",
            TitleBar::CloseOnly => "Close button only",
            TitleBar::System => "System title bar",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            TitleBar::AllButtons => "SubCraft's own title bar with all three window buttons.",
            TitleBar::CloseOnly => "SubCraft's own title bar with only the close button, like GNOME. Double-click the empty part of the top bar to maximize or restore.",
            TitleBar::System => "The title bar and buttons of your desktop (Windows, macOS, KDE, GNOME on X11), above SubCraft's top bar. GNOME on Wayland draws no title bars for apps, so a plain one is shown there: Close button only looks closer to GNOME.",
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn from_code(code: u8) -> Self {
        Self::ALL.get(code as usize).copied().unwrap_or_default()
    }
}

/// The title bar in force, set every frame from the preferences by [`follow`].
static MODE: AtomicU8 = AtomicU8::new(0);

/// `SUBCRAFT_NATIVE_TITLE_BAR=1`: the system title bar whatever the setting says.
fn native_forced() -> bool {
    std::env::var("SUBCRAFT_NATIVE_TITLE_BAR").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// The title bar in force (the setting, or the system one when the environment forces it).
pub fn mode() -> TitleBar {
    if native_forced() { TitleBar::System } else { TitleBar::from_code(MODE.load(Ordering::Relaxed)) }
}

/// Whether the main window runs without the OS title bar (the default).
pub fn frameless() -> bool {
    mode() != TitleBar::System
}

/// Apply Settings > General > Title bar: turns the OS frame on or off when the choice changes
/// (the window starts frameless, so a saved "System title bar" takes effect on the first frame).
/// Returns whether the frame was switched.
pub fn follow(ctx: &egui::Context, wanted: TitleBar) -> bool {
    let before = TitleBar::from_code(MODE.swap(wanted.code(), Ordering::Relaxed));
    if native_forced() {
        return false;
    }
    let Some(decorations) = frame_switch(before, wanted) else { return false };
    ctx.send_viewport_cmd(ViewportCommand::Decorations(decorations));
    true
}

/// The OS frame to turn on (`true`) or off when the setting goes from `before` to `wanted`; `None`
/// keeps it (moving between the two custom bars keeps the window frameless).
fn frame_switch(before: TitleBar, wanted: TitleBar) -> Option<bool> {
    ((before == TitleBar::System) != (wanted == TitleBar::System)).then_some(wanted == TitleBar::System)
}

/// The caption buttons the header shows, right to left (close first).
pub fn buttons(mode: TitleBar, maximized: bool) -> Vec<Caption> {
    match mode {
        TitleBar::AllButtons => vec![Caption::Close, if maximized { Caption::Restore } else { Caption::Maximize }, Caption::Minimize],
        TitleBar::CloseOnly => vec![Caption::Close],
        TitleBar::System => Vec::new(),
    }
}

/// Width of one caption button (Windows uses 46 px).
pub const BUTTON_WIDTH: f32 = 46.0;
/// Thickness of the invisible resize band along the window edges.
const EDGE: f32 = 5.0;
/// Corner hit size (larger than the edge so corners are easy to grab).
const CORNER: f32 = 12.0;

fn maximized(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
}

fn fullscreen(ui: &Ui) -> bool {
    ui.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// The window command of a caption button. A fullscreen window (F11) shows Restore, which leaves
/// fullscreen: `Maximized(false)` does nothing there, so Restore and the edge resize handles were
/// both dead and the window looked stuck at screen size.
pub fn caption_command(kind: Caption, fullscreen: bool) -> ViewportCommand {
    match kind {
        Caption::Minimize => ViewportCommand::Minimized(true),
        Caption::Maximize => ViewportCommand::Maximized(true),
        Caption::Restore if fullscreen => ViewportCommand::Fullscreen(false),
        Caption::Restore => ViewportCommand::Maximized(false),
        Caption::Close => ViewportCommand::Close,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Caption {
    pub fn tooltip(self) -> &'static str {
        match self {
            Caption::Minimize => "Minimize",
            Caption::Maximize => "Maximize",
            Caption::Restore => "Restore down",
            Caption::Close => "Close",
        }
    }
}

/// The caption buttons of the title bar setting, drawn right to left (close first) into a
/// right-to-left layout that fills the header's height. Clicking them sends the matching viewport command.
pub fn caption_buttons(ui: &mut Ui) {
    let max = maximized(ui);
    let height = ui.available_height();
    for kind in buttons(mode(), max) {
        let (rect, response) = ui.allocate_exact_size(vec2(BUTTON_WIDTH, height), Sense::click());
        let response = response.on_hover_text(kind.tooltip());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, kind.tooltip()));
        paint_caption(ui, rect, kind, response.hovered(), response.is_pointer_button_down_on());
        if response.clicked() {
            ui.ctx().send_viewport_cmd(caption_command(kind, fullscreen(ui)));
        }
    }
}

fn paint_caption(ui: &Ui, rect: Rect, kind: Caption, hovered: bool, pressed: bool) {
    let painter = ui.painter();
    let (bg, fg) = match (kind, hovered, pressed) {
        (Caption::Close, true, false) => (Color32::from_rgb(196, 43, 28), Color32::WHITE),
        (Caption::Close, true, true) => (Color32::from_rgb(160, 36, 24), Color32::WHITE),
        (_, true, false) => (theme::BG_4(), theme::TEXT()),
        (_, true, true) => (theme::BG_3(), theme::TEXT()),
        _ => (Color32::TRANSPARENT, theme::TEXT_DIM()),
    };
    painter.rect_filled(rect, 0.0, bg);
    let c = rect.center();
    let s = 5.0; // half size of the glyph
    let stroke = Stroke::new(1.0, fg);
    let ppp = ui.pixels_per_point();
    let px = |p: Pos2| egui::emath::GuiRounding::round_to_pixel_center(p, ppp);
    match kind {
        Caption::Minimize => {
            painter.line_segment([px(c + vec2(-s, 0.0)), px(c + vec2(s, 0.0))], stroke);
        }
        Caption::Maximize => {
            painter.rect_stroke(Rect::from_center_size(px(c), vec2(2.0 * s, 2.0 * s)), 0.0, stroke, egui::StrokeKind::Middle);
        }
        Caption::Restore => {
            // Two overlapping windows: the back one shows only its top-right corner.
            let front = Rect::from_min_size(px(c + vec2(-s, -s + 2.0)), vec2(2.0 * s - 2.0, 2.0 * s - 2.0));
            painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Middle);
            let (a, b, d) = (px(c + vec2(-s + 2.0, -s)), px(c + vec2(s, -s)), px(c + vec2(s, s - 2.0)));
            painter.line_segment([a, b], stroke);
            painter.line_segment([b, d], stroke);
        }
        Caption::Close => {
            painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
            painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
        }
    }
}

/// Make the empty parts of the header move the window. Call it *before* drawing the header's
/// widgets: later widgets sit on top and keep their own clicks.
pub fn title_bar_background(ui: &mut Ui, rect: Rect) {
    let response = ui.interact(rect, Id::new("subcraft-title-bar"), Sense::click_and_drag());
    if response.double_clicked() {
        let max = maximized(ui);
        ui.ctx().send_viewport_cmd(if fullscreen(ui) { ViewportCommand::Fullscreen(false) } else { ViewportCommand::Maximized(!max) });
    } else if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Which resize direction a pointer at `p` means in a window of `screen` (None away from the edges).
pub fn edge_at(screen: Rect, p: Pos2) -> Option<ResizeDirection> {
    if !screen.expand(0.5).contains(p) {
        return None;
    }
    let (l, r, t, b) = (p.x - screen.left(), screen.right() - p.x, p.y - screen.top(), screen.bottom() - p.y);
    let (left, right, top, bottom) = (l < EDGE, r < EDGE, t < EDGE, b < EDGE);
    let (near_l, near_r, near_t, near_b) = (l < CORNER, r < CORNER, t < CORNER, b < CORNER);
    use ResizeDirection::*;
    Some(match () {
        _ if (top && near_l) || (left && near_t) => NorthWest,
        _ if (top && near_r) || (right && near_t) => NorthEast,
        _ if (bottom && near_l) || (left && near_b) => SouthWest,
        _ if (bottom && near_r) || (right && near_b) => SouthEast,
        _ if top => North,
        _ if bottom => South,
        _ if left => West,
        _ if right => East,
        _ => return None,
    })
}

fn cursor_for(d: ResizeDirection) -> CursorIcon {
    match d {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
    }
}

/// Resize handles along the window edges, above every panel and dialog. Call once per frame,
/// after the rest of the UI. Does nothing while maximized or full screen.
pub fn resize_edges(ctx: &egui::Context) {
    let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false));
    if maxed {
        return;
    }
    let screen = ctx.content_rect();
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else { return };
    let Some(dir) = edge_at(screen, pos) else { return };
    // A dragged widget (slider, dock split) keeps the pointer even when it crosses an edge.
    if ctx.dragged_id().is_some() {
        return;
    }
    ctx.set_cursor_icon(cursor_for(dir));
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn edges_and_corners_map_to_resize_directions() {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0));
        assert_eq!(edge_at(screen, pos2(500.0, 300.0)), None, "middle of the window");
        assert_eq!(edge_at(screen, pos2(500.0, 1.0)), Some(ResizeDirection::North));
        assert_eq!(edge_at(screen, pos2(500.0, 598.0)), Some(ResizeDirection::South));
        assert_eq!(edge_at(screen, pos2(2.0, 300.0)), Some(ResizeDirection::West));
        assert_eq!(edge_at(screen, pos2(998.0, 300.0)), Some(ResizeDirection::East));
        assert_eq!(edge_at(screen, pos2(1.0, 1.0)), Some(ResizeDirection::NorthWest));
        assert_eq!(edge_at(screen, pos2(8.0, 2.0)), Some(ResizeDirection::NorthWest), "corners are wider than edges");
        assert_eq!(edge_at(screen, pos2(998.0, 595.0)), Some(ResizeDirection::SouthEast));
        assert_eq!(edge_at(screen, pos2(997.0, 3.0)), Some(ResizeDirection::NorthEast));
        assert_eq!(edge_at(screen, pos2(3.0, 590.0)), Some(ResizeDirection::SouthWest));
        assert_eq!(edge_at(screen, pos2(20.0, 20.0)), None, "inside, near a corner but past the band");
        assert_eq!(edge_at(screen, pos2(-20.0, 300.0)), None, "outside the window");
    }

    /// Restore on a fullscreen window leaves fullscreen; un-maximizing it would do nothing.
    #[test]
    fn restore_leaves_fullscreen() {
        assert_eq!(caption_command(Caption::Restore, true), ViewportCommand::Fullscreen(false));
        assert_eq!(caption_command(Caption::Restore, false), ViewportCommand::Maximized(false));
        assert_eq!(caption_command(Caption::Maximize, false), ViewportCommand::Maximized(true));
        assert_eq!(caption_command(Caption::Close, true), ViewportCommand::Close);
    }

    #[test]
    fn caption_buttons_name_their_action() {
        assert_eq!(Caption::Close.tooltip(), "Close");
        assert_eq!(Caption::Restore.tooltip(), "Restore down");
    }

    #[test]
    fn title_bar_setting_picks_the_buttons() {
        use Caption::*;
        assert_eq!(buttons(TitleBar::AllButtons, false), vec![Close, Maximize, Minimize]);
        assert_eq!(buttons(TitleBar::AllButtons, true), vec![Close, Restore, Minimize]);
        assert_eq!(buttons(TitleBar::CloseOnly, false), vec![Close], "GNOME style: close only (issue #822)");
        assert_eq!(buttons(TitleBar::CloseOnly, true), vec![Close]);
        assert!(buttons(TitleBar::System, false).is_empty(), "the system frame has its own buttons");
        for t in TitleBar::ALL {
            assert_eq!(TitleBar::from_code(t.code()), t);
        }
        assert_eq!(TitleBar::default(), TitleBar::AllButtons, "unchanged for existing users");
    }

    /// Switching to and from the system title bar turns the OS frame on and off; moving between
    /// the two custom bars keeps the window frameless.
    #[test]
    fn title_bar_setting_switches_the_os_frame() {
        use TitleBar::*;
        assert_eq!(frame_switch(AllButtons, CloseOnly), None, "both custom bars are frameless");
        assert_eq!(frame_switch(CloseOnly, AllButtons), None);
        assert_eq!(frame_switch(AllButtons, System), Some(true));
        assert_eq!(frame_switch(CloseOnly, System), Some(true));
        assert_eq!(frame_switch(System, System), None, "no command while it stays the same");
        assert_eq!(frame_switch(System, CloseOnly), Some(false));
        // The window starts frameless and MODE starts at the default, so a saved System bar
        // switches the frame on in the first frame.
        assert_eq!(TitleBar::from_code(0), AllButtons);
    }

    #[test]
    fn frameless_unless_the_native_bar_is_requested() {
        // The env var is read live; this only checks the default (tests do not set it).
        if std::env::var("SUBCRAFT_NATIVE_TITLE_BAR").is_err() {
            assert!(frameless());
        }
    }
}
