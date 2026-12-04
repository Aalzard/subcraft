//! Platform-free part of the Windows pen backends (`windows.rs`), unit-tested on every platform.
//!
//! * [`WintabPen`]: Wintab packets to pressure touches. With "Windows Ink" off in the tablet
//!   driver, Windows sees the pen as a mouse: clicks and movement arrive as mouse messages and the
//!   pressure only through Wintab (`wintab32.dll`). Like the X11 backend this only adds the
//!   pressure; positions are NaN and take the pointer's.
//! * [`InkPen`]: Windows Ink side buttons. With Ink on, winit turns pen messages into touches and
//!   drops the barrel button, so the pen's right click did nothing, and a middle click (sent by the
//!   driver as a mouse click) landed where the mouse last was instead of under the pen. This
//!   tracks the pen and says which mouse messages to give winit so both land under the pen.

#![cfg_attr(not(windows), allow(dead_code))]

use egui::{Event, Pos2, TouchPhase};

use super::pen_touch;

/// Which Windows pen API gives SubCraft its pressure (Settings > General > Tablet input).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabletApi {
    /// Windows Ink when the driver sends pen messages, Wintab otherwise (Ink off in the driver).
    #[default]
    Auto,
    /// Only Windows Ink (pen messages); Wintab is not loaded.
    WindowsInk,
    /// Only Wintab, even when Windows Ink is on (Ink's own pressure is ignored).
    Wintab,
}

impl TabletApi {
    pub const ALL: [TabletApi; 3] = [TabletApi::Auto, TabletApi::WindowsInk, TabletApi::Wintab];

    pub fn label(self) -> &'static str {
        match self {
            TabletApi::Auto => "Automatic",
            TabletApi::WindowsInk => "Windows Ink",
            TabletApi::Wintab => "Wintab",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            TabletApi::Auto => "Pressure from Windows Ink when it is on in the tablet driver, from Wintab when it is off. Pick this unless pressure does not work.",
            TabletApi::WindowsInk => "Pressure only from Windows Ink. The tablet driver must have Windows Ink turned on.",
            TabletApi::Wintab => "Pressure only from Wintab, the tablet driver's own interface. Works with Windows Ink off, so the pen buttons stay normal mouse clicks.",
        }
    }

    pub(crate) fn to_u8(self) -> u8 {
        match self {
            TabletApi::Auto => 0,
            TabletApi::WindowsInk => 1,
            TabletApi::Wintab => 2,
        }
    }

    pub(crate) fn from_u8(v: u8) -> Self {
        match v {
            1 => TabletApi::WindowsInk,
            2 => TabletApi::Wintab,
            _ => TabletApi::Auto,
        }
    }

    /// Whether Wintab is loaded at all.
    pub fn uses_wintab(self) -> bool {
        self != TabletApi::WindowsInk
    }
}

/// How long after the last Windows Ink pen message the pen counts as "on Ink": Wintab packets are
/// ignored in Automatic (no double pressure) and mouse buttons go to the pen's position.
pub const INK_RECENT_MS: u64 = 500;

// ----- Wintab -------------------------------------------------------------------------------------

/// `TPS_PROXIMITY` in a packet's status: the cursor left the tablet's sensing range.
pub const TPS_PROXIMITY: u32 = 0x1;

/// Turns Wintab packets (status, buttons, normal pressure) into pen touch events.
#[derive(Debug)]
pub struct WintabPen {
    min: f64,
    max: f64,
    down: bool,
    pressure: f32,
}

impl WintabPen {
    /// `min..max`: the device's `DVC_NPRESSURE` axis.
    pub fn new(min: i32, max: i32) -> Self {
        Self { min: min as f64, max: max as f64, down: false, pressure: 1.0 }
    }

    fn normalize(&self, raw: u32) -> f32 {
        let span = self.max - self.min;
        if span <= 0.0 { 1.0 } else { ((raw as f64 - self.min) / span).clamp(0.0, 1.0) as f32 }
    }

    /// One packet. The tip is button 0; a pressure above zero also counts as contact (some drivers
    /// map the tip to another button).
    pub fn packet(&mut self, status: u32, buttons: u32, raw_pressure: u32) -> Option<Event> {
        let pressure = self.normalize(raw_pressure);
        let contact = status & TPS_PROXIMITY == 0 && (buttons & 1 != 0 || pressure > 0.0);
        let nan = Pos2::new(f32::NAN, f32::NAN);
        match (self.down, contact) {
            (false, true) => {
                self.down = true;
                self.pressure = pressure;
                Some(pen_touch(TouchPhase::Start, nan, pressure))
            }
            (true, true) if pressure != self.pressure => {
                self.pressure = pressure;
                Some(pen_touch(TouchPhase::Move, nan, pressure))
            }
            (true, false) => self.lift(),
            _ => None,
        }
    }

    /// The pen left the tablet (or the window lost the context): end a contact in progress.
    pub fn lift(&mut self) -> Option<Event> {
        if !std::mem::replace(&mut self.down, false) {
            return None;
        }
        Some(pen_touch(TouchPhase::End, Pos2::new(f32::NAN, f32::NAN), self.pressure))
    }
}

// ----- Windows Ink side buttons -------------------------------------------------------------------

/// What `windows.rs` read from one `WM_POINTER*` pen message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InkMessage {
    /// Pen position in client pixels.
    pub pos: (i32, i32),
    pub in_range: bool,
    /// `POINTER_FLAG_DOWN` / `POINTER_FLAG_UP`: the tip touched / left the surface.
    pub down: bool,
    pub up: bool,
    /// The barrel (side) button is held.
    pub barrel: bool,
}

/// A mouse message to hand to winit's window procedure, in client pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Synth {
    Move(i32, i32),
    RightDown(i32, i32),
    RightUp(i32, i32),
}

/// Tracks the Windows Ink pen for its side buttons.
#[derive(Debug, Default)]
pub struct InkPen {
    pos: Option<(i32, i32)>,
    last_ms: Option<u64>,
    /// A right button press made from the barrel button is held.
    right_held: bool,
    /// The tip touched while the barrel button was held: that contact is a right drag, not a
    /// stroke, so winit does not see its down / up.
    contact_swallowed: bool,
}

impl InkPen {
    /// A pen pointer message. Returns the mouse messages to give winit first and whether winit
    /// should then get the pen message itself.
    pub fn pointer(&mut self, m: InkMessage, now_ms: u64) -> (Vec<Synth>, bool) {
        self.pos = Some(m.pos);
        self.last_ms = Some(now_ms);
        let (x, y) = m.pos;
        let mut out = Vec::new();
        if m.barrel && m.in_range && !self.right_held {
            self.right_held = true;
            out.extend([Synth::Move(x, y), Synth::RightDown(x, y)]);
        } else if self.right_held && (!m.barrel || !m.in_range) {
            self.right_held = false;
            out.extend([Synth::Move(x, y), Synth::RightUp(x, y)]);
        }
        let mut forward = true;
        if m.down && self.right_held {
            self.contact_swallowed = true;
            forward = false;
        } else if m.up && self.contact_swallowed {
            self.contact_swallowed = false;
            forward = false;
        }
        (out, forward)
    }

    /// The pen left the window (`WM_POINTERLEAVE`, `WM_POINTERCAPTURECHANGED`).
    pub fn leave(&mut self) -> Vec<Synth> {
        self.contact_swallowed = false;
        match (std::mem::replace(&mut self.right_held, false), self.pos) {
            (true, Some((x, y))) => vec![Synth::RightUp(x, y)],
            _ => Vec::new(),
        }
    }

    /// Whether a Windows Ink pen message came in the last [`INK_RECENT_MS`].
    pub fn recent(&self, now_ms: u64) -> bool {
        self.last_ms.is_some_and(|t| now_ms.saturating_sub(t) <= INK_RECENT_MS)
    }

    /// A real mouse button message. Returns `(move first, swallow)`: while the pen is in use the
    /// pointer first goes to the pen's position (a middle click from the driver lands under the
    /// pen); a right button message while the barrel button already holds the right button is a
    /// duplicate and is swallowed.
    pub fn mouse_button(&self, right: bool, now_ms: u64) -> (Option<Synth>, bool) {
        if right && self.right_held {
            return (None, true);
        }
        let first = self.pos.filter(|_| self.recent(now_ms)).map(|(x, y)| Synth::Move(x, y));
        (first, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase_force(e: Option<Event>) -> Option<(TouchPhase, f32)> {
        match e? {
            Event::Touch { phase, force, pos, .. } => {
                assert!(pos.x.is_nan(), "Wintab touches take the pointer's position");
                Some((phase, force.unwrap()))
            }
            other => panic!("not a touch: {other:?}"),
        }
    }

    #[test]
    fn wintab_stroke_has_pressure_and_ends_on_lift() {
        let mut pen = WintabPen::new(0, 1023);
        assert_eq!(phase_force(pen.packet(0, 0, 0)), None, "hovering");
        let (phase, f) = phase_force(pen.packet(0, 1, 256)).unwrap();
        assert_eq!(phase, TouchPhase::Start);
        assert!((f - 256.0 / 1023.0).abs() < 1e-6);
        assert_eq!(phase_force(pen.packet(0, 1, 256)), None, "same pressure, nothing new");
        let (phase, f) = phase_force(pen.packet(0, 1, 1023)).unwrap();
        assert_eq!((phase, f), (TouchPhase::Move, 1.0));
        assert_eq!(phase_force(pen.packet(0, 0, 0)).unwrap().0, TouchPhase::End);
        assert_eq!(phase_force(pen.packet(0, 0, 0)), None);
    }

    #[test]
    fn wintab_pressure_alone_is_contact_and_leaving_range_ends_it() {
        let mut pen = WintabPen::new(0, 8191);
        assert_eq!(phase_force(pen.packet(0, 0, 4096)).unwrap().0, TouchPhase::Start, "tip mapped elsewhere");
        assert_eq!(phase_force(pen.packet(TPS_PROXIMITY, 1, 4096)).unwrap().0, TouchPhase::End);
        assert_eq!(phase_force(pen.packet(0, 1, 100)).unwrap().0, TouchPhase::Start);
        assert_eq!(phase_force(pen.lift()).unwrap().0, TouchPhase::End);
        assert_eq!(pen.lift(), None);
    }

    #[test]
    fn wintab_odd_axis_ranges_stay_in_0_1() {
        let mut pen = WintabPen::new(100, 100);
        assert_eq!(phase_force(pen.packet(0, 1, 50)).unwrap().1, 1.0, "empty range: full pressure");
        let mut pen = WintabPen::new(10, 110);
        assert_eq!(phase_force(pen.packet(0, 1, 500)).unwrap().1, 1.0);
    }

    fn msg(x: i32, barrel: bool) -> InkMessage {
        InkMessage { pos: (x, 7), in_range: true, down: false, up: false, barrel }
    }

    #[test]
    fn barrel_button_is_a_right_click_under_the_pen() {
        let mut ink = InkPen::default();
        assert_eq!(ink.pointer(msg(10, false), 0), (vec![], true));
        assert_eq!(ink.pointer(msg(12, true), 5), (vec![Synth::Move(12, 7), Synth::RightDown(12, 7)], true));
        assert_eq!(ink.pointer(msg(20, true), 10), (vec![], true), "hover drag with the button held");
        assert_eq!(ink.pointer(msg(22, false), 15), (vec![Synth::Move(22, 7), Synth::RightUp(22, 7)], true));
    }

    #[test]
    fn tip_contact_while_barrel_held_is_not_a_stroke() {
        let mut ink = InkPen::default();
        ink.pointer(msg(1, true), 0);
        let (s, forward) = ink.pointer(InkMessage { down: true, ..msg(2, true) }, 1);
        assert!(s.is_empty() && !forward, "the tip-down goes nowhere");
        assert_eq!(ink.pointer(msg(3, true), 2), (vec![], true), "moves still reach winit (the pointer follows)");
        let (s, forward) = ink.pointer(InkMessage { up: true, ..msg(4, false) }, 3);
        assert_eq!(s, vec![Synth::Move(4, 7), Synth::RightUp(4, 7)]);
        assert!(!forward, "nor its tip-up");
        let (_, forward) = ink.pointer(InkMessage { down: true, ..msg(5, false) }, 4);
        assert!(forward, "a plain contact afterwards paints");
    }

    #[test]
    fn leaving_range_or_window_releases_the_right_button() {
        let mut ink = InkPen::default();
        ink.pointer(msg(1, true), 0);
        assert_eq!(ink.pointer(InkMessage { in_range: false, ..msg(2, true) }, 1).0, vec![Synth::Move(2, 7), Synth::RightUp(2, 7)]);
        ink.pointer(msg(3, true), 2);
        assert_eq!(ink.leave(), vec![Synth::RightUp(3, 7)]);
        assert!(ink.leave().is_empty());
    }

    #[test]
    fn mouse_buttons_go_to_the_pen_while_it_is_in_use() {
        let mut ink = InkPen::default();
        assert_eq!(ink.mouse_button(false, 0), (None, false), "no pen yet: a plain mouse");
        ink.pointer(msg(30, false), 1000);
        assert_eq!(ink.mouse_button(false, 1100), (Some(Synth::Move(30, 7)), false), "middle click under the pen");
        assert_eq!(ink.mouse_button(false, 1000 + INK_RECENT_MS + 1), (None, false), "pen put away: the mouse");
        ink.pointer(msg(31, true), 2000);
        assert_eq!(ink.mouse_button(true, 2001), (None, true), "a duplicate right press from the driver");
        assert!(ink.recent(2001) && !ink.recent(2000 + INK_RECENT_MS + 1));
    }

    #[test]
    fn tablet_api_round_trips() {
        for api in TabletApi::ALL {
            assert_eq!(TabletApi::from_u8(api.to_u8()), api);
            assert_eq!(serde_json::from_str::<TabletApi>(&serde_json::to_string(&api).unwrap()).unwrap(), api);
        }
        assert_eq!(serde_json::to_string(&TabletApi::WindowsInk).unwrap(), "\"windows_ink\"");
        assert!(!TabletApi::WindowsInk.uses_wintab() && TabletApi::Auto.uses_wintab());
    }
}
