//! Live, compositor-owned backdrop. No desktop capture, timer, or application frame loop.
use super::gfx::{self, Matrix3x2};
use std::cell::RefCell;
use windows::{
    Graphics::{IGeometrySource2D, IGeometrySource2D_Impl},
    System::DispatcherQueueController,
    UI::Composition::{Compositor, CompositionEffectSourceParameter, CompositionPath, CompositionPathGeometry, ContainerVisual, SpriteVisual, Desktop::DesktopWindowTarget},
    Win32::{Foundation::HWND, Graphics::{Direct2D::{ID2D1Factory, ID2D1Geometry}, Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH}},
        System::WinRT::{Composition::ICompositorDesktopInterop, CreateDispatcherQueueController, DispatcherQueueOptions, DQTYPE_THREAD_CURRENT, DQTAT_COM_STA,
            Graphics::Direct2D::{IGeometrySource2DInterop, IGeometrySource2DInterop_Impl}}},
    core::{implement, Interface, Ref, Result, HSTRING},
};

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct GeometrySource(ID2D1Geometry);
impl IGeometrySource2D_Impl for GeometrySource_Impl {}
impl IGeometrySource2DInterop_Impl for GeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> { Ok(self.0.clone()) }
    fn TryGetGeometryUsingFactory(&self, _: Ref<'_, ID2D1Factory>) -> Result<ID2D1Geometry> { Err(windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL)) }
}
fn path(geometry: ID2D1Geometry) -> Result<CompositionPath> {
    let source: IGeometrySource2D = GeometrySource(geometry).into();
    CompositionPath::Create(&source)
}

/// The live backdrop is currently visible somewhere (translucent shell or popover); read by the overlay thread
/// to skip backdrop refreshes when nothing would show them.
pub static VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Windows' "Transparency effects" (Settings > Personalization > Colors), as last read. Off, the island is its solid dark
/// self (as without live glass) and the frost is left out: a window Windows made while it was off gets a solid backdrop,
/// but one made before keeps blurring, so pebl decides itself, the same at start and live. Turned on, the glass is made
/// again (`Gfx::renew_glass`), as an old one would stay solid.
static SYSTEM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn on() -> bool {
    SYSTEM.load(std::sync::atomic::Ordering::Relaxed)
}

/// The setting as pebl started: a process that began with it off gets only a solid backdrop from Windows, even made
/// again (measured 2026-12-20), so turning it on there takes a restart.
static AT_START: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Turned on in a pebl that started with it off.
pub fn needs_restart() -> bool {
    on() && AT_START.get() == Some(&false)
}

/// Reads that setting again (on start and when Windows says a setting changed); true if it changed.
pub fn refresh_system() -> bool {
    let on = windows::UI::ViewManagement::UISettings::new().and_then(|s| s.AdvancedEffectsEnabled()).unwrap_or(true);
    SYSTEM.swap(on, std::sync::atomic::Ordering::Relaxed) != on
}

thread_local! {
    /// Windows' own notice of that setting changing (kept alive with its subscription).
    static WATCH: RefCell<Option<windows::UI::ViewManagement::UISettings>> = const { RefCell::new(None) };
}

/// The compositor again (its dispatcher queue stays): a new one, and the window's host backdrop switched off for it,
/// so the glass made next takes Windows' transparency setting as it is now (the old ones keep the state they began with).
pub fn reset(hwnd: HWND) {
    // SAFETY: hwnd is this thread's window; the BOOL input is correctly sized and lives through the call.
    unsafe { let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &0i32 as *const _ as _, size_of::<i32>() as u32); }
    COMPOSITOR.with(|slot| {
        if let Some((_, compositor)) = slot.borrow_mut().as_mut()
            && let Ok(fresh) = Compositor::new()
        {
            *compositor = fresh;
        }
    });
}

/// Asks Windows to tell the island window (`hwnd`) when "Transparency effects" changes: it arrives as a
/// WM_SETTINGCHANGE, which reads the setting again.
pub fn watch(hwnd: HWND) {
    use windows::{Foundation::TypedEventHandler, Win32::{Foundation::{LPARAM, WPARAM}, UI::WindowsAndMessaging::{PostMessageW, WM_SETTINGCHANGE}}};
    let window = hwnd.0 as isize;
    let Ok(settings) = windows::UI::ViewManagement::UISettings::new() else { return };
    let handler = TypedEventHandler::new(move |_, _| {
        // SAFETY: posting to a window handle; a gone window just fails.
        unsafe { let _ = PostMessageW(Some(HWND(window as _)), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)); }
        Ok(())
    });
    if settings.AdvancedEffectsEnabledChanged(&handler).is_ok() {
        WATCH.with(|w| *w.borrow_mut() = Some(settings));
    }
}

thread_local! {
    // Exactly one dispatcher/compositor on the UI thread, shared by its window targets.
    static COMPOSITOR: RefCell<Option<(DispatcherQueueController, Compositor)>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
pub struct Scene {
    pub outline: [f32; 34], pub origin: (f32, f32), pub size: (f32, f32),
    pub root: Matrix3x2, pub opacity: f32, pub scale: f32, pub glass: f32,
}

pub struct LiveGlass {
    _target: DesktopWindowTarget, root: ContainerVisual,
    main: SpriteVisual, main_clip: CompositionPathGeometry, main_mask: windows::UI::Composition::CompositionGeometricClip,
    /// The scene and the Windows setting last applied.
    previous: Option<(Scene, bool)>,
}

fn matrix(m: Matrix3x2) -> [f32; 16] {
    [m.M11, m.M12, 0.0, 0.0, m.M21, m.M22, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, m.M31, m.M32, 0.0, 1.0]
}

impl LiveGlass {
    pub fn new(hwnd: HWND) -> Result<Self> {
        refresh_system();
        AT_START.get_or_init(on);
        let compositor = COMPOSITOR.with(|slot| -> Result<Compositor> {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                let options = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
                // SAFETY: initializes this UI thread's queue, retained for the compositor's lifetime.
                *slot = Some((unsafe { CreateDispatcherQueueController(options)? }, Compositor::new()?));
            }
            Ok(slot.as_ref().unwrap().1.clone())
        })?;
        // SAFETY: hwnd belongs to this UI thread; the BOOL input is correctly sized and lives through the call.
        unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &1i32 as *const _ as _, size_of::<i32>() as u32)?; }
        // The native DirectComposition target is topmost=true; the backdrop occupies the bottom slot.
        let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)? };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let host = compositor.CreateHostBackdropBrush()?;
        let backdrop = HSTRING::from("Backdrop");
        let source = CompositionEffectSourceParameter::Create(&backdrop)?;
        let effect: windows::Graphics::Effects::IGraphicsEffect = super::soft_blur::SoftBlur { source, name: std::sync::Mutex::new(HSTRING::from("Frost")) }.into();
        let brush = compositor.CreateEffectFactory(&effect)?.CreateBrush()?;
        brush.SetSourceParameter(&backdrop, &host)?;
        let main = compositor.CreateSpriteVisual()?;
        main.SetBrush(&brush)?;
        let main_clip = compositor.CreatePathGeometry()?;
        let main_mask = compositor.CreateGeometricClipWithGeometry(&main_clip)?;
        main.SetClip(&main_mask)?;
        root.Children()?.InsertAtTop(&main)?;
        root.SetOpacity(0.0)?;
        Ok(Self { _target: target, root, main, main_clip, main_mask, previous: None })
    }

    pub fn sync(&mut self, geometry: &ID2D1Geometry, s: Scene) -> Result<()> {
        let system = on();
        if self.previous == Some((s, system)) { return Ok(()); }
        if self.previous.is_none_or(|(old, _)| old.outline != s.outline) {
            self.main_clip.SetPath(&path(geometry.clone())?)?;
        }
        self.root.SetTransformMatrix(gfx::d2d(matrix(gfx::mul(s.root, gfx::scale_at(s.scale, s.scale, 0.0, 0.0)))))?;
        self.root.SetOpacity(s.opacity)?;
        // The frost covers the whole window from its left edge; only the clip is shifted to the outline's origin, so a
        // card wider than the normal window (image search) is frosted edge to edge.
        self.main.SetOffset(gfx::d2d([0.0, s.origin.1, 0.0]))?;
        self.main.SetSize(gfx::d2d(gfx::Pt { x: s.size.0, y: s.size.1 }))?;
        self.main_mask.SetOffset(gfx::d2d(gfx::Pt { x: s.origin.0, y: 0.0 }))?;
        let frost = if system { 1.0 } else { 0.0 };
        self.main.SetOpacity(s.glass * frost)?;
        VISIBLE.store(system && s.opacity > 0.0 && s.glass > 0.0, std::sync::atomic::Ordering::Relaxed);
        self.previous = Some((s, system));
        Ok(())
    }
}
