//! Windows pen input. This wraps the window procedure of the eframe window and, before winit's
//! procedure handles each message:
//!
//! * Windows Ink (`WM_POINTER*` pen messages): reads the pen's tilt and rotation with
//!   `GetPointerPenInfo` for [`super::report_pen_pose`] (winit passes on the pressure only), and
//!   turns the barrel button into a right click under the pen and moves the pointer to the pen
//!   before the driver's middle clicks ([`InkPen`]): winit drops both, so with Ink on the pen's
//!   right click did nothing and its middle click used the mouse's last position.
//! * Wintab (`wintab32.dll`, loaded at run time when present): pressure with Windows Ink off in
//!   the tablet driver, when the pen is a plain mouse to Windows ([`WintabPen`]). Settings >
//!   General > Tablet input picks the API ([`TabletApi`]).
#![allow(unsafe_code)] // Win32 window procedure, pointer and Wintab calls.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::windows_pen::{InkMessage, InkPen, Synth, TabletApi, WintabPen};
use super::Queue;

type Hwnd = isize;
type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

const GWLP_WNDPROC: i32 = -4;
const WM_ACTIVATE: u32 = 0x0006;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_XBUTTONDOWN: u32 = 0x020B;
const WM_XBUTTONUP: u32 = 0x020C;
const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;
const WM_POINTERLEAVE: u32 = 0x024A;
const WM_POINTERCAPTURECHANGED: u32 = 0x024C;
const MK_RBUTTON: usize = 0x0002;
const PT_TOUCH: u32 = 2;
const PT_PEN: u32 = 3;
const PT_MOUSE: u32 = 4;
const PT_TOUCHPAD: u32 = 5;
const POINTER_FLAG_INRANGE: u32 = 0x2;
const POINTER_FLAG_SECONDBUTTON: u32 = 0x20;
const POINTER_FLAG_DOWN: u32 = 0x1_0000;
const POINTER_FLAG_UP: u32 = 0x4_0000;
const PEN_FLAG_BARREL: u32 = 0x1;
const PEN_MASK_ROTATION: u32 = 0x2;
const PEN_MASK_TILT_X: u32 = 0x4;
const PEN_MASK_TILT_Y: u32 = 0x8;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

/// `POINTER_INFO` (winuser.h).
#[repr(C)]
#[derive(Clone, Copy)]
struct PointerInfo {
    pointer_type: u32,
    pointer_id: u32,
    frame_id: u32,
    pointer_flags: u32,
    source_device: isize,
    hwnd_target: isize,
    pixel_location: Point,
    himetric_location: Point,
    pixel_location_raw: Point,
    himetric_location_raw: Point,
    time: u32,
    history_count: u32,
    input_data: i32,
    key_states: u32,
    performance_count: u64,
    button_change_type: i32,
}

/// `POINTER_PEN_INFO` (winuser.h).
#[repr(C)]
#[derive(Clone, Copy)]
struct PointerPenInfo {
    pointer_info: PointerInfo,
    pen_flags: u32,
    pen_mask: u32,
    pressure: u32,
    rotation: u32,
    tilt_x: i32,
    tilt_y: i32,
}

// The layouts must match winuser.h on 64-bit Windows (96 and 120 bytes).
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<PointerInfo>() == 96 && std::mem::size_of::<PointerPenInfo>() == 120);

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn CallWindowProcW(prev: isize, hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetPointerType(pointer_id: u32, pointer_type: *mut u32) -> i32;
    fn GetPointerPenInfo(pointer_id: u32, info: *mut PointerPenInfo) -> i32;
    fn ScreenToClient(hwnd: Hwnd, point: *mut Point) -> i32;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn EnableMouseInPointer(enable: i32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: isize, flags: u32) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *mut c_void;
}

// ----- Wintab (wintab.h) --------------------------------------------------------------------------

const WTI_DEFSYSCTX: u32 = 4;
const WTI_DEVICES: u32 = 100;
const DVC_NPRESSURE: u32 = 15;
const CXO_MESSAGES: u32 = 0x0004;
const PK_STATUS: u32 = 0x0002;
const PK_BUTTONS: u32 = 0x0040;
const PK_NORMAL_PRESSURE: u32 = 0x0400;
/// `WT_PACKET` and `WT_PROXIMITY` relative to the context's message base.
const WT_PACKET: u32 = 0;
const WT_PROXIMITY: u32 = 5;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0800;

/// `LOGCONTEXTW`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LogContext {
    name: [u16; 40],
    options: u32,
    status: u32,
    locks: u32,
    msg_base: u32,
    device: u32,
    pkt_rate: u32,
    pkt_data: u32,
    pkt_mode: u32,
    move_mask: u32,
    btn_dn_mask: u32,
    btn_up_mask: u32,
    in_org: [i32; 3],
    in_ext: [i32; 3],
    out_org: [i32; 3],
    out_ext: [i32; 3],
    sens: [u32; 3],
    sys_mode: i32,
    sys_org: [i32; 2],
    sys_ext: [i32; 2],
    sys_sens: [u32; 2],
}

/// `AXIS`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Axis {
    min: i32,
    max: i32,
    units: u32,
    resolution: u32,
}

/// The packet for `PK_STATUS | PK_BUTTONS | PK_NORMAL_PRESSURE` (fields in bit order).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Packet {
    status: u32,
    buttons: u32,
    pressure: u32,
}

const _: () = assert!(std::mem::size_of::<LogContext>() == 212 && std::mem::size_of::<Axis>() == 16);

type WtInfoW = unsafe extern "system" fn(u32, u32, *mut c_void) -> u32;
type WtOpenW = unsafe extern "system" fn(Hwnd, *mut LogContext, i32) -> isize;
type WtClose = unsafe extern "system" fn(isize) -> i32;
type WtPacket = unsafe extern "system" fn(isize, u32, *mut c_void) -> i32;
type WtEnable = unsafe extern "system" fn(isize, i32) -> i32;

/// An open Wintab context.
struct Wintab {
    close: WtClose,
    packet: WtPacket,
    enable: WtEnable,
    overlap: WtEnable,
    ctx: isize,
    pen: WintabPen,
}

// SAFETY: the context handle and function pointers are only used on the UI thread (window
// procedure and `set_api`), behind the `SHARED` mutex.
unsafe impl Send for Wintab {}

impl Wintab {
    /// Load `wintab32.dll` from System32 and open a system context sending packets to `hwnd`.
    fn open(hwnd: Hwnd) -> Result<(Self, u32), String> {
        let name: Vec<u16> = "wintab32.dll\0".encode_utf16().collect();
        // SAFETY: a NUL-terminated name; System32 only, so no DLL planted next to the program.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module == 0 {
            return Err("no wintab32.dll (no tablet driver with Wintab)".into());
        }
        let proc = |name: &[u8]| {
            // SAFETY: `name` is NUL-terminated; the module stays loaded for the process's life.
            let p = unsafe { GetProcAddress(module, name.as_ptr()) };
            if p.is_null() { Err(format!("wintab32.dll has no {}", String::from_utf8_lossy(&name[..name.len() - 1]))) } else { Ok(p) }
        };
        // SAFETY: the Wintab 1.x exports have these signatures (wintab.h, WINAPI).
        let (info, open, close, packet, enable, overlap) = unsafe {
            (
                std::mem::transmute::<*mut c_void, WtInfoW>(proc(b"WTInfoW\0")?),
                std::mem::transmute::<*mut c_void, WtOpenW>(proc(b"WTOpenW\0")?),
                std::mem::transmute::<*mut c_void, WtClose>(proc(b"WTClose\0")?),
                std::mem::transmute::<*mut c_void, WtPacket>(proc(b"WTPacket\0")?),
                std::mem::transmute::<*mut c_void, WtEnable>(proc(b"WTEnable\0")?),
                std::mem::transmute::<*mut c_void, WtEnable>(proc(b"WTOverlap\0")?),
            )
        };
        // SAFETY: out pointers sized for what each query writes (LOGCONTEXTW, AXIS).
        unsafe {
            if info(0, 0, std::ptr::null_mut()) == 0 {
                return Err("Wintab is installed but its service is not running".into());
            }
            let mut lc: LogContext = std::mem::zeroed();
            if info(WTI_DEFSYSCTX, 0, (&raw mut lc).cast()) == 0 {
                return Err("Wintab has no default context".into());
            }
            let mut axis = Axis::default();
            if info(WTI_DEVICES + lc.device, DVC_NPRESSURE, (&raw mut axis).cast()) == 0 || axis.max <= axis.min {
                return Err("the tablet reports no pressure axis".into());
            }
            // A system context keeps moving the system cursor (clicks stay mouse clicks); only
            // the messages and the packet fields are ours.
            lc.options |= CXO_MESSAGES;
            lc.pkt_data = PK_STATUS | PK_BUTTONS | PK_NORMAL_PRESSURE;
            lc.pkt_mode = 0;
            lc.move_mask = lc.pkt_data;
            let ctx = open(hwnd, &raw mut lc, 1);
            if ctx == 0 {
                return Err("WTOpen failed".into());
            }
            Ok((Self { close, packet, enable, overlap, ctx, pen: WintabPen::new(axis.min, axis.max) }, lc.msg_base))
        }
    }

    /// The packet with this serial number (it also drops older queued packets).
    fn read(&self, serial: u32) -> Option<Packet> {
        let mut p = Packet::default();
        // SAFETY: `p` matches the context's packet layout (`pkt_data` above).
        (unsafe { (self.packet)(self.ctx, serial, (&raw mut p).cast()) } != 0).then_some(p)
    }

    fn activate(&self, active: bool) {
        // SAFETY: a live context handle.
        unsafe {
            (self.enable)(self.ctx, active as i32);
            if active {
                (self.overlap)(self.ctx, 1);
            }
        }
    }
}

impl Drop for Wintab {
    fn drop(&mut self) {
        // SAFETY: closed once, here.
        unsafe { (self.close)(self.ctx) };
    }
}

// ----- shared state -------------------------------------------------------------------------------

struct Shared {
    hwnd: Hwnd,
    queue: Queue,
    ctx: egui::Context,
    ink: InkPen,
    wintab: Option<Wintab>,
    wintab_error: Option<String>,
}

impl Shared {
    fn push(&self, e: Option<egui::Event>) {
        if let Some(e) = e {
            self.queue.lock().unwrap_or_else(|e| e.into_inner()).push(e);
            self.ctx.request_repaint();
        }
    }
}

/// winit's window procedure, called for every message after ours.
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
static API: AtomicU8 = AtomicU8::new(0);
/// The open Wintab context's message base (0: none).
static WT_BASE: AtomicU32 = AtomicU32::new(0);
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
static START: OnceLock<std::time::Instant> = OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

fn api() -> TabletApi {
    TabletApi::from_u8(API.load(Ordering::Relaxed))
}

/// Run `f` on the shared state (never while calling winit's procedure: that can send messages
/// back to ours).
fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> Option<R> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

/// Pose of a pen from its `POINTER_PEN_INFO`; axes the pen does not report stay upright / absent.
fn pose(info: &PointerPenInfo) -> subcraft_paint::PenPose {
    let tilt_x = if info.pen_mask & PEN_MASK_TILT_X != 0 { info.tilt_x as f32 } else { 0.0 };
    let tilt_y = if info.pen_mask & PEN_MASK_TILT_Y != 0 { info.tilt_y as f32 } else { 0.0 };
    let rotation = (info.pen_mask & PEN_MASK_ROTATION != 0).then_some(info.rotation as f32);
    subcraft_paint::PenPose { tilt: [tilt_x, tilt_y], rotation }
}

fn lparam(x: i32, y: i32) -> isize {
    ((x as u16 as u32) | ((y as u16 as u32) << 16)) as i32 as isize
}

/// Hand made-up mouse messages to winit's procedure.
fn send(prev: isize, hwnd: Hwnd, synth: impl IntoIterator<Item = Synth>, keys: usize) {
    for s in synth {
        let (msg, wparam, (x, y)) = match s {
            Synth::Move(x, y) => (WM_MOUSEMOVE, keys, (x, y)),
            Synth::RightDown(x, y) => (WM_RBUTTONDOWN, keys | MK_RBUTTON, (x, y)),
            Synth::RightUp(x, y) => (WM_RBUTTONUP, keys & !MK_RBUTTON, (x, y)),
        };
        // SAFETY: `prev` is winit's procedure for this window.
        unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam(x, y)) };
    }
}

/// The id and `GetPointerType` of a pointer message's pointer.
fn pointer_type(wparam: usize) -> Option<(u32, u32)> {
    let id = (wparam & 0xffff) as u32;
    let mut kind = 0u32;
    // SAFETY: plain Win32 call with a valid out pointer.
    (unsafe { GetPointerType(id, &mut kind) } != 0).then_some((id, kind))
}

/// The pen pointer's `POINTER_PEN_INFO`.
fn pen_info(id: u32) -> Option<PointerPenInfo> {
    // SAFETY: plain Win32 call with a valid out pointer.
    unsafe {
        let mut info: PointerPenInfo = std::mem::zeroed();
        (GetPointerPenInfo(id, &mut info) != 0).then_some(info)
    }
}

/// Logged once: the mouse arrives as pointer messages (diagnostics for issue #814).
static MOUSE_POINTER_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe extern "system" fn wndproc(hwnd: Hwnd, msg: u32, wparam: usize, lparam_: isize) -> isize {
    let prev = PREVIOUS.load(Ordering::Acquire);
    let keys = wparam & 0xffff;
    match msg {
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            let kind = pointer_type(wparam);
            match kind {
                Some((id, PT_TOUCH)) => super::note_pointer(u64::from(id), super::PointerKind::Finger),
                Some((id, PT_PEN)) => super::note_pointer(u64::from(id), super::PointerKind::Pen),
                Some((id, PT_MOUSE | PT_TOUCHPAD)) => {
                    // The mouse sent as pointer messages (`EnableMouseInPointer` is on, set by
                    // something in the process). winit would make a touch of each one and drop
                    // the buttons: every button became a one-finger touch that orbited, and
                    // the brush never painted (issue #814). Windows' own procedure turns them
                    // back into ordinary mouse messages, which reach winit as a mouse.
                    super::note_pointer(u64::from(id), super::PointerKind::Mouse);
                    if !MOUSE_POINTER_LOGGED.swap(true, Ordering::Relaxed) {
                        log::info!(target: "subcraft::input", "the mouse arrives as pointer messages (mouse in pointer mode); passing it on as a mouse");
                    }
                    // SAFETY: plain Win32 call with this message's own arguments.
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam_) };
                }
                _ => {}
            }
            if let Some((id, PT_PEN)) = kind
                && let Some(info) = pen_info(id)
            {
                if info.pen_mask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y | PEN_MASK_ROTATION) != 0 {
                    super::report_pen_pose(pose(&info));
                }
                let p = &info.pointer_info;
                let mut at = p.pixel_location;
                // SAFETY: `hwnd` is this window; `at` a valid point.
                unsafe { ScreenToClient(hwnd, &mut at) };
                let m = InkMessage {
                    pos: (at.x, at.y),
                    in_range: p.pointer_flags & POINTER_FLAG_INRANGE != 0,
                    down: p.pointer_flags & POINTER_FLAG_DOWN != 0,
                    up: p.pointer_flags & POINTER_FLAG_UP != 0,
                    barrel: info.pen_flags & PEN_FLAG_BARREL != 0 || p.pointer_flags & POINTER_FLAG_SECONDBUTTON != 0,
                };
                let (synth, forward) = with_shared(|s| s.ink.pointer(m, now_ms())).unwrap_or((Vec::new(), true));
                send(prev, hwnd, synth, 0);
                if !forward {
                    return 0;
                }
            }
        }
        WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED => {
            let synth = with_shared(|s| s.ink.leave()).unwrap_or_default();
            send(prev, hwnd, synth, 0);
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let right = msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP;
            let (first, swallow) = with_shared(|s| s.ink.mouse_button(right, now_ms())).unwrap_or((None, false));
            if swallow {
                return 0;
            }
            send(prev, hwnd, first, keys);
        }
        WM_ACTIVATE => {
            let active = wparam & 0xffff != 0;
            with_shared(|s| {
                if let Some(w) = &s.wintab {
                    w.activate(active);
                }
            });
        }
        _ => {
            let base = WT_BASE.load(Ordering::Acquire);
            if base != 0 && msg == base + WT_PACKET {
                with_shared(|s| {
                    // Automatic: while Windows Ink delivers the pen, its pressure is the one used.
                    let ink = api() == TabletApi::Auto && s.ink.recent(now_ms());
                    let Some(w) = s.wintab.as_mut() else { return };
                    let Some(p) = w.read(wparam as u32) else { return };
                    let e = if ink { w.pen.lift() } else { w.pen.packet(p.status, p.buttons, p.pressure) };
                    s.push(e);
                });
                return 0;
            }
            if base != 0 && msg == base + WT_PROXIMITY && lparam_ & 0xffff == 0 {
                with_shared(|s| {
                    let e = s.wintab.as_mut().and_then(|w| w.pen.lift());
                    s.push(e);
                });
            }
        }
    }
    // SAFETY: PREVIOUS holds the procedure that was installed before ours.
    unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam_) }
}

/// Open or close Wintab to match `API` (UI thread).
fn sync_wintab(s: &mut Shared) {
    let want = api().uses_wintab();
    if want && s.wintab.is_none() && s.wintab_error.is_none() {
        match Wintab::open(s.hwnd) {
            Ok((w, base)) => {
                log::info!(target: "subcraft::input", "Wintab pen pressure active");
                WT_BASE.store(base, Ordering::Release);
                s.wintab = Some(w);
            }
            Err(e) => {
                log::info!(target: "subcraft::input", "Wintab not available: {e}");
                s.wintab_error = Some(e);
            }
        }
    } else if !want && let Some(mut w) = s.wintab.take() {
        WT_BASE.store(0, Ordering::Release);
        let e = w.pen.lift();
        s.push(e);
        log::info!(target: "subcraft::input", "Wintab closed (Windows Ink only)");
    }
}

/// Wrap the window procedure of the eframe window (once) and open Wintab if `api` wants it.
pub fn start(frame: &eframe::Frame, ctx: &egui::Context, queue: Queue, api: TabletApi) -> Result<(), String> {
    let hwnd = match frame.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => return Err("not a Win32 window".into()),
    };
    if PREVIOUS.load(Ordering::Acquire) != 0 {
        return Ok(());
    }
    API.store(api.to_u8(), Ordering::Relaxed);
    *SHARED.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Shared { hwnd, queue, ctx: ctx.clone(), ink: InkPen::default(), wintab: None, wintab_error: None });
    let ours: WndProc = wndproc;
    // SAFETY: `hwnd` is the live eframe window on this (UI) thread; the previous procedure is
    // stored before any message can reach ours, because messages are dispatched on this thread.
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours as usize as isize) };
    if previous == 0 {
        *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return Err("SetWindowLongPtrW failed".into());
    }
    PREVIOUS.store(previous, Ordering::Release);
    // SUBCRAFT_MOUSE_IN_POINTER=1 sends the mouse as pointer messages, as some Windows setups
    // do (issue #814), to check that the mouse still paints, pans and orbits.
    if std::env::var_os("SUBCRAFT_MOUSE_IN_POINTER").is_some_and(|v| v == "1") {
        // SAFETY: plain Win32 call on the UI thread.
        let ok = unsafe { EnableMouseInPointer(1) } != 0;
        log::info!(target: "subcraft::input", "SUBCRAFT_MOUSE_IN_POINTER=1: mouse in pointer mode {}", if ok { "on" } else { "failed" });
    }
    with_shared(sync_wintab);
    Ok(())
}

/// Follow the Tablet input setting (cheap when unchanged).
pub fn set_api(api: TabletApi) {
    if API.swap(api.to_u8(), Ordering::Relaxed) != api.to_u8() {
        with_shared(|s| {
            s.wintab_error = None;
            sync_wintab(s);
        });
    }
}

/// One line for Settings: whether Wintab is open, or why not.
pub fn status() -> Option<String> {
    with_shared(|s| match (&s.wintab, &s.wintab_error) {
        (Some(_), _) => "Wintab: active".to_owned(),
        (None, Some(e)) => format!("Wintab: not available ({e})"),
        (None, None) => "Wintab: off".to_owned(),
    })
}

/// Close Wintab before the window goes away.
pub fn shutdown() {
    WT_BASE.store(0, Ordering::Release);
    with_shared(|s| s.wintab = None);
}
