use gpui_pre::{
    App, Bounds, DisplayId, Pixels, TitlebarOptions, Window, WindowBounds, WindowOptions, point,
    px, size,
};

#[derive(Clone, Debug)]
pub(super) struct Output {
    pub key: String,
    id: Option<DisplayId>,
    bounds: Bounds<Pixels>,
}

pub(super) fn outputs(window: &Window, cx: &App) -> (Option<String>, Vec<Output>) {
    let displays = cx.displays();
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "X11"
        && displays.len() <= 1
        && let Some((current, outputs)) = crate::display::x11_window_outputs(window)
    {
        let id = window.display(cx).map(|display| display.id());
        let outputs = outputs
            .into_iter()
            .map(|(key, bounds)| Output { key, id, bounds })
            .collect();
        return (Some(current), outputs);
    }
    let key = |display: &dyn gpui_pre::PlatformDisplay| {
        display
            .uuid()
            .ok()
            .filter(|uuid| !uuid.is_nil())
            .map_or_else(
                || format!("display-{}", u64::from(display.id())),
                |uuid| uuid.to_string(),
            )
    };
    let current = window
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|display| key(display.as_ref()));
    let outputs = displays
        .into_iter()
        .map(|display| Output {
            key: key(display.as_ref()),
            id: Some(display.id()),
            bounds: display.visible_bounds(),
        })
        .collect();
    (current, outputs)
}

pub(super) fn choose<'a>(
    outputs: &'a [Output],
    current: Option<&str>,
    saved: Option<&str>,
    extra_only: bool,
) -> Option<&'a Output> {
    let main = outputs
        .iter()
        .find(|output| Some(output.key.as_str()) == current);
    let other = |output: &&Output| {
        main.is_none_or(|main| {
            output.key != main.key && (output.id != main.id || output.bounds != main.bounds)
        })
    };
    let saved = outputs
        .iter()
        .find(|output| Some(output.key.as_str()) == saved);
    if extra_only {
        if outputs.len() < 2 {
            return None;
        }
        saved.filter(other).or_else(|| outputs.iter().find(other))
    } else {
        saved
            .or_else(|| outputs.iter().find(other))
            .or_else(|| outputs.first())
    }
}

pub(super) fn window_options(output: Option<&Output>, parent: &Window) -> WindowOptions {
    let area = output.map_or_else(|| parent.bounds(), |output| output.bounds);
    let dimensions = size(px(1024.), px(730.)).min(&area.size);
    let center = area.center();
    let origin = point(
        center.x - dimensions.width / 2.,
        center.y - dimensions.height / 2.,
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, dimensions))),
        display_id: output.and_then(|output| output.id),
        focus: false,
        titlebar: Some(TitlebarOptions {
            title: Some("Laika · Second Window".into()),
            ..Default::default()
        }),
        #[cfg(target_os = "linux")]
        app_id: Some("dev.laika.app".into()),
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
pub(super) fn wayland_options(output: &Output, parent: &Window) -> WindowOptions {
    use gpui_pre::{
        WindowKind,
        layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    };
    WindowOptions {
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "laika-second-window".into(),
            layer: Layer::Overlay,
            anchor: Anchor::all(),
            exclusive_zone: Some(px(-1.)),
            keyboard_interactivity: KeyboardInteractivity::OnDemand,
            ..Default::default()
        }),
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(output.bounds)),
        ..window_options(Some(output), parent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_uses_another_output_and_manual_open_honours_a_saved_output() {
        let first = Output {
            key: "first".into(),
            id: None,
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))),
        };
        let other = Output {
            key: "other".into(),
            id: None,
            bounds: Bounds::new(point(px(800.), px(0.)), first.bounds.size),
        };
        let displays = [first, other];
        assert!(choose(&displays[..1], Some("first"), None, true).is_none());
        assert!(choose(&displays[..1], None, Some("first"), true).is_none());
        assert_eq!(
            choose(&displays, Some("first"), Some("first"), true)
                .unwrap()
                .key,
            "other"
        );
        assert_eq!(
            choose(&displays, Some("first"), Some("first"), false)
                .unwrap()
                .key,
            "first"
        );
        assert_eq!(
            choose(&displays, Some("first"), Some("gone"), false)
                .unwrap()
                .key,
            "other"
        );
    }
}
