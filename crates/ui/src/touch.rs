//! Native touchscreen gestures for the 3D and 2D views (issue #805).
//!
//! egui-winit turns the first finger on a touchscreen into a mouse: a finger on the 3D view
//! painted, and a second finger did nothing. With Settings > General > Touch input on "Camera
//! only" (the default), [`TouchNav::filter`] runs on the raw input before egui sees it and takes
//! every finger that lands on a view (or joins a gesture already running there) away from the
//! pointer: its touch and the mouse events egui-winit made for it are removed, and its movement
//! becomes a [`TouchMotion`] the view reads with [`TouchNav::take`]:
//!
//! * 3D view: one finger orbits, two fingers pan, pinch to zoom and twist to turn, three pan.
//! * 2D view: one or more fingers pan, two pinch to zoom and twist to turn the texture.
//!
//! Fingers that land on panels, menus or a floating window stay a mouse (taps, sliders, scroll).
//! A pen is never a finger: native tablet touches, contacts that report a force and Windows Ink
//! pointers pass through untouched, so the pen paints. On Windows only pointers the window
//! procedure saw as `PT_TOUCH` are fingers ([`crate::tablet::pointer_kind`]); a mouse sent as
//! pointer messages is never one (issue #814). "Like a mouse" keeps the old behaviour (a finger clicks and paints).

use egui::{Event, LayerId, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase, Vec2};
use serde::{Deserialize, Serialize};

/// What a finger on a touchscreen does (Settings > General > Touch input).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchMode {
    /// Fingers move the camera of the 3D and 2D views; only a pen (or the mouse) paints.
    #[default]
    CameraOnly,
    /// A finger is a mouse: it clicks, drags and paints, as before touch gestures existed.
    Mouse,
}

impl TouchMode {
    pub const ALL: [TouchMode; 2] = [TouchMode::CameraOnly, TouchMode::Mouse];

    pub fn label(self) -> &'static str {
        match self {
            TouchMode::CameraOnly => "Camera only",
            TouchMode::Mouse => "Like a mouse",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            TouchMode::CameraOnly => "Fingers on the 3D view orbit (1 finger), pan, pinch to zoom and twist (2 fingers) or pan (3 fingers). In the 2D view they pan, pinch and twist. Only a pen or the mouse paints. Fingers on panels still click.",
            TouchMode::Mouse => "A finger works like the left mouse button everywhere: it clicks, and it paints on the 3D and 2D views.",
        }
    }
}

/// Which view a rectangle belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    View3d,
    View2d,
}

/// Finger movement over one view during one frame. Distances are in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchMotion {
    /// Movement of a lone finger.
    pub one: Vec2,
    /// Movement of the centre of two or more fingers.
    pub multi: Vec2,
    /// Pinch: how many times further apart two fingers are now (above 1: spread, zoom in).
    pub zoom: f32,
    /// Twist of two fingers, radians, clockwise on screen.
    pub twist: f32,
    /// Centre of the fingers (zoom and twist turn about it).
    pub centre: Pos2,
    /// A gesture started on the view this frame, where its first finger landed.
    pub began: Option<Pos2>,
    /// Most fingers down at once during the frame.
    pub fingers: usize,
}

impl Default for TouchMotion {
    fn default() -> Self {
        Self { one: Vec2::ZERO, multi: Vec2::ZERO, zoom: 1.0, twist: 0.0, centre: Pos2::ZERO, began: None, fingers: 0 }
    }
}

impl TouchMotion {
    pub fn is_still(&self) -> bool {
        self.one == Vec2::ZERO && self.multi == Vec2::ZERO && self.zoom == 1.0 && self.twist == 0.0
    }
}

#[derive(Default)]
pub struct TouchNav {
    /// Views drawn in the previous frame and the ones drawn so far in this frame.
    views: Vec<(Rect, LayerId, ViewKind)>,
    next_views: Vec<(Rect, LayerId, ViewKind)>,
    /// Fingers of the running gesture, in the order they landed, and where they are.
    fingers: Vec<(TouchId, Pos2)>,
    /// The view the running gesture belongs to.
    view: Option<Rect>,
    /// This frame's movement, waiting for the view to take it.
    motion: Option<(Rect, TouchMotion)>,
}

impl std::fmt::Debug for TouchNav {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TouchNav").field("fingers", &self.fingers.len()).finish()
    }
}

/// Whether a touch contact is a finger (not a pen, and not a mouse sent as pointer messages).
pub fn is_finger(device: TouchDeviceId, id: TouchId, force: Option<f32>) -> bool {
    finger_by(device, force, crate::tablet::pointer_kind(id), crate::tablet::pointer_kinds_known())
}

/// [`is_finger`] from what the platform backend knows: `kind` of this contact, and whether it
/// reports the kind of every pointer (Windows). There only a contact it saw as a finger is one:
/// winit makes a touch of every pointer message, the mouse's too when `EnableMouseInPointer` is
/// on, and taking those for fingers turned every mouse button into an orbit (issue #814).
fn finger_by(device: TouchDeviceId, force: Option<f32>, kind: Option<crate::tablet::PointerKind>, kinds_known: bool) -> bool {
    use crate::tablet::PointerKind;
    if device == crate::tablet::TABLET_DEVICE || force.is_some_and(|f| f > 0.0) {
        return false;
    }
    match kind {
        Some(k) => k == PointerKind::Finger,
        None => !kinds_known,
    }
}

/// Centre, spread (mean distance to the centre) and the angle from the first to the second finger.
fn shape(fingers: &[(TouchId, Pos2)]) -> (Pos2, f32, f32) {
    let n = fingers.len().max(1) as f32;
    let sum = fingers.iter().fold(Vec2::ZERO, |s, (_, p)| s + p.to_vec2());
    let centre = (sum / n).to_pos2();
    let spread = fingers.iter().map(|(_, p)| (*p - centre).length()).sum::<f32>() / n;
    let angle = match fingers {
        [(_, a), (_, b), ..] => (*b - *a).angle(),
        _ => 0.0,
    };
    (centre, spread, angle)
}

/// Angle difference folded into -π..π.
fn wrap(a: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (a + PI).rem_euclid(TAU) - PI
}

impl TouchNav {
    /// A view drawn this frame takes the fingers that land on it from the next frame on.
    pub fn add_view(&mut self, rect: Rect, layer: LayerId, kind: ViewKind) {
        self.next_views.push((rect, layer, kind));
    }

    /// Start of a frame: the views registered during the last one become the ones that take fingers.
    pub fn begin_frame(&mut self) {
        self.views = std::mem::take(&mut self.next_views);
    }

    /// Fingers are down on a view (it must not hover a brush cursor or start a stroke).
    pub fn active(&self) -> bool {
        !self.fingers.is_empty()
    }

    fn view_at(&self, pos: Pos2, layer_at: &dyn Fn(Pos2) -> Option<LayerId>) -> Option<Rect> {
        self.views.iter().find(|(rect, layer, _)| rect.contains(pos) && layer_at(pos) == Some(*layer)).map(|(r, _, _)| *r)
    }

    /// The finger movement over the view drawn at `rect` this frame, once.
    pub fn take(&mut self, rect: Rect) -> Option<TouchMotion> {
        // The view may have moved by a fraction of a point since the gesture began.
        if self.motion.is_some_and(|(r, _)| rect.contains(r.center())) {
            return self.motion.take().map(|(_, m)| m);
        }
        None
    }

    /// Rewrite this frame's input events (see the module documentation).
    pub fn filter(&mut self, events: &mut Vec<Event>, mode: TouchMode, layer_at: &dyn Fn(Pos2) -> Option<LayerId>) {
        self.motion = None;
        if mode == TouchMode::Mouse {
            self.fingers.clear();
            self.view = None;
            return;
        }
        if !events.iter().any(|e| matches!(e, Event::Touch { .. })) {
            return;
        }
        let input = std::mem::take(events);
        let mut out = Vec::with_capacity(input.len());
        // The mouse events egui-winit adds right after a taken finger's touch belong to it.
        let mut drop_pointer = false;
        for event in input {
            match &event {
                Event::Touch { device_id, id, phase, pos, force } if is_finger(*device_id, *id, *force) => {
                    let taken = self.fingers.iter().any(|(f, _)| f == id);
                    match phase {
                        TouchPhase::Start if !taken => {
                            let view = self.view.or_else(|| self.view_at(*pos, layer_at));
                            if let Some(rect) = view {
                                let began = self.view.is_none();
                                self.view = Some(rect);
                                self.fingers.push((*id, *pos));
                                let (centre, count) = (shape(&self.fingers).0, self.fingers.len());
                                let m = self.motion_for(rect);
                                if began {
                                    m.began = Some(*pos);
                                }
                                m.centre = centre;
                                m.fingers = m.fingers.max(count);
                                drop_pointer = true;
                                continue;
                            }
                        }
                        TouchPhase::Move if taken => {
                            self.step(*id, *pos);
                            drop_pointer = true;
                            continue;
                        }
                        TouchPhase::End | TouchPhase::Cancel if taken => {
                            self.step(*id, *pos);
                            self.fingers.retain(|(f, _)| f != id);
                            if self.fingers.is_empty() {
                                self.view = None;
                            }
                            drop_pointer = true;
                            continue;
                        }
                        _ => {}
                    }
                    drop_pointer = false;
                }
                Event::Touch { .. } => drop_pointer = false,
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone if drop_pointer => continue,
                _ => {}
            }
            out.push(event);
        }
        *events = out;
    }

    fn motion_for(&mut self, rect: Rect) -> &mut TouchMotion {
        &mut self.motion.get_or_insert_with(|| (rect, TouchMotion::default())).1
    }

    /// Finger `id` moved to `pos`: add the change of the fingers' shape to this frame's motion.
    fn step(&mut self, id: TouchId, pos: Pos2) {
        let Some(rect) = self.view else { return };
        let (c0, s0, a0) = shape(&self.fingers);
        if let Some(f) = self.fingers.iter_mut().find(|(f, _)| *f == id) {
            f.1 = pos;
        }
        let (c1, s1, a1) = shape(&self.fingers);
        let n = self.fingers.len();
        let m = self.motion_for(rect);
        m.centre = c1;
        m.fingers = m.fingers.max(n);
        if n == 1 {
            m.one += c1 - c0;
            return;
        }
        m.multi += c1 - c0;
        // Pinch and twist need two fingers far enough apart to measure; three or more only pan.
        if n == 2 && s0 > 2.0 && s1 > 2.0 {
            m.zoom *= s1 / s0;
            m.twist += wrap(a1 - a0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Modifiers, PointerButton};

    fn finger(id: u64, phase: TouchPhase, x: f32, y: f32) -> Event {
        Event::Touch { device_id: TouchDeviceId(7), id: TouchId(id), phase, pos: pos2(x, y), force: None }
    }

    fn view_layer() -> LayerId {
        LayerId::background()
    }

    /// A 3D view at (0,0)-(400,300) registered in the last frame.
    fn nav() -> TouchNav {
        let mut nav = TouchNav::default();
        nav.add_view(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0)), view_layer(), ViewKind::View3d);
        nav.begin_frame();
        nav
    }

    fn run(nav: &mut TouchNav, mut events: Vec<Event>) -> Vec<Event> {
        let layer_at = |_: Pos2| Some(view_layer());
        nav.filter(&mut events, TouchMode::CameraOnly, &layer_at);
        events
    }

    fn rect() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))
    }

    #[test]
    fn one_finger_on_the_view_orbits_and_never_reaches_the_pointer() {
        let mut nav = nav();
        let press = Event::PointerButton { pos: pos2(100.0, 100.0), button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
        let left = run(&mut nav, vec![finger(1, TouchPhase::Start, 100.0, 100.0), Event::PointerMoved(pos2(100.0, 100.0)), press]);
        assert!(left.is_empty(), "the finger's touch and its mouse press are taken: {left:?}");
        let m = nav.take(rect()).expect("a gesture began");
        assert_eq!(m.began, Some(pos2(100.0, 100.0)));
        assert!(nav.active());
        let left = run(&mut nav, vec![finger(1, TouchPhase::Move, 130.0, 90.0), Event::PointerMoved(pos2(130.0, 90.0))]);
        assert!(left.is_empty());
        let m = nav.take(rect()).unwrap();
        assert_eq!((m.one, m.multi, m.fingers), (vec2(30.0, -10.0), Vec2::ZERO, 1));
        assert!(nav.take(rect()).is_none(), "a motion is read once");
        let release = Event::PointerButton { pos: pos2(130.0, 90.0), button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
        let left = run(&mut nav, vec![finger(1, TouchPhase::End, 130.0, 90.0), release, Event::PointerGone]);
        assert!(left.is_empty());
        assert!(!nav.active());
    }

    #[test]
    fn two_fingers_pan_pinch_and_twist() {
        let mut nav = nav();
        run(&mut nav, vec![finger(1, TouchPhase::Start, 100.0, 100.0), finger(2, TouchPhase::Start, 200.0, 100.0)]);
        let m = nav.take(rect()).unwrap();
        assert_eq!((m.fingers, m.centre), (2, pos2(150.0, 100.0)));
        // Both move right by 10: a pan.
        run(&mut nav, vec![finger(1, TouchPhase::Move, 110.0, 100.0), finger(2, TouchPhase::Move, 210.0, 100.0)]);
        let m = nav.take(rect()).unwrap();
        assert!((m.multi - vec2(10.0, 0.0)).length() < 1e-4 && m.one == Vec2::ZERO, "{m:?}");
        assert!((m.zoom - 1.0).abs() < 1e-5 && m.twist.abs() < 1e-5);
        // Spread to twice the distance: zoom 2.
        run(&mut nav, vec![finger(1, TouchPhase::Move, 60.0, 100.0), finger(2, TouchPhase::Move, 260.0, 100.0)]);
        let m = nav.take(rect()).unwrap();
        assert!((m.zoom - 2.0).abs() < 1e-4, "{m:?}");
        // A quarter turn clockwise on screen (y down) about the centre (160, 100).
        run(&mut nav, vec![finger(1, TouchPhase::Move, 160.0, 0.0), finger(2, TouchPhase::Move, 160.0, 200.0)]);
        let m = nav.take(rect()).unwrap();
        assert!((m.twist - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{m:?}");
        assert!((m.zoom - 1.0).abs() < 1e-3);
    }

    #[test]
    fn three_fingers_only_pan() {
        let mut nav = nav();
        run(&mut nav, vec![finger(1, TouchPhase::Start, 100.0, 100.0), finger(2, TouchPhase::Start, 200.0, 100.0), finger(3, TouchPhase::Start, 150.0, 200.0)]);
        nav.take(rect());
        run(&mut nav, vec![finger(1, TouchPhase::Move, 100.0, 50.0), finger(2, TouchPhase::Move, 260.0, 100.0), finger(3, TouchPhase::Move, 150.0, 260.0)]);
        let m = nav.take(rect()).unwrap();
        assert_eq!((m.zoom, m.twist, m.fingers), (1.0, 0.0, 3));
        assert!(m.multi.length() > 1.0);
    }

    #[test]
    fn a_finger_that_lands_off_the_views_stays_a_mouse() {
        let mut nav = nav();
        let events = vec![finger(1, TouchPhase::Start, 500.0, 100.0), Event::PointerMoved(pos2(500.0, 100.0))];
        assert_eq!(run(&mut nav, events.clone()), events);
        assert!(!nav.active() && nav.take(rect()).is_none());
        // A floating window over the view takes the finger too.
        let mut nav = super::tests::nav();
        let mut ev = vec![finger(1, TouchPhase::Start, 50.0, 50.0)];
        nav.filter(&mut ev, TouchMode::CameraOnly, &|_| Some(LayerId::debug()));
        assert_eq!(ev.len(), 1);
    }

    #[test]
    fn a_second_finger_joins_the_gesture_wherever_it_lands() {
        let mut nav = nav();
        run(&mut nav, vec![finger(1, TouchPhase::Start, 100.0, 100.0)]);
        assert!(run(&mut nav, vec![finger(2, TouchPhase::Start, 600.0, 100.0)]).is_empty());
        assert_eq!(nav.take(rect()).unwrap().fingers, 2);
    }

    #[test]
    fn pens_and_mouse_mode_pass_through() {
        let mut nav = nav();
        let pen = vec![Event::Touch { device_id: TouchDeviceId(7), id: TouchId(9), phase: TouchPhase::Start, pos: pos2(100.0, 100.0), force: Some(0.4) }, Event::PointerMoved(pos2(100.0, 100.0))];
        assert_eq!(run(&mut nav, pen.clone()), pen, "a contact with pressure is a pen");
        let tablet = vec![Event::Touch { device_id: crate::tablet::TABLET_DEVICE, id: TouchId(9), phase: TouchPhase::Start, pos: pos2(100.0, 100.0), force: None }];
        assert_eq!(run(&mut nav, tablet.clone()), tablet, "native tablet touches are a pen");
        let mut ev = vec![finger(1, TouchPhase::Start, 100.0, 100.0)];
        nav.filter(&mut ev, TouchMode::Mouse, &|_| Some(view_layer()));
        assert_eq!(ev.len(), 1, "Like a mouse leaves fingers alone");
        assert!(!nav.active());
    }

    /// Issue #814: on Windows winit makes a touch of every pointer message, so a mouse sent as
    /// pointer messages (`EnableMouseInPointer`) or a pen whose message was not seen must never be
    /// taken for a finger; only a contact the backend saw as `PT_TOUCH` is one.
    #[test]
    fn on_windows_only_touch_pointers_are_fingers() {
        use crate::tablet::PointerKind;
        let dev = TouchDeviceId(7);
        assert!(finger_by(dev, None, Some(PointerKind::Finger), true));
        assert!(!finger_by(dev, None, Some(PointerKind::Mouse), true), "a mouse is not a finger");
        assert!(!finger_by(dev, None, Some(PointerKind::Pen), true), "a pen without pressure yet");
        assert!(!finger_by(dev, None, None, true), "a pointer the backend never saw");
        assert!(!finger_by(dev, Some(0.5), Some(PointerKind::Finger), true), "pressure means a pen");
        // Without a backend that reports kinds (Linux, macOS), a contact without force is a finger.
        assert!(finger_by(dev, None, None, false));
        assert!(!finger_by(dev, Some(0.5), None, false));
        assert!(!finger_by(crate::tablet::TABLET_DEVICE, None, None, false));
    }

    #[test]
    fn mouse_events_without_touches_are_untouched() {
        let mut nav = nav();
        let events = vec![Event::PointerMoved(pos2(10.0, 10.0)), Event::PointerGone];
        assert_eq!(run(&mut nav, events.clone()), events);
    }

    #[test]
    fn twist_folds_across_the_half_turn() {
        assert!((wrap(3.0 - (-3.0)) - (6.0 - std::f32::consts::TAU)).abs() < 1e-5);
    }
}
