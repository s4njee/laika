//! Placement and colour for the app's dedicated photo windows.

use gpui_pre::{
    App, DisplayId, Entity, Render, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions,
};
#[cfg(target_os = "linux")]
use gpui_pre::{Bounds, Pixels, px};

#[derive(Clone, Copy)]
pub(crate) enum PhotoWindow {
    Slideshow,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Tether,
}

impl PhotoWindow {
    fn title(self) -> &'static str {
        match self {
            Self::Slideshow => "Laika Slideshow",
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Self::Tether => "Tethered Capture Loupe",
        }
    }
}

fn target(current: Option<DisplayId>, displays: &[DisplayId]) -> Option<DisplayId> {
    displays
        .iter()
        .copied()
        .find(|id| Some(*id) != current)
        .or_else(|| displays.first().copied())
}

pub(crate) fn open<R: Render + 'static>(
    kind: PhotoWindow,
    parent: &Window,
    cx: &mut App,
    create: impl Fn(&mut Window, &mut App, u32) -> Entity<R>,
) -> gpui_pre::Result<WindowHandle<R>> {
    let current = parent
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|display| display.id());
    let displays = cx.displays();
    let display_id = target(
        current,
        &displays
            .iter()
            .map(|display| display.id())
            .collect::<Vec<_>>(),
    );
    let display = displays
        .iter()
        .find(|display| Some(display.id()) == display_id);
    let bounds = display.map_or_else(|| parent.bounds(), |display| display.default_bounds());
    let other_display = display_id.is_some() && display_id != current;
    #[cfg(target_os = "linux")]
    let x11 = (display_id == current && cx.compositor_name() == "X11")
        .then(|| crate::display::secondary_x11_bounds(parent))
        .flatten();
    #[cfg(target_os = "linux")]
    let (bounds, other_display) = x11.map_or((bounds, other_display), |output| {
        (centered_in(bounds, output), true)
    });
    let fullscreen = matches!(kind, PhotoWindow::Slideshow) || other_display;
    let placement = || WindowOptions {
        display_id,
        window_bounds: Some(if fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        titlebar: Some(TitlebarOptions {
            title: Some(kind.title().into()),
            ..Default::default()
        }),
        #[cfg(target_os = "linux")]
        app_id: Some("dev.laika.app".into()),
        ..Default::default()
    };
    let build = |window: &mut Window, cx: &mut App| {
        #[cfg(target_os = "macos")]
        super::desktop::tag_surface(window, None);
        let screen = display
            .filter(|_| fullscreen)
            .map_or_else(|| window.viewport_size(), |display| display.bounds().size);
        #[cfg(target_os = "linux")]
        let screen = x11.map_or(screen, |bounds| bounds.size);
        let edge = (f32::from(screen.width.max(screen.height)) * window.scale_factor())
            .ceil()
            .clamp(1280., 3840.) as u32;
        create(window, cx, edge)
    };
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland"
        && display_id != current
        && let Some(display) = display
    {
        use gpui_pre::{
            WindowKind,
            layer_shell::{
                Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError,
                LayerShellOptions,
            },
        };

        // The normal Wayland window's fullscreen request leaves the output up to the compositor.
        let result = cx.open_window(
            WindowOptions {
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: match kind {
                        PhotoWindow::Slideshow => "laika-slideshow",
                        PhotoWindow::Tether => "laika-tether",
                    }
                    .into(),
                    layer: Layer::Overlay,
                    anchor: Anchor::all(),
                    exclusive_zone: Some(px(-1.)),
                    keyboard_interactivity: match kind {
                        PhotoWindow::Slideshow => KeyboardInteractivity::Exclusive,
                        // Keep the main window available for keyboard culling while shooting.
                        PhotoWindow::Tether => KeyboardInteractivity::None,
                    },
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(display.bounds())),
                titlebar: None,
                ..placement()
            },
            &build,
        );
        if !result
            .as_ref()
            .is_err_and(|error| error.is::<LayerShellNotSupportedError>())
        {
            return result;
        }
    }
    cx.open_window(placement(), build)
}

#[cfg(target_os = "linux")]
fn centered_in(restore: Bounds<Pixels>, output: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = restore.size.min(&output.size);
    let center = output.center();
    Bounds::new(
        gpui_pre::point(center.x - size.width / 2., center.y - size.height / 2.),
        size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_a_display_other_than_the_library_window() {
        let first = DisplayId::new(1);
        let second = DisplayId::new(2);
        assert_eq!(target(Some(first), &[first, second]), Some(second));
        assert_eq!(target(Some(second), &[first, second]), Some(first));
        assert_eq!(target(Some(first), &[first]), Some(first));
        assert_eq!(target(None, &[]), None);
    }
}
