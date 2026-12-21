//! Fullscreen (F11) and Immersive mode (Shift+F11 or Alt+F11), issue #778. Fullscreen covers
//! the screen, taskbar included. Immersive is fullscreen with the views alone: no menu bar,
//! panels, tool rail or status bar. Leaving Immersive puts the window back as it was.

/// What the window should do, asked by an action and done in the frame loop (where the egui
/// context is).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    ToggleFullscreen,
    ToggleImmersive,
}

/// This session's fullscreen state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fullscreen {
    pub request: Option<Request>,
    /// Immersive mode is on.
    pub immersive: bool,
    /// Whether the window was fullscreen before Immersive mode (restored when it ends).
    pub was_fullscreen: bool,
    /// The "Shift+F11 to leave" hint shows until this time.
    pub hint_until: f64,
    /// The window was maximized when fullscreen started and is maximized again when it ends.
    pub restore_maximized: bool,
    /// The window's state at startup has been checked (see [`Fullscreen::startup`]).
    pub startup_checked: bool,
}

/// Seconds the leave hint stays up after Immersive mode starts.
pub const HINT_SECONDS: f64 = 3.0;

impl Fullscreen {
    /// Handle the pending request for a window that is fullscreen (`fullscreen`) now: the
    /// fullscreen state to set, if it changes.
    pub fn apply(&mut self, fullscreen: bool, now: f64) -> Option<bool> {
        match self.request.take()? {
            // F11 inside Immersive leaves it (back to the window as it was).
            Request::ToggleFullscreen if self.immersive => self.leave(fullscreen),
            Request::ToggleFullscreen => Some(!fullscreen),
            Request::ToggleImmersive if self.immersive => self.leave(fullscreen),
            Request::ToggleImmersive => {
                self.immersive = true;
                self.was_fullscreen = fullscreen;
                self.hint_until = now + HINT_SECONDS;
                (!fullscreen).then_some(true)
            }
        }
    }

    fn leave(&mut self, fullscreen: bool) -> Option<bool> {
        self.immersive = false;
        self.hint_until = 0.0;
        (fullscreen != self.was_fullscreen).then_some(self.was_fullscreen)
    }

    /// The first frame that knows the window state: a window the last session left fullscreen
    /// (F11) opens maximized instead. The saved window state brings fullscreen back at launch,
    /// where it looked like a maximized window whose Maximize button and edges did nothing.
    pub fn startup(&mut self, fullscreen: Option<bool>) -> Vec<egui::ViewportCommand> {
        let Some(fullscreen) = fullscreen else { return Vec::new() };
        if std::mem::replace(&mut self.startup_checked, true) || !fullscreen || self.request.is_some() || self.immersive {
            return Vec::new();
        }
        vec![egui::ViewportCommand::Fullscreen(false), egui::ViewportCommand::Maximized(true)]
    }

    /// The window commands that turn fullscreen `on` or off for a window that is `maximized`
    /// now. With `unmaximize` set, a maximized window is restored before going fullscreen and
    /// maximized again after: winit keeps a maximized frameless window on Windows inside the
    /// monitor's work area, so fullscreen from maximized left a black strip where the taskbar is.
    pub fn commands(&mut self, on: bool, maximized: bool, unmaximize: bool) -> Vec<egui::ViewportCommand> {
        use egui::ViewportCommand::{Fullscreen, Maximized};
        if on {
            self.restore_maximized = unmaximize && maximized;
            if self.restore_maximized { vec![Maximized(false), Fullscreen(true)] } else { vec![Fullscreen(true)] }
        } else if std::mem::take(&mut self.restore_maximized) {
            vec![Fullscreen(false), Maximized(true)]
        } else {
            vec![Fullscreen(false)]
        }
    }
}

/// Whether going fullscreen has to un-maximize the window first (see `Fullscreen::commands`).
fn unmaximize_for_fullscreen() -> bool {
    cfg!(windows) && crate::window_frame::frameless()
}

/// Run the pending request and draw the leave hint.
pub fn update(state: &mut crate::state::UiState, ctx: &egui::Context, now: f64) {
    for command in state.fullscreen.startup(ctx.input(|i| i.viewport().fullscreen)) {
        ctx.send_viewport_cmd(command);
    }
    let (fullscreen, maximized) = ctx.input(|i| (i.viewport().fullscreen.unwrap_or(false), i.viewport().maximized.unwrap_or(false)));
    if let Some(on) = state.fullscreen.apply(fullscreen, now) {
        for command in state.fullscreen.commands(on, maximized, unmaximize_for_fullscreen()) {
            ctx.send_viewport_cmd(command);
        }
    }
    if state.fullscreen.immersive && now < state.fullscreen.hint_until {
        use crate::theme;
        let keys = crate::keys::native_string(state.recovery.prefs.keys().label(subcraft_app::Action::Immersive));
        egui::Area::new(egui::Id::new("immersive_hint")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 96.0)).interactable(false).show(ctx, |ui| {
            egui::Frame::new().fill(theme::BG_2()).stroke(egui::Stroke::new(1.0, theme::ACCENT())).corner_radius(6.0).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.label(egui::RichText::new(format!("Immersive mode: {keys} to leave")).color(theme::TEXT()));
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((state.fullscreen.hint_until - now).max(0.05)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_restored_fullscreen_opens_maximized_once() {
        use egui::ViewportCommand::{Fullscreen as Full, Maximized};
        let mut f = Fullscreen::default();
        assert!(f.startup(None).is_empty(), "window state not known yet");
        assert_eq!(f.startup(Some(true)), vec![Full(false), Maximized(true)]);
        assert!(f.startup(Some(true)).is_empty(), "only at startup: F11 later stays fullscreen");
        let mut f = Fullscreen::default();
        assert!(f.startup(Some(false)).is_empty());
        assert!(f.startup(Some(true)).is_empty(), "checked once, on the first known state");
    }

    #[test]
    fn f11_toggles_fullscreen() {
        let mut f = Fullscreen { request: Some(Request::ToggleFullscreen), ..Default::default() };
        assert_eq!(f.apply(false, 0.0), Some(true));
        f.request = Some(Request::ToggleFullscreen);
        assert_eq!(f.apply(true, 0.0), Some(false));
        assert_eq!(f.apply(false, 0.0), None, "no request, nothing to do");
    }

    #[test]
    fn fullscreen_from_maximized_unmaximizes_first_and_maximizes_after() {
        use egui::ViewportCommand::{Fullscreen as Full, Maximized};
        let mut f = Fullscreen::default();
        assert_eq!(f.commands(true, true, true), vec![Maximized(false), Full(true)]);
        assert_eq!(f.commands(false, false, true), vec![Full(false), Maximized(true)]);
        // A normal window, or a platform without the problem: fullscreen alone.
        assert_eq!(f.commands(true, false, true), vec![Full(true)]);
        assert_eq!(f.commands(false, false, true), vec![Full(false)]);
        assert_eq!(f.commands(true, true, false), vec![Full(true)]);
        assert_eq!(f.commands(false, false, false), vec![Full(false)]);
    }

    #[test]
    fn immersive_goes_fullscreen_and_leaving_restores_the_window() {
        // From a normal window: fullscreen on, and back to a window after.
        let mut f = Fullscreen { request: Some(Request::ToggleImmersive), ..Default::default() };
        assert_eq!(f.apply(false, 10.0), Some(true));
        assert!(f.immersive && f.hint_until > 10.0);
        f.request = Some(Request::ToggleImmersive);
        assert_eq!(f.apply(true, 11.0), Some(false));
        assert!(!f.immersive);
        // From fullscreen: stays fullscreen after.
        f.request = Some(Request::ToggleImmersive);
        assert_eq!(f.apply(true, 0.0), None);
        assert!(f.immersive);
        f.request = Some(Request::ToggleImmersive);
        assert_eq!(f.apply(true, 0.0), None);
        assert!(!f.immersive);
        // F11 inside Immersive leaves it.
        f.request = Some(Request::ToggleImmersive);
        f.apply(false, 0.0);
        f.request = Some(Request::ToggleFullscreen);
        assert_eq!(f.apply(true, 0.0), Some(false));
        assert!(!f.immersive);
    }
}
