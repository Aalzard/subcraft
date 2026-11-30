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
}

/// Run the pending request and draw the leave hint.
pub fn update(state: &mut crate::state::UiState, ctx: &egui::Context, now: f64) {
    let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
    if let Some(on) = state.fullscreen.apply(fullscreen, now) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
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
    fn f11_toggles_fullscreen() {
        let mut f = Fullscreen { request: Some(Request::ToggleFullscreen), ..Default::default() };
        assert_eq!(f.apply(false, 0.0), Some(true));
        f.request = Some(Request::ToggleFullscreen);
        assert_eq!(f.apply(true, 0.0), Some(false));
        assert_eq!(f.apply(false, 0.0), None, "no request, nothing to do");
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
