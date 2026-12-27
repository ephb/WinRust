//! Background headless GPU worker thread for Liquid Glass rendering.

use super::*;

pub(super) struct Job {
    /// The surface it is for: painted again when the answer is there.
    pub(super) hwnd: isize,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) ppp: f32,
    pub(super) bg: Vec<u8>,
    /// The glass, in pixels of the frame: x, y, width, height, corner radius.
    pub(super) shape: [f32; 5],
    pub(super) mat: Mat,
    pub(super) tint: f32,
    pub(super) clarity: f32,
    pub(super) light: bool,
}

pub(super) static TX: Mutex<Option<SyncSender<(Job, SyncSender<Vec<u8>>)>>> = Mutex::new(None);
/// Which worker the statics below speak for: `stop` moves it on, so that a retiring one leaves them alone.
static EPOCH: AtomicU32 = AtomicU32::new(0);
/// Set once a GPU device has been created: lets a lost-device failure pause and retry instead of giving up.
static HAD_GPU: AtomicBool = AtomicBool::new(false);
pub(super) static READY: AtomicBool = AtomicBool::new(false);
/// 0 = not tried, 1 = starting, 2 = running, 3 = no GPU (or it stopped answering).
pub(super) static STATE: AtomicU8 = AtomicU8::new(0);
pub(super) static FAILS: AtomicU32 = AtomicU32::new(0); // ms waited in a row for renders the GPU did not answer
pub(super) static PAUSED: AtomicU64 = AtomicU64::new(0); // plain surfaces until this moment, ms

thread_local!(static WORKER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) }); // this thread is the GPU worker of that epoch
static PANICS: AtomicU32 = AtomicU32::new(0);

/// A panic on the GPU worker must not end the bar. wgpu panics when the device is lost during a wait (the driver was
/// reset or updated, the card went away), `Headless` can only keep clear of that once the loss is known, and the
/// release build ends on any panic. The panic hook runs before that end: on the worker's own thread it writes the
/// crash down as ever, gives the glass up for a while the way a lost device is treated (three times, then for good),
/// and never returns: the thread sleeps on with the dead device. The worker holds no lock of the bar while it draws.
/// Panics of every other thread go on as before.
fn survive_worker_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            before(info);
            let Some(mine) = WORKER.try_with(|w| w.get()).ok().flatten() else { return };
            let again = PANICS.fetch_add(1, Relaxed) < 3;
            if_current(mine, |slot| {
                *slot = None;
                READY.store(false, Relaxed);
                PAUSED.store(unsafe { crate::now_ms() } + 30_000, Relaxed);
                STATE.store(if again { 0 } else { 3 }, Relaxed);
            });
            unsafe { InvalidateRect(crate::BAR.load(Relaxed) as HWND, std::ptr::null(), 0) };
            loop {
                std::thread::park();
            }
        }));
    });
}

/// Starts the GPU worker in the background (it takes seconds on a cold start). Safe to call often.
pub(crate) fn warm() {
    if unsafe { crate::now_ms() } < PAUSED.load(Relaxed) {
        return;
    }
    if STATE.compare_exchange(0, 1, Relaxed, Relaxed).is_err() {
        return;
    }
    let (tx, rx) = sync_channel::<(Job, SyncSender<Vec<u8>>)>(4);
    let mine = {
        let mut slot = TX.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(tx);
        EPOCH.load(Relaxed)
    };
    survive_worker_panics();
    std::thread::spawn(move || {
        WORKER.set(Some(mine));
        // Bound before `reset` so `reset` clears `TX` and updates `STATE` before `rx` closes.
        let rx = rx;
        struct Reset(u32, bool);
        impl Drop for Reset {
            fn drop(&mut self) {
                if_current(self.0, |slot| {
                    *slot = None;
                    READY.store(false, Relaxed);
                    if self.1 {
                        PAUSED.store(unsafe { crate::now_ms() } + 30_000, Relaxed);
                        STATE.store(0, Relaxed);
                    } else {
                        STATE.store(3, Relaxed);
                    }
                });
            }
        }
        let mut reset = Reset(mine, HAD_GPU.load(Relaxed));
        // An elevated bar draws with DirectX 12 from System32 alone: the Vulkan loader finds its drivers and layers
        // through the environment and the user's own registry, and each of them is code loaded by its full path.
        if winrust_common::vulkan::crashed() || winrust_common::secure::elevated() {
            rust_glass::avoid_vulkan();
        }
        if unsafe { cards() } == 1 {
            rust_glass::one_card();
        }
        // an elevated bar reads Windows' own fonts only, never the per-user font folders any program can fill
        if winrust_common::secure::elevated() {
            rust_glass::text::system_fonts_only(std::path::PathBuf::from(winrust_common::launch::windows_dir()).join("Fonts"));
        }
        let Ok(mut hl) = Headless::new(64, 64, 1.0) else {
            return;
        };
        HAD_GPU.store(true, Relaxed);
        reset.1 = true;
        hl.set_full_redraw(true);
        let mut scene = Scene { img: None, next: None, shape: [0.0; 5], mat: Mat::Panel, tint: 0.3, clarity: 0.4, light: true };
        // one frame first: shaders and pipelines are built before the first surface needs them
        hl.step(&mut scene, 1.0 / 60.0, &[]);
        if hl.is_lost() {
            scene.img = None;
            if hl.recover().is_err() {
                return;
            }
            hl.step(&mut scene, 1.0 / 60.0, &[]);
            if hl.is_lost() {
                return;
            }
        }
        if_current(mine, |_| {
            READY.store(true, Relaxed);
            STATE.store(2, Relaxed);
        });
        // the dock was painted plain so far: now it can be glass
        unsafe { InvalidateRect(crate::BAR.load(Relaxed) as HWND, std::ptr::null(), 0) };
        while let Ok((mut job, mut reply)) = rx.recv() {
            // only the newest is wanted: a surface whose render is dropped here asks again
            while let Ok(newer) = rx.try_recv() {
                let other = job.hwnd;
                (job, reply) = newer; // the older one's reply goes: its surface finds that out and asks again
                if other != job.hwnd {
                    unsafe { InvalidateRect(other as HWND, std::ptr::null(), 0) };
                }
            }
            if hl.is_lost() {
                scene.img = None;
                if hl.recover().is_err() {
                    if_current(mine, |slot| {
                        *slot = None;
                        READY.store(false, Relaxed);
                    });
                    let _ = reply.send(Vec::new());
                    unsafe { InvalidateRect(job.hwnd as HWND, std::ptr::null(), 0) };
                    break;
                }
            }
            hl.resize(job.w, job.h, job.ppp);
            scene.next = Some((job.w, job.h, job.bg));
            scene.shape = job.shape;
            scene.mat = job.mat;
            scene.tint = job.tint;
            scene.clarity = job.clarity;
            scene.light = job.light;
            hl.step(&mut scene, 1.0 / 60.0, &[]);
            let px = if hl.is_lost() { Vec::new() } else { hl.pixels() };
            if hl.is_lost() {
                scene.img = None;
                let recovered = hl.recover().is_ok();
                if !recovered {
                    if_current(mine, |slot| {
                        *slot = None;
                        READY.store(false, Relaxed);
                    });
                }
                let _ = reply.send(Vec::new());
                unsafe { InvalidateRect(job.hwnd as HWND, std::ptr::null(), 0) };
                if !recovered {
                    break;
                }
                continue;
            }
            let _ = reply.send(px);
            unsafe { InvalidateRect(job.hwnd as HWND, std::ptr::null(), 0) };
        }
    });
}

/// The graphics cards of this machine, without the software one Windows always has.
unsafe fn cards() -> usize {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return 0 };
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .filter(|a| unsafe { a.GetDesc1() }.is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0))
        .count()
}

/// Lets the GPU go (the style has no glass any more): the worker ends and drops its device. `warm` starts a new one.
pub(crate) fn stop() {
    super::capture::CACHE.with_borrow_mut(|c| c.clear()); // the pictures of its surfaces are of no use to another style
    let mut slot = TX.lock().unwrap_or_else(|e| e.into_inner());
    *slot = None;
    EPOCH.fetch_add(1, Relaxed);
    READY.store(false, Relaxed);
    STATE.store(0, Relaxed);
    FAILS.store(0, Relaxed);
    PAUSED.store(0, Relaxed);
}

fn if_current(mine: u32, set: impl FnOnce(&mut Option<SyncSender<(Job, SyncSender<Vec<u8>>)>>)) {
    let mut slot = TX.lock().unwrap_or_else(|e| e.into_inner());
    if EPOCH.load(Relaxed) == mine {
        set(&mut slot);
    }
}

pub(crate) fn ready() -> bool {
    READY.load(Relaxed) && STATE.load(Relaxed) == 2 && unsafe { crate::now_ms() } >= PAUSED.load(Relaxed)
}

struct Scene {
    img: Option<ImageId>,
    next: Option<(u32, u32, Vec<u8>)>,
    shape: [f32; 5],
    mat: Mat,
    tint: f32,
    clarity: f32,
    light: bool,
}

impl App for Scene {
    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        if let Some((w, h, px)) = self.next.take() {
            if let Some(old) = self.img.take() {
                ctx.remove_image(old);
            }
            self.img = Some(ctx.add_image(w, h, px));
        }
        ctx.theme.dark = !self.light;
        ctx.theme.adaptive = false;
        ctx.theme.glass_tint = self.tint;
        let s = ctx.screen;
        let whole = rect(0.0, 0.0, 1.0, 1.0);
        if let Some(id) = self.img {
            // the copy covers the frame exactly; the stretched one under it fills what lies past the frame's edge
            ctx.background().image(s.expand(64.0), 0.0, id, whole, Color::WHITE);
            ctx.background().image(s, 0.0, id, whole, Color::WHITE);
        }
        let ppp = ctx.pixels_per_point;
        let [x, y, w, h, r] = self.shape;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        // rust-glass's own materials, as its author tuned them: the bar is its REGULAR glass, moving towards its
        // CLEAR glass as the clarity setting rises; panels are its THICK glass. Only what would be drawn outside
        // the shape is switched off (the window is exactly the shape: a shadow or a spill would be cut off square).
        let k = self.clarity.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let mut m = if self.mat == Mat::Bar {
            let (r, c, t) = (Material::REGULAR, Material::CLEAR, k * 0.85);
            Material {
                refraction: mix(r.refraction, c.refraction, t),
                depth: mix(r.depth, c.depth, t),
                outer_refraction: mix(r.outer_refraction, c.outer_refraction, t),
                dispersion: mix(r.dispersion, c.dispersion, t),
                blur: mix(r.blur * 1.25, c.blur, t),
                light_range: (mix(r.light_range.0, c.light_range.0, t), 1.0),
                dark_range: (mix(r.dark_range.0, c.dark_range.0, t), mix(r.dark_range.1, c.dark_range.1, t * 0.6)),
                saturation: mix(r.saturation, c.saturation, t),
                rim: mix(r.rim, c.rim, t),
                inner_glow: mix(r.inner_glow, c.inner_glow, t),
                inner_shadow: mix(r.inner_shadow, c.inner_shadow, t),
                ..r
            }
        } else {
            let mut m = Material::THICK;
            m.blur *= 1.35 - 0.7 * k;
            m
        };
        m.shadow = 0.0;
        m.light_spill = 0.0;
        Panel::new("surface", rect(x / ppp, y / ppp, w / ppp, h / ppp)).corner(Corner::Radius(r / ppp)).material(m).padding(0.0).show(ctx, |_| {});
    }
}

