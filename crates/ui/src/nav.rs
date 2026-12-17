//! Viewport navigation schemes and continuous mode takeover (issues #80, #81).
//!
//! Everything here is pure (no egui types) so the mapping and the takeover rules are unit-tested.
//! `viewport.rs` only feeds in the held buttons / modifiers and the pointer position.

use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

/// Which mouse/modifier combinations navigate the 3D view. The wheel always zooms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavScheme {
    /// Alt+LMB or RMB orbit (Alt+Shift+LMB snaps every 90 degrees), MMB or Ctrl+Alt+LMB pan,
    /// Alt+RMB zoom; Shift+RMB rotates the environment (as in Painter), Shift+MMB turns only the
    /// key light. Ctrl+MMB (focus) and Ctrl+Alt+RMB (texture set) are clicks, not navigation.
    #[default]
    Painter,
    /// MMB or RMB orbit with no modifier (issue #806), Shift+MMB pan, Ctrl+MMB zoom; Shift+RMB
    /// rotates the environment.
    Blender,
}

impl NavScheme {
    pub const ALL: [NavScheme; 2] = [NavScheme::Painter, NavScheme::Blender];

    pub fn label(self) -> &'static str {
        match self {
            NavScheme::Painter => "Painter",
            NavScheme::Blender => "Blender",
        }
    }
    /// Text for the shortcuts window: (action, how).
    pub fn help(self) -> [(&'static str, &'static str); 4] {
        match self {
            NavScheme::Painter => [("Orbit", "Alt+LMB or RMB drag (add Shift to snap every 90°)"), ("Pan", "MMB or Ctrl+Alt+LMB drag"), ("Zoom", "Wheel or Alt+RMB drag"), ("Rotate environment", "Shift+RMB drag")],
            NavScheme::Blender => [("Orbit", "MMB, RMB or Alt+LMB drag (Alt+MMB click centers the view on the model)"), ("Pan", "Shift+MMB or Alt+Shift+LMB drag"), ("Zoom", "Wheel, Ctrl+MMB or Alt+Ctrl+LMB drag"), ("Rotate environment", "Shift+RMB drag")],
        }
    }
    /// Short orbit hint for the status bar.
    pub fn orbit_hint(self) -> &'static str {
        match self {
            NavScheme::Painter => "RMB orbit",
            NavScheme::Blender => "MMB or RMB orbit",
        }
    }
    /// Whether Alt is a navigation modifier (and so must not paint / open menus).
    /// Both schemes: Blender's Alt+LMB stands in for MMB (its "Emulate 3 Button Mouse", for pens).
    pub fn alt_navigates(self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavMode {
    None,
    Orbit,
    /// Orbit that snaps the view every 90 degrees (Painter's Alt+Shift+LMB).
    OrbitSnap,
    Pan,
    Zoom,
    /// Turn the key light around the model.
    Light,
    /// Turn the environment (HDRI / sky) around the model.
    Environment,
}

/// Held mouse buttons and modifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavInput {
    pub primary: bool,
    pub middle: bool,
    pub secondary: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// The navigation mode an input state means under `scheme`.
pub fn mode_for(scheme: NavScheme, i: NavInput) -> NavMode {
    match scheme {
        NavScheme::Painter => {
            if i.primary && i.alt && i.shift && !i.ctrl {
                NavMode::OrbitSnap
            } else if i.shift && i.secondary {
                NavMode::Environment
            } else if i.shift && i.middle {
                NavMode::Light
            } else if i.secondary && i.alt && i.ctrl {
                // Ctrl+Alt+RMB selects the texture set under the cursor.
                NavMode::None
            } else if i.secondary && i.alt {
                NavMode::Zoom
            } else if i.middle && i.ctrl && !i.alt {
                // Ctrl+MMB focuses the depth of field on the point under the cursor.
                NavMode::None
            } else if i.middle || (i.primary && i.alt && i.ctrl) {
                NavMode::Pan
            } else if (i.secondary && !i.ctrl) || (i.primary && i.alt) {
                // Ctrl+RMB is the brush size / hardness drag, not navigation.
                NavMode::Orbit
            } else {
                NavMode::None
            }
        }
        NavScheme::Blender => {
            // Alt+LMB acts as MMB, like Blender's "Emulate 3 Button Mouse" (issue #583): with a pen
            // Alt+drag orbits, Alt+Shift+drag pans and Alt+Ctrl+drag zooms.
            let middle = i.middle || (i.primary && i.alt);
            if i.shift && i.secondary && !middle {
                NavMode::Environment
            } else if i.secondary && !middle && !i.ctrl {
                // A plain right drag orbits too, so the view turns with no modifier on either
                // button (issue #806). Ctrl+RMB stays the brush size / hardness drag.
                NavMode::Orbit
            } else if !middle {
                NavMode::None
            } else if i.ctrl {
                NavMode::Zoom
            } else if i.shift {
                NavMode::Pan
            } else {
                NavMode::Orbit
            }
        }
    }
}

/// A mouse button of a rebindable camera gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl MouseButton {
    pub const ALL: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
    pub fn label(self) -> &'static str {
        match self {
            MouseButton::Left => "LMB",
            MouseButton::Middle => "MMB",
            MouseButton::Right => "RMB",
        }
    }
}

/// One mouse button with modifiers, e.g. Alt+LMB (Painter lists these among its editable shortcuts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseCombo {
    pub button: MouseButton,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl MouseCombo {
    pub const fn new(ctrl: bool, shift: bool, alt: bool, button: MouseButton) -> Self {
        Self { button, ctrl, shift, alt }
    }
    /// The left button without Alt belongs to the tools (paint, straight line, snapped line, pick):
    /// a camera gesture on it would run together with every brush stroke.
    pub fn paints(&self) -> bool {
        self.button == MouseButton::Left && !self.alt
    }
    pub fn label(&self) -> String {
        let mut s = String::new();
        for (on, name) in [(self.ctrl, "Ctrl+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if on {
                s.push_str(name);
            }
        }
        s.push_str(self.button.label());
        s
    }
    /// Reads [`MouseCombo::label`] back.
    pub fn parse(s: &str) -> Option<Self> {
        let mut c = MouseCombo::new(false, false, false, MouseButton::Left);
        let mut parts: Vec<&str> = s.trim().split('+').collect();
        let button = parts.pop()?;
        c.button = MouseButton::ALL.into_iter().find(|b| b.label().eq_ignore_ascii_case(button))?;
        for p in parts {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" => c.alt = true,
                _ => return None,
            }
        }
        Some(c)
    }
    /// The combination held, when exactly one mouse button is down.
    pub fn of(i: NavInput) -> Option<Self> {
        let button = match (i.primary, i.middle, i.secondary) {
            (true, false, false) => MouseButton::Left,
            (false, true, false) => MouseButton::Middle,
            (false, false, true) => MouseButton::Right,
            _ => return None,
        };
        Some(MouseCombo::new(i.ctrl, i.shift, i.alt, button))
    }
}

/// The camera gestures that can be rebound (Painter navigation), with their names.
pub const MOUSE_ACTIONS: [(NavMode, &str); 6] = [
    (NavMode::Orbit, "Camera rotate"),
    (NavMode::OrbitSnap, "Camera snap rotate"),
    (NavMode::Pan, "Camera translate"),
    (NavMode::Zoom, "Camera zoom"),
    (NavMode::Environment, "Rotate environment"),
    (NavMode::Light, "Rotate the key light"),
];

/// The Painter-navigation combinations of a gesture (what [`mode_for`] does without rebinds).
pub fn default_mouse(mode: NavMode) -> &'static [MouseCombo] {
    use MouseButton::*;
    const ORBIT: &[MouseCombo] = &[MouseCombo::new(false, false, true, Left), MouseCombo::new(false, false, false, Right)];
    const SNAP: &[MouseCombo] = &[MouseCombo::new(false, true, true, Left)];
    const PAN: &[MouseCombo] = &[MouseCombo::new(false, false, false, Middle), MouseCombo::new(false, false, true, Middle), MouseCombo::new(true, false, true, Left)];
    const ZOOM: &[MouseCombo] = &[MouseCombo::new(false, false, true, Right)];
    const ENV: &[MouseCombo] = &[MouseCombo::new(false, true, false, Right)];
    const LIGHT: &[MouseCombo] = &[MouseCombo::new(false, true, false, Middle)];
    match mode {
        NavMode::Orbit => ORBIT,
        NavMode::OrbitSnap => SNAP,
        NavMode::Pan => PAN,
        NavMode::Zoom => ZOOM,
        NavMode::Environment => ENV,
        NavMode::Light => LIGHT,
        NavMode::None => &[],
    }
}

fn mode_id(mode: NavMode) -> String {
    format!("{mode:?}")
}

/// Camera gestures the user rebound (Painter navigation only); saved by name, unknown names skipped.
/// Entries stay sorted by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, Vec<String>>", into = "BTreeMap<String, Vec<String>>")]
pub struct MouseBindings {
    entries: Vec<(NavMode, Vec<MouseCombo>)>,
}

impl From<BTreeMap<String, Vec<String>>> for MouseBindings {
    fn from(map: BTreeMap<String, Vec<String>>) -> Self {
        let mut b = MouseBindings::default();
        let mut seen: Vec<MouseCombo> = Vec::new();
        for (id, list) in map {
            let Some(mode) = MOUSE_ACTIONS.iter().map(|(m, _)| *m).find(|m| mode_id(*m) == id) else { continue };
            let combos = list
                .iter()
                .filter_map(|s| MouseCombo::parse(s))
                .filter(|c| if seen.contains(c) { false } else { seen.push(*c); true })
                .collect();
            b.entries.push((mode, combos));
        }
        b
    }
}

impl From<MouseBindings> for BTreeMap<String, Vec<String>> {
    fn from(b: MouseBindings) -> Self {
        b.entries.into_iter().map(|(m, l)| (mode_id(m), l.iter().map(MouseCombo::label).collect())).collect()
    }
}

impl MouseBindings {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn is_custom(&self, mode: NavMode) -> bool {
        self.entries.iter().any(|(m, _)| *m == mode)
    }
    fn owner(&self, c: MouseCombo) -> Option<NavMode> {
        self.entries.iter().find(|(_, l)| l.contains(&c)).map(|(m, _)| *m)
    }
    /// The combinations of `mode`: the user's when rebound, else Painter's minus the ones the
    /// user gave to another gesture.
    pub fn combos(&self, mode: NavMode) -> Vec<MouseCombo> {
        match self.entries.iter().find(|(m, _)| *m == mode) {
            Some((_, l)) => l.clone(),
            None => default_mouse(mode).iter().copied().filter(|c| self.owner(*c).is_none()).collect(),
        }
    }
    /// Replace every combination of `mode` by `combo`; returns the gesture that had it.
    pub fn rebind(&mut self, mode: NavMode, combo: MouseCombo) -> Option<NavMode> {
        let before = self
            .owner(combo)
            .or_else(|| MOUSE_ACTIONS.iter().map(|(m, _)| *m).find(|m| !self.is_custom(*m) && default_mouse(*m).contains(&combo)))
            .filter(|m| *m != mode);
        for (_, l) in &mut self.entries {
            l.retain(|c| *c != combo);
        }
        self.entries.retain(|(m, _)| *m != mode);
        // Kept sorted by name, as a saved file reads back, so equal bindings compare equal.
        let id = mode_id(mode);
        let at = self.entries.partition_point(|(m, _)| mode_id(*m) < id);
        self.entries.insert(at, (mode, vec![combo]));
        before
    }
    pub fn reset(&mut self, mode: NavMode) {
        self.entries.retain(|(m, _)| *m != mode);
    }
    pub fn reset_all(&mut self) {
        self.entries.clear();
    }
}

/// [`mode_for`] with the user's rebinds: a rebound combination wins; a gesture the user rebound
/// no longer answers to its old combinations. Rebinds apply to Painter navigation only.
pub fn mode_with(scheme: NavScheme, bindings: &MouseBindings, i: NavInput) -> NavMode {
    if scheme != NavScheme::Painter || bindings.is_empty() {
        return mode_for(scheme, i);
    }
    // A paint combination in a saved file is ignored (the editor refuses to store one).
    if let Some(mode) = MouseCombo::of(i).filter(|c| !c.paints()).and_then(|c| bindings.owner(c)) {
        return mode;
    }
    match mode_for(scheme, i) {
        m if bindings.is_custom(m) => NavMode::None,
        m => m,
    }
}

/// `angle` (radians) rounded to the nearest multiple of `step`.
pub fn snap_angle(angle: f32, step: f32) -> f32 {
    if step > 0.0 { (angle / step).round() * step } else { angle }
}

/// End point of a straight line from `from` towards `to` whose direction is snapped to
/// `step_deg` steps (Painter's Ctrl+Shift+click); the length is kept.
pub fn snap_line_end(from: Vec2, to: Vec2, step_deg: f32) -> Vec2 {
    let d = to - from;
    let len = d.length();
    if len <= f32::EPSILON {
        return to;
    }
    let a = snap_angle(d.y.atan2(d.x), step_deg.to_radians());
    from + Vec2::new(a.cos(), a.sin()) * len
}

/// A navigation drag in progress. The pointer position is the drag origin; when the mode changes
/// the origin is rebased to the current position, so the new mode starts from where the pointer
/// is now and the camera does not jump.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavDrag {
    mode: NavMode,
    origin: Vec2,
}

impl NavDrag {
    /// Start tracking at `pos`; `None` if the input is not a navigation combination.
    pub fn begin(scheme: NavScheme, input: NavInput, pos: Vec2) -> Option<Self> {
        Self::begin_with(scheme, &MouseBindings::default(), input, pos)
    }
    /// [`NavDrag::begin`] with the user's mouse rebinds.
    pub fn begin_with(scheme: NavScheme, bindings: &MouseBindings, input: NavInput, pos: Vec2) -> Option<Self> {
        let mode = mode_with(scheme, bindings, input);
        (mode != NavMode::None).then_some(Self { mode, origin: pos })
    }
    pub fn mode(&self) -> NavMode {
        self.mode
    }
    /// Advance one frame. Returns the mode to apply and the pointer movement since the last
    /// step in that mode (zero on the frame a takeover happens), or `None` when the drag ended
    /// (no navigation combination is held any more).
    pub fn step(&mut self, scheme: NavScheme, input: NavInput, pos: Vec2) -> Option<(NavMode, Vec2)> {
        self.step_with(scheme, &MouseBindings::default(), input, pos)
    }
    /// [`NavDrag::step`] with the user's mouse rebinds.
    pub fn step_with(&mut self, scheme: NavScheme, bindings: &MouseBindings, input: NavInput, pos: Vec2) -> Option<(NavMode, Vec2)> {
        let mode = mode_with(scheme, bindings, input);
        if mode == NavMode::None {
            return None;
        }
        let delta = if mode == self.mode { pos - self.origin } else { Vec2::ZERO };
        self.mode = mode;
        self.origin = pos;
        Some((mode, delta))
    }
}

/// Painter's Settings > General > Camera: how fast the 3D view turns and zooms, and which way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraSpeed {
    /// Orbit speed multiplier.
    pub rotation: f32,
    /// Zoom-drag speed multiplier, and dragging the other way to zoom in.
    pub zoom: f32,
    pub zoom_invert: bool,
    /// Which way a zoom drag is read (Painter's Navigation > Zoom > Zoom axis, issue #795).
    pub zoom_axis: ZoomAxis,
    /// Mouse wheel zoom speed multiplier, and turning the wheel the other way to zoom in.
    pub wheel: f32,
    pub wheel_invert: bool,
}

impl Default for CameraSpeed {
    fn default() -> Self {
        Self { rotation: 1.0, zoom: 1.0, zoom_invert: false, zoom_axis: ZoomAxis::Vertical, wheel: 1.0, wheel_invert: false }
    }
}

/// The drag direction that zooms the 3D view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZoomAxis {
    /// Down zooms out, up zooms in.
    #[default]
    Vertical,
    /// Left zooms out, right zooms in.
    Horizontal,
}

impl ZoomAxis {
    pub const ALL: [ZoomAxis; 2] = [ZoomAxis::Vertical, ZoomAxis::Horizontal];
    pub fn label(self) -> &'static str {
        match self { ZoomAxis::Vertical => "Vertical", ZoomAxis::Horizontal => "Horizontal" }
    }
}

/// Range of the speed multipliers.
pub const CAMERA_SPEED_RANGE: std::ops::RangeInclusive<f32> = 0.1..=5.0;

impl CameraSpeed {
    fn clamped(v: f32) -> f32 {
        if v.is_finite() { v.clamp(*CAMERA_SPEED_RANGE.start(), *CAMERA_SPEED_RANGE.end()) } else { 1.0 }
    }

    /// An orbit drag of `d` pixels, scaled by the rotation speed.
    pub fn orbit(&self, d: Vec2) -> Vec2 {
        d * Self::clamped(self.rotation)
    }

    /// Distance factor of a zoom drag of `d` pixels along the zoom axis: down (vertical) or left
    /// (horizontal) zooms out unless inverted.
    pub fn drag_zoom(&self, d: Vec2) -> f32 {
        let sign = if self.zoom_invert { -1.0 } else { 1.0 };
        let along = match self.zoom_axis { ZoomAxis::Vertical => d.y, ZoomAxis::Horizontal => -d.x };
        (along * 0.01 * Self::clamped(self.zoom) * sign).exp()
    }

    /// Distance factor of a wheel step in the 3D view. `scroll` is egui's: > 0 when the wheel
    /// turns forward (away from you). As in Painter, forward comes closer (zooms in) unless
    /// "Invert zoom" is on.
    pub fn wheel_zoom(&self, scroll: f32) -> f32 {
        let sign = if self.wheel_invert { -1.0 } else { 1.0 };
        (-scroll * 0.0015 * Self::clamped(self.wheel) * sign).exp()
    }

    /// Magnification factor of a wheel step in the 2D view: the same direction, speed and
    /// "Invert zoom" as the 3D view (forward = bigger).
    pub fn wheel_magnify_2d(&self, scroll: f32) -> f32 {
        let sign = if self.wheel_invert { -1.0 } else { 1.0 };
        (scroll * 0.002 * Self::clamped(self.wheel) * sign).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Discord report (2026-11): the wheel was said to zoom the wrong way. Painter (and Designer:
    /// "Mouse wheel up: Zoom in") zoom in when the wheel turns forward; egui reports that as a
    /// positive scroll. Both views must agree, and "Invert zoom" must flip both.
    #[test]
    fn wheel_forward_zooms_in_in_both_views_and_invert_zoom_flips_both() {
        let forward = 120.0;
        let d = CameraSpeed::default();
        assert!(d.wheel_zoom(forward) < 1.0, "3D: forward brings the camera closer");
        assert!(d.wheel_magnify_2d(forward) > 1.0, "2D: forward makes the UV view bigger");
        assert!(d.wheel_zoom(-forward) > 1.0 && d.wheel_magnify_2d(-forward) < 1.0, "backward zooms out in both");
        let inv = CameraSpeed { wheel_invert: true, ..d };
        assert!(inv.wheel_zoom(forward) > 1.0, "3D inverted: forward moves away");
        assert!(inv.wheel_magnify_2d(forward) < 1.0, "2D inverted: forward makes the view smaller");
        assert!((d.wheel_magnify_2d(forward) - (forward * 0.002f32).exp()).abs() < 1e-6, "speed 1 keeps the old 2D step");
        let slow = CameraSpeed { wheel: 0.5, ..d };
        assert!((slow.wheel_magnify_2d(forward).ln() - forward * 0.001).abs() < 1e-5, "the wheel speed applies to the 2D view");
    }

    #[test]
    fn camera_speeds_scale_and_invert_the_navigation() {
        let normal = CameraSpeed::default();
        // The defaults are the factors the 3D view always used.
        assert_eq!(normal.orbit(Vec2::new(10.0, -4.0)), Vec2::new(10.0, -4.0));
        assert_eq!(normal.drag_zoom(Vec2::new(7.0, 20.0)), (20.0f32 * 0.01).exp());
        assert_eq!(normal.wheel_zoom(50.0), (-50.0f32 * 0.0015).exp());
        assert!(normal.wheel_zoom(50.0) < 1.0, "wheel up comes closer");
        let fast = CameraSpeed { rotation: 2.0, zoom: 3.0, wheel: 0.5, ..normal };
        assert_eq!(fast.orbit(Vec2::new(10.0, -4.0)), Vec2::new(20.0, -8.0));
        assert!((fast.drag_zoom(Vec2::new(7.0, 20.0)).ln() - 3.0 * normal.drag_zoom(Vec2::new(7.0, 20.0)).ln()).abs() < 1e-5);
        assert!((fast.wheel_zoom(50.0).ln() - 0.5 * normal.wheel_zoom(50.0).ln()).abs() < 1e-5);
        let inverted = CameraSpeed { zoom_invert: true, wheel_invert: true, ..normal };
        assert!((inverted.drag_zoom(Vec2::new(7.0, 20.0)) * normal.drag_zoom(Vec2::new(7.0, 20.0)) - 1.0).abs() < 1e-5, "the drag goes the other way");
        assert!(inverted.wheel_zoom(50.0) > 1.0, "wheel up moves away");
        // Out-of-range or broken values stay usable.
        let wild = CameraSpeed { rotation: 100.0, zoom: f32::NAN, wheel: -3.0, ..normal };
        assert_eq!(wild.orbit(Vec2::X), Vec2::X * 5.0);
        assert_eq!(wild.drag_zoom(Vec2::new(7.0, 20.0)), normal.drag_zoom(Vec2::new(7.0, 20.0)));
        assert!((wild.wheel_zoom(50.0).ln() - 0.1 * normal.wheel_zoom(50.0).ln()).abs() < 1e-5);
        // Horizontal zoom axis (issue #795): right comes closer, a vertical drag does nothing.
        let horizontal = CameraSpeed { zoom_axis: ZoomAxis::Horizontal, ..normal };
        assert_eq!(horizontal.drag_zoom(Vec2::new(-20.0, 7.0)), normal.drag_zoom(Vec2::new(7.0, 20.0)));
        assert!(horizontal.drag_zoom(Vec2::new(20.0, 0.0)) < 1.0, "right zooms in");
        assert_eq!(horizontal.drag_zoom(Vec2::new(0.0, 30.0)), 1.0);
        // Saved preferences from before keep the vertical axis.
        let old: CameraSpeed = serde_json::from_str(r#"{"rotation":1.0,"zoom":2.0}"#).unwrap();
        assert_eq!(old.zoom_axis, ZoomAxis::Vertical);
        // Older preference files without the group load the defaults.
        let p: crate::recovery::Preferences = serde_json::from_str(r#"{"nav_scheme":"Painter"}"#).unwrap();
        assert_eq!(p.camera_speed, normal);
    }

    fn inp(p: bool, m: bool, s: bool, shift: bool, ctrl: bool, alt: bool) -> NavInput {
        NavInput { primary: p, middle: m, secondary: s, shift, ctrl, alt }
    }
    const NONE: NavInput = NavInput { primary: false, middle: false, secondary: false, shift: false, ctrl: false, alt: false };

    #[test]
    fn painter_mapping() {
        let p = NavScheme::Painter;
        assert_eq!(mode_for(p, NONE), NavMode::None);
        assert_eq!(mode_for(p, inp(true, false, false, false, false, false)), NavMode::None, "plain LMB paints");
        assert_eq!(mode_for(p, inp(true, false, false, false, false, true)), NavMode::Orbit);
        assert_eq!(mode_for(p, inp(false, false, true, false, false, false)), NavMode::Orbit);
        assert_eq!(mode_for(p, inp(false, true, false, false, false, false)), NavMode::Pan);
        assert_eq!(mode_for(p, inp(false, true, false, false, false, true)), NavMode::Pan);
        assert_eq!(mode_for(p, inp(false, false, true, false, false, true)), NavMode::Zoom);
        assert_eq!(mode_for(p, inp(false, false, true, true, false, false)), NavMode::Environment, "Shift+RMB rotates the environment (Painter)");
        assert_eq!(mode_for(p, inp(false, true, false, true, false, false)), NavMode::Light, "Shift+MMB turns only the key light");
    }

    #[test]
    fn painter_ctrl_alt_lmb_pans_and_ctrl_rmb_is_left_for_the_brush() {
        let p = NavScheme::Painter;
        assert_eq!(mode_for(p, inp(true, false, false, false, true, true)), NavMode::Pan);
        assert_eq!(mode_for(p, inp(true, false, false, false, true, false)), NavMode::None, "Ctrl+LMB adjusts the brush");
        assert_eq!(mode_for(p, inp(false, false, true, false, true, false)), NavMode::None, "Ctrl+RMB adjusts the brush");
        assert_eq!(mode_for(p, inp(false, false, true, false, true, true)), NavMode::None, "Ctrl+Alt+RMB selects a texture set");
        assert_eq!(mode_for(p, inp(false, true, false, false, true, false)), NavMode::None, "Ctrl+MMB sets the focus");
        assert_eq!(mode_for(p, inp(false, true, false, false, true, true)), NavMode::Pan, "Alt+MMB pans whatever else is held");
    }

    #[test]
    fn painter_alt_shift_lmb_snaps_the_orbit() {
        let p = NavScheme::Painter;
        assert_eq!(mode_for(p, inp(true, false, false, true, false, true)), NavMode::OrbitSnap);
        assert_eq!(mode_for(p, inp(true, false, false, false, false, true)), NavMode::Orbit, "without Shift it orbits freely");
        assert_eq!(mode_for(p, inp(true, false, false, true, false, false)), NavMode::None, "Shift+LMB is the straight line");
        assert_eq!(mode_for(NavScheme::Blender, inp(true, false, false, true, false, true)), NavMode::Pan, "Blender: Alt+Shift+LMB is Shift+MMB");
        // Releasing Shift mid-drag continues as a free orbit with no jump.
        let mut d = NavDrag::begin(p, inp(true, false, false, true, false, true), Vec2::ZERO).unwrap();
        assert_eq!(d.step(p, inp(true, false, false, true, false, true), Vec2::new(8.0, 0.0)), Some((NavMode::OrbitSnap, Vec2::new(8.0, 0.0))));
        assert_eq!(d.step(p, inp(true, false, false, false, false, true), Vec2::new(20.0, 0.0)), Some((NavMode::Orbit, Vec2::ZERO)));
    }

    #[test]
    fn straight_lines_snap_to_fifteen_degrees_and_keep_their_length() {
        let from = Vec2::new(100.0, 100.0);
        let end = snap_line_end(from, Vec2::new(200.0, 104.0), 15.0);
        assert!((end - Vec2::new(from.x + (end - from).length(), 100.0)).length() < 1e-3, "nearly horizontal becomes horizontal: {end}");
        assert!(((end - from).length() - Vec2::new(100.0, 4.0).length()).abs() < 1e-3);
        let diagonal = snap_line_end(from, Vec2::new(150.0, 148.0), 15.0) - from;
        assert!((diagonal.x - diagonal.y).abs() < 1e-3, "close to 45 degrees snaps to it: {diagonal}");
        let up = snap_line_end(from, Vec2::new(103.0, 20.0), 15.0) - from;
        assert!(up.x.abs() < 1e-3 && up.y < 0.0);
        assert_eq!(snap_line_end(from, from, 15.0), from, "a zero-length line stays put");
        assert!((snap_angle(0.30, 15f32.to_radians()) - 15f32.to_radians()).abs() < 1e-6);
        assert!((snap_angle(-1.60, std::f32::consts::FRAC_PI_2) + std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn blender_mapping() {
        let b = NavScheme::Blender;
        assert_eq!(mode_for(b, NONE), NavMode::None);
        assert_eq!(mode_for(b, inp(false, true, false, false, false, false)), NavMode::Orbit);
        assert_eq!(mode_for(b, inp(false, true, false, true, false, false)), NavMode::Pan);
        assert_eq!(mode_for(b, inp(false, true, false, false, true, false)), NavMode::Zoom);
        assert_eq!(mode_for(b, inp(false, true, false, true, true, false)), NavMode::Zoom, "ctrl wins");
        // Alt+LMB stands in for MMB (Blender's Emulate 3 Button Mouse, issue #583).
        assert_eq!(mode_for(b, inp(true, false, false, false, false, true)), NavMode::Orbit, "Alt+LMB orbits");
        assert_eq!(mode_for(b, inp(true, false, false, true, false, true)), NavMode::Pan, "Alt+Shift+LMB pans");
        assert_eq!(mode_for(b, inp(true, false, false, false, true, true)), NavMode::Zoom, "Alt+Ctrl+LMB zooms");
        assert_eq!(mode_for(b, inp(true, false, false, false, false, false)), NavMode::None, "plain LMB paints");
        assert_eq!(mode_for(b, inp(true, false, false, true, false, false)), NavMode::None, "Shift+LMB is the straight line");
        assert!(b.alt_navigates(), "Alt+LMB must not paint under Blender navigation");
        // A plain RMB drag orbits too (issue #806); Ctrl+RMB stays the brush size / hardness drag.
        assert_eq!(mode_for(b, inp(false, false, true, false, false, false)), NavMode::Orbit, "RMB orbits");
        assert_eq!(mode_for(b, inp(false, false, true, false, false, true)), NavMode::Orbit, "Alt+RMB orbits");
        assert_eq!(mode_for(b, inp(false, false, true, false, true, false)), NavMode::None, "Ctrl+RMB adjusts the brush");
        assert_eq!(mode_for(b, inp(false, true, true, false, false, false)), NavMode::Orbit, "MMB and RMB together orbit");
        assert_eq!(mode_for(b, inp(false, false, false, true, true, false)), NavMode::None, "modifiers alone");
        assert_eq!(mode_for(b, inp(false, false, true, true, false, false)), NavMode::Environment, "Shift+RMB rotates the environment");
    }

    #[test]
    fn same_mode_moves_by_pointer_delta() {
        let m = inp(false, true, false, false, false, false);
        let mut d = NavDrag::begin(NavScheme::Blender, m, Vec2::new(10.0, 10.0)).unwrap();
        assert_eq!(d.step(NavScheme::Blender, m, Vec2::new(14.0, 13.0)), Some((NavMode::Orbit, Vec2::new(4.0, 3.0))));
        assert_eq!(d.step(NavScheme::Blender, m, Vec2::new(14.0, 20.0)), Some((NavMode::Orbit, Vec2::new(0.0, 7.0))));
    }

    #[test]
    fn takeover_pan_to_zoom_has_no_jump() {
        let s = NavScheme::Blender;
        let pan = inp(false, true, false, true, false, false);
        let zoom = inp(false, true, false, true, true, false);
        let mut d = NavDrag::begin(s, pan, Vec2::ZERO).unwrap();
        assert_eq!(d.step(s, pan, Vec2::new(100.0, 0.0)), Some((NavMode::Pan, Vec2::new(100.0, 0.0))));
        // ctrl pressed while the pointer is far from where the drag began
        assert_eq!(d.step(s, zoom, Vec2::new(100.0, 5.0)), Some((NavMode::Zoom, Vec2::ZERO)));
        assert_eq!(d.mode(), NavMode::Zoom);
        // zoom continues from the takeover position, not from the original origin
        assert_eq!(d.step(s, zoom, Vec2::new(100.0, 12.0)), Some((NavMode::Zoom, Vec2::new(0.0, 7.0))));
        // release ctrl: back to pan, again with no jump
        assert_eq!(d.step(s, pan, Vec2::new(90.0, 12.0)), Some((NavMode::Pan, Vec2::ZERO)));
        assert_eq!(d.step(s, pan, Vec2::new(95.0, 12.0)), Some((NavMode::Pan, Vec2::new(5.0, 0.0))));
    }

    #[test]
    fn takeover_across_buttons_painter() {
        let s = NavScheme::Painter;
        let orbit = inp(false, false, true, false, false, false);
        let zoom = inp(false, false, true, false, false, true);
        let pan = inp(false, true, true, false, false, false);
        let mut d = NavDrag::begin(s, orbit, Vec2::ZERO).unwrap();
        d.step(s, orbit, Vec2::new(30.0, 30.0));
        assert_eq!(d.step(s, zoom, Vec2::new(50.0, 60.0)), Some((NavMode::Zoom, Vec2::ZERO)), "alt added mid orbit");
        assert_eq!(d.step(s, orbit, Vec2::new(55.0, 60.0)), Some((NavMode::Orbit, Vec2::ZERO)), "alt released");
        assert_eq!(d.step(s, pan, Vec2::new(70.0, 70.0)), Some((NavMode::Pan, Vec2::ZERO)), "MMB added");
        assert_eq!(d.step(s, pan, Vec2::new(71.0, 72.0)), Some((NavMode::Pan, Vec2::new(1.0, 2.0))));
    }

    #[test]
    fn drag_ends_when_nothing_navigates() {
        let s = NavScheme::Blender;
        let m = inp(false, true, false, false, false, false);
        let mut d = NavDrag::begin(s, m, Vec2::ZERO).unwrap();
        assert_eq!(d.step(s, NONE, Vec2::new(5.0, 5.0)), None);
        assert!(NavDrag::begin(s, NONE, Vec2::ZERO).is_none());
    }

    #[test]
    fn preferences_without_the_field_load_as_painter() {
        let p: crate::recovery::Preferences = serde_json::from_str(r#"{"ui_size_percent":100}"#).unwrap();
        assert_eq!(p.nav_scheme, NavScheme::Painter);
        let p: crate::recovery::Preferences = serde_json::from_str(r#"{"nav_scheme":"Blender"}"#).unwrap();
        assert_eq!(p.nav_scheme, NavScheme::Blender);
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<crate::recovery::Preferences>(&json).unwrap(), p);
    }

    #[test]
    fn help_text_follows_the_scheme() {
        assert!(NavScheme::Blender.help().iter().any(|(_, h)| h.contains("Shift+MMB")));
        assert!(NavScheme::Painter.help().iter().any(|(_, h)| h.contains("Alt+LMB")));
        assert!(NavScheme::Painter.help().iter().any(|(_, h)| h.contains("snap every 90")));
        for scheme in NavScheme::ALL {
            assert!(scheme.help().contains(&("Rotate environment", "Shift+RMB drag")), "{scheme:?} lists the environment rotation");
        }
    }
    #[test]
    fn without_rebinds_every_listed_default_combination_does_its_gesture() {
        let none = MouseBindings::default();
        for (mode, _) in MOUSE_ACTIONS {
            assert_eq!(none.combos(mode), default_mouse(mode));
            for c in default_mouse(mode) {
                let i = NavInput { primary: c.button == MouseButton::Left, middle: c.button == MouseButton::Middle, secondary: c.button == MouseButton::Right, shift: c.shift, ctrl: c.ctrl, alt: c.alt };
                assert_eq!(mode_for(NavScheme::Painter, i), mode, "{}", c.label());
                assert_eq!(mode_with(NavScheme::Painter, &none, i), mode);
                assert_eq!(MouseCombo::parse(&c.label()), Some(*c));
            }
        }
        assert_eq!(MouseCombo::parse("Hyper+LMB"), None);
        assert_eq!(MouseCombo::of(inp(true, false, true, false, false, false)), None, "two buttons are not one combination");
    }

    #[test]
    fn a_rebound_camera_gesture_takes_its_new_combination_and_drops_the_old_ones() {
        let p = NavScheme::Painter;
        let mut b = MouseBindings::default();
        // Zoom on Ctrl+Shift+RMB instead of Alt+RMB.
        assert_eq!(b.rebind(NavMode::Zoom, MouseCombo::new(true, true, false, MouseButton::Right)), None);
        assert_eq!(mode_with(p, &b, inp(false, false, true, true, true, false)), NavMode::Zoom);
        assert_eq!(mode_with(p, &b, inp(false, false, true, false, false, true)), NavMode::None, "Alt+RMB no longer zooms");
        assert_eq!(mode_with(p, &b, inp(false, false, true, false, false, false)), NavMode::Orbit, "other gestures keep their combinations");
        // Taking RMB for the environment moves it away from the orbit.
        assert_eq!(b.rebind(NavMode::Environment, MouseCombo::new(false, false, false, MouseButton::Right)), Some(NavMode::Orbit));
        assert_eq!(mode_with(p, &b, inp(false, false, true, false, false, false)), NavMode::Environment);
        assert_eq!(b.combos(NavMode::Orbit), [MouseCombo::new(false, false, true, MouseButton::Left)]);
        // Blender navigation ignores the rebinds.
        assert_eq!(mode_with(NavScheme::Blender, &b, inp(false, true, false, false, false, false)), NavMode::Orbit);
        let json = serde_json::to_string(&b).unwrap();
        assert_eq!(json, r#"{"Environment":["RMB"],"Zoom":["Ctrl+Shift+RMB"]}"#);
        assert_eq!(serde_json::from_str::<MouseBindings>(&json).unwrap(), b);
        assert!(serde_json::from_str::<MouseBindings>(r#"{"Teleport":["LMB"],"Zoom":["Hyper+RMB"]}"#).unwrap().combos(NavMode::Zoom).is_empty());
        b.reset(NavMode::Zoom);
        assert_eq!(mode_with(p, &b, inp(false, false, true, false, false, true)), NavMode::Zoom);
        b.reset_all();
        assert!(b.is_empty());
        let mut d = NavDrag::begin_with(p, &b, inp(false, false, true, false, false, false), Vec2::ZERO).unwrap();
        assert_eq!(d.step_with(p, &b, inp(false, false, true, false, false, false), Vec2::X).map(|s| s.0), Some(NavMode::Orbit));
    }
}
