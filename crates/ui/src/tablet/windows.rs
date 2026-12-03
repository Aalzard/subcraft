//! Windows pen input. Wraps the window procedure of the eframe window and adds three things winit
//! 0.30 lacks:
//!
//! * **Windows Ink pens** (`WM_POINTER*` with `PT_PEN`): winit would turn these into touch events
//!   only and swallow them, so pen hover never moved egui's pointer and the barrel button (whose
//!   right click `DefWindowProc` would make) did nothing. Pen pointer messages are now taken
//!   here and mapped by [`super::InkPen`]: hover, tip with pressure, barrel button = right button
//!   at the pen. Touch-screen pointer messages still go to winit unchanged.
//! * **WinTab pressure**: with Windows Ink off, Wacom (and other) drivers send the pen as a plain
//!   mouse and give pressure only through WinTab. `Wintab32.dll` is loaded at run time if the
//!   driver installed it; a system context sends `WT_PACKET` messages here and
//!   [`super::WintabPen`] turns them into pressure samples. Clicks and moves still come from winit
//!   as mouse input. While Windows Ink pen messages arrive, WinTab packets are ignored so pressure
//!   is never counted twice. `SUBCRAFT_WINTAB=0` turns WinTab off.
//! * **Tilt and rotation** from `GetPointerPenInfo`, handed to [`super::report_pen_pose`].
//!
//! Untested on real tablet hardware so far: the mapping logic is unit-tested in `mod.rs`.
#![allow(unsafe_code)] // Win32 window procedure, pointer and WinTab calls.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{InkPen, InkSample, Queue, WintabPen};

type Hwnd = isize;
type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

const GWLP_WNDPROC: i32 = -4;
const WM_ACTIVATE: u32 = 0x0006;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;
const WM_POINTERLEAVE: u32 = 0x024A;
const WM_POINTERCAPTURECHANGED: u32 = 0x024C;
const PT_PEN: u32 = 3;
const POINTER_FLAG_INCONTACT: u32 = 0x4;
const POINTER_FLAG_SECONDBUTTON: u32 = 0x20;
const PEN_FLAG_BARREL: u32 = 0x1;
const PEN_MASK_PRESSURE: u32 = 0x1;
const PEN_MASK_ROTATION: u32 = 0x2;
const PEN_MASK_TILT_X: u32 = 0x4;
const PEN_MASK_TILT_Y: u32 = 0x8;

/// Pen pointer messages count as "Windows Ink is on" for this long (WinTab packets are ignored).
/// A pen hovers before it touches, so hover messages keep this fresh before any stroke.
const INK_FRESH: Duration = Duration::from_secs(1);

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
    fn GetPointerPenInfoHistory(pointer_id: u32, entries: *mut u32, info: *mut PointerPenInfo) -> i32;
    fn ScreenToClient(hwnd: Hwnd, point: *mut Point) -> i32;
    fn GetDpiForWindow(hwnd: Hwnd) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const std::ffi::c_void;
}

/// winit's window procedure, called for every message we don't take.
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
/// Where pen events go, and the context to wake.
static SINK: OnceLock<(Queue, egui::Context)> = OnceLock::new();

/// UI-thread state (the window procedure runs on the thread that created the window).
#[derive(Default)]
struct State {
    ink: InkPen,
    last_ink: Option<Instant>,
    wintab: Option<Wintab>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn push(events: Vec<egui::Event>) {
    if events.is_empty() {
        return;
    }
    if let Some((queue, ctx)) = SINK.get() {
        queue.lock().unwrap_or_else(|e| e.into_inner()).extend(events);
        ctx.request_repaint();
    }
}

/// Pose of a pen from its `POINTER_PEN_INFO`; axes the pen does not report stay upright / absent.
fn pose(info: &PointerPenInfo) -> subcraft_paint::PenPose {
    let tilt_x = if info.pen_mask & PEN_MASK_TILT_X != 0 { info.tilt_x as f32 } else { 0.0 };
    let tilt_y = if info.pen_mask & PEN_MASK_TILT_Y != 0 { info.tilt_y as f32 } else { 0.0 };
    let rotation = (info.pen_mask & PEN_MASK_ROTATION != 0).then_some(info.rotation as f32);
    subcraft_paint::PenPose { tilt: [tilt_x, tilt_y], rotation }
}

/// A pen pointer sample in window logical pixels.
fn sample(hwnd: Hwnd, info: &PointerPenInfo) -> InkSample {
    let mut p = info.pointer_info.pixel_location;
    // SAFETY: plain Win32 calls on the live window.
    let (dpi, _) = unsafe { (GetDpiForWindow(hwnd), ScreenToClient(hwnd, &mut p)) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let flags = info.pointer_info.pointer_flags;
    InkSample {
        x: p.x as f32 / scale,
        y: p.y as f32 / scale,
        in_contact: flags & POINTER_FLAG_INCONTACT != 0,
        barrel: info.pen_flags & PEN_FLAG_BARREL != 0 || flags & POINTER_FLAG_SECONDBUTTON != 0,
        pressure: (info.pen_mask & PEN_MASK_PRESSURE != 0).then(|| (info.pressure as f32 / 1024.0).clamp(0.0, 1.0)),
    }
}

/// Handle a pen `WM_POINTER*` message. `false` when it is not a pen (winit handles it).
fn pen_pointer(hwnd: Hwnd, msg: u32, wparam: usize) -> bool {
    let id = (wparam & 0xffff) as u32;
    let mut kind = 0u32;
    // SAFETY: valid out pointer.
    if unsafe { GetPointerType(id, &mut kind) } == 0 || kind != PT_PEN {
        return false;
    }
    let mut out = Vec::new();
    STATE.with_borrow_mut(|s| {
        s.last_ink = Some(Instant::now());
        if msg == WM_POINTERLEAVE || msg == WM_POINTERCAPTURECHANGED {
            s.ink.leave(&mut out);
        } else {
            // SAFETY: zeroed POD out struct; failures leave nothing reported.
            let mut info: PointerPenInfo = unsafe { std::mem::zeroed() };
            if unsafe { GetPointerPenInfo(id, &mut info) } == 0 {
                return;
            }
            if info.pen_mask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y | PEN_MASK_ROTATION) != 0 {
                super::report_pen_pose(pose(&info));
            }
            // Coalesced samples since the last message, oldest first, for smooth fast strokes.
            let mut history = vec![info];
            let mut count = info.pointer_info.history_count.clamp(1, 512);
            if count > 1 {
                // SAFETY: zeroed POD buffer of `count` entries.
                let mut buf: Vec<PointerPenInfo> = vec![unsafe { std::mem::zeroed() }; count as usize];
                if unsafe { GetPointerPenInfoHistory(id, &mut count, buf.as_mut_ptr()) } != 0 {
                    buf.truncate(count as usize);
                    history = buf;
                }
            }
            for info in history.iter().rev() {
                s.ink.sample(sample(hwnd, info), &mut out);
            }
        }
        super::set_pen_hover(s.ink.hover());
    });
    push(out);
    true
}

unsafe extern "system" fn wndproc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        WM_POINTERUPDATE | WM_POINTERDOWN | WM_POINTERUP => {
            // Taken like winit does (return 0, no DefWindowProc), so Windows makes no mouse
            // messages for the pen that would arrive on top of ours.
            if pen_pointer(hwnd, msg, wparam) {
                return 0;
            }
        }
        WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED => {
            pen_pointer(hwnd, msg, wparam);
        }
        WT_PACKET => {
            let mut out = None;
            STATE.with_borrow_mut(|s| {
                let ink_on = s.last_ink.is_some_and(|t| t.elapsed() < INK_FRESH);
                if let Some(w) = &mut s.wintab {
                    out = w.packet(wparam as u32, lparam, ink_on);
                }
            });
            push(out.into_iter().collect());
            return 0;
        }
        WM_LBUTTONUP => {
            let out = STATE.with_borrow_mut(|s| s.wintab.as_mut().and_then(|w| w.pen.release()));
            push(out.into_iter().collect());
        }
        WM_ACTIVATE => {
            // Put our WinTab context on top when the window becomes active (WinTab convention).
            STATE.with_borrow(|s| {
                if let Some(w) = &s.wintab {
                    w.overlap(wparam & 0xffff != 0);
                }
            });
        }
        _ => {}
    }
    // SAFETY: PREVIOUS holds the procedure that was installed before ours.
    unsafe { CallWindowProcW(PREVIOUS.load(Ordering::Acquire), hwnd, msg, wparam, lparam) }
}

/// Wrap the window procedure of the eframe window (once) and open WinTab if it is installed.
pub fn start(frame: &eframe::Frame, ctx: &egui::Context, queue: Queue) -> Result<(), String> {
    let hwnd = match frame.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => return Err("not a Win32 window".into()),
    };
    if PREVIOUS.load(Ordering::Acquire) != 0 {
        return Ok(());
    }
    let _ = SINK.set((queue, ctx.clone()));
    if std::env::var_os("SUBCRAFT_WINTAB").is_some_and(|v| v == "0") {
        log::info!(target: "subcraft::input", "WinTab disabled (SUBCRAFT_WINTAB=0)");
    } else {
        match Wintab::open(hwnd) {
            Ok(w) => {
                log::info!(target: "subcraft::input", "WinTab pen pressure active (pressure range 0..{})", w.max);
                STATE.with_borrow_mut(|s| s.wintab = Some(w));
            }
            Err(e) => log::info!(target: "subcraft::input", "WinTab not available: {e}"),
        }
    }
    let ours: WndProc = wndproc;
    // SAFETY: `hwnd` is the live eframe window on this (UI) thread; the previous procedure is
    // stored before any message can reach ours, because messages are dispatched on this thread.
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours as usize as isize) };
    if previous == 0 {
        return Err("SetWindowLongPtrW failed".into());
    }
    PREVIOUS.store(previous, Ordering::Release);
    Ok(())
}

// ----- WinTab ---------------------------------------------------------------------------------------

const WT_DEFBASE: u32 = 0x7FF0;
const WT_PACKET: u32 = WT_DEFBASE;
const WTI_DEFSYSCTX: u32 = 4;
const WTI_DEVICES: u32 = 100;
const DVC_NPRESSURE: u32 = 15;
const CXO_SYSTEM: u32 = 0x0001;
const CXO_MESSAGES: u32 = 0x0004;
const PK_STATUS: u32 = 0x0002;
const PK_BUTTONS: u32 = 0x0040;
const PK_NORMAL_PRESSURE: u32 = 0x0400;
/// The packet fields we ask for, in `PACKET` order (pktdef.h orders fields by bit).
const PACKETDATA: u32 = PK_STATUS | PK_BUTTONS | PK_NORMAL_PRESSURE;

/// `PACKET` for [`PACKETDATA`]: status (UINT), buttons (DWORD), normal pressure (UINT).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Packet {
    status: u32,
    buttons: u32,
    pressure: u32,
}

/// `AXIS` (wintab.h).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Axis {
    min: i32,
    max: i32,
    units: u32,
    resolution: u32,
}

/// `LOGCONTEXTW` (wintab.h).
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

const _: () = assert!(std::mem::size_of::<LogContext>() == 212 && std::mem::size_of::<Axis>() == 16);

type WtInfoW = unsafe extern "system" fn(category: u32, index: u32, out: *mut std::ffi::c_void) -> u32;
type WtOpenW = unsafe extern "system" fn(hwnd: Hwnd, ctx: *mut LogContext, enable: i32) -> isize;
type WtPacket = unsafe extern "system" fn(hctx: isize, serial: u32, packet: *mut Packet) -> i32;
type WtOverlap = unsafe extern "system" fn(hctx: isize, to_top: i32) -> i32;

struct Wintab {
    hctx: isize,
    packet: WtPacket,
    overlap: WtOverlap,
    max: u32,
    pen: WintabPen,
}

impl Wintab {
    fn open(hwnd: Hwnd) -> Result<Self, String> {
        let name: Vec<u16> = "Wintab32.dll".encode_utf16().chain([0]).collect();
        // SAFETY: loading a DLL by name and looking up its exports; each pointer is checked and
        // cast to the signature wintab.h declares for that export.
        unsafe {
            let module = LoadLibraryW(name.as_ptr());
            if module == 0 {
                return Err("Wintab32.dll not found (no WinTab tablet driver installed)".into());
            }
            let get = |sym: &[u8]| {
                let p = GetProcAddress(module, sym.as_ptr());
                if p.is_null() { Err(format!("Wintab32.dll has no {}", String::from_utf8_lossy(&sym[..sym.len() - 1]))) } else { Ok(p) }
            };
            let info: WtInfoW = std::mem::transmute(get(b"WTInfoW\0")?);
            let open: WtOpenW = std::mem::transmute(get(b"WTOpenW\0")?);
            let packet: WtPacket = std::mem::transmute(get(b"WTPacket\0")?);
            let overlap: WtOverlap = std::mem::transmute(get(b"WTOverlap\0")?);
            if info(0, 0, std::ptr::null_mut()) == 0 {
                return Err("WinTab service not running (no tablet connected?)".into());
            }
            let mut pressure = Axis::default();
            if info(WTI_DEVICES, DVC_NPRESSURE, (&mut pressure as *mut Axis).cast()) == 0 || pressure.max <= 0 {
                return Err("tablet reports no pressure axis".into());
            }
            let mut ctx: LogContext = std::mem::zeroed();
            if info(WTI_DEFSYSCTX, 0, (&mut ctx as *mut LogContext).cast()) == 0 {
                return Err("no default WinTab system context".into());
            }
            for (d, c) in ctx.name.iter_mut().zip("SubCraft".encode_utf16().chain([0])) {
                *d = c;
            }
            // A system context: the pen keeps moving the cursor and clicking like a mouse.
            ctx.options |= CXO_SYSTEM | CXO_MESSAGES;
            ctx.msg_base = WT_DEFBASE;
            ctx.pkt_data = PACKETDATA;
            ctx.pkt_mode = 0; // absolute values, absolute button states
            ctx.move_mask = PACKETDATA;
            ctx.btn_up_mask = ctx.btn_dn_mask;
            let hctx = open(hwnd, &mut ctx, 1);
            if hctx == 0 {
                return Err("WTOpen failed".into());
            }
            let max = pressure.max as u32;
            Ok(Self { hctx, packet, overlap, max, pen: WintabPen::new(max) })
        }
    }

    /// Read packet `serial` of context `hctx`; ignored while Windows Ink delivers the pen.
    fn packet(&mut self, serial: u32, hctx: isize, ink_on: bool) -> Option<egui::Event> {
        if hctx != self.hctx {
            return None;
        }
        let mut p = Packet::default();
        // SAFETY: `p` matches the PACKETDATA layout the context was opened with.
        if unsafe { (self.packet)(self.hctx, serial, &mut p) } == 0 {
            return None;
        }
        if ink_on {
            return self.pen.release();
        }
        self.pen.packet(p.buttons, p.pressure)
    }

    fn overlap(&self, to_top: bool) {
        // SAFETY: our open context.
        unsafe { (self.overlap)(self.hctx, to_top as i32) };
    }
}
