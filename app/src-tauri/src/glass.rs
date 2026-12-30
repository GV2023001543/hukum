//! Blurred glass behind a Hukum window. Windows draws it, in the same shape
//! as the page. Without it, the page is simply dark.

use std::cell::RefCell;
use std::collections::HashMap;

use hukum_core::window::Shape;
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual,
};
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::{BOOL, Interface, Result};

struct Pane {
    visual: SpriteVisual,
    form: CompositionRoundedRectangleGeometry,
}

struct Glass {
    compositor: Compositor,
    /// Ends the glass when it is dropped.
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    panes: Vec<Pane>,
}

#[derive(Default)]
struct All {
    /// `None` if this Windows cannot do it.
    queue: Option<Option<DispatcherQueueController>>,
    windows: HashMap<isize, Option<Glass>>,
}

thread_local!(static ALL: RefCell<All> = RefCell::default());

/// The user can turn transparency off in Windows Settings.
pub fn is_wanted() -> bool {
    UISettings::new()
        .and_then(|settings| settings.AdvancedEffectsEnabled())
        .unwrap_or(false)
}

fn start_queue() -> Option<DispatcherQueueController> {
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    unsafe { CreateDispatcherQueueController(options) }.ok()
}

/// Call it on the main thread only.
pub fn set(window: isize, shapes: &[Shape]) {
    ALL.with_borrow_mut(|all| {
        if all.queue.get_or_insert_with(start_queue).is_none() {
            return;
        }
        let glass = all
            .windows
            .entry(window)
            .or_insert_with(|| Glass::new(HWND(window as *mut _)).ok());
        if let Some(glass) = glass {
            let shapes = if is_wanted() { shapes } else { &[] };
            let _ = glass.shape(shapes);
        }
    });
}

impl Glass {
    fn new(window: HWND) -> Result<Self> {
        let compositor = Compositor::new()?;
        let desktop: ICompositorDesktopInterop = compositor.cast()?;
        // Below the page.
        let target = unsafe { desktop.CreateDesktopWindowTarget(window, false) }?;
        let on = BOOL::from(true);
        unsafe {
            DwmSetWindowAttribute(
                window,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const on).cast(),
                size_of::<BOOL>() as u32,
            )
        }?;
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        Ok(Self {
            compositor,
            _target: target,
            root,
            panes: Vec::new(),
        })
    }

    fn shape(&mut self, shapes: &[Shape]) -> Result<()> {
        while self.panes.len() < shapes.len() {
            let visual = self.compositor.CreateSpriteVisual()?;
            visual.SetBrush(&self.compositor.CreateHostBackdropBrush()?)?;
            let form = self.compositor.CreateRoundedRectangleGeometry()?;
            visual.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&form)?)?;
            self.root.Children()?.InsertAtTop(&visual)?;
            self.panes.push(Pane { visual, form });
        }
        for (at, pane) in self.panes.iter().enumerate() {
            let Some(Shape { place, corner }) = shapes.get(at) else {
                pane.visual.SetIsVisible(false)?;
                continue;
            };
            let size = Vector2 {
                x: (place.right - place.left) as f32,
                y: (place.bottom - place.top) as f32,
            };
            let corner = (*corner as f32).min(size.x / 2.0).min(size.y / 2.0);
            pane.form.SetSize(size)?;
            pane.form.SetCornerRadius(Vector2 {
                x: corner,
                y: corner,
            })?;
            pane.visual.SetSize(size)?;
            pane.visual.SetOffset(Vector3 {
                x: place.left as f32,
                y: place.top as f32,
                z: 0.0,
            })?;
            pane.visual.SetIsVisible(true)?;
        }
        Ok(())
    }
}
