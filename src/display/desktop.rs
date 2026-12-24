use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_pre::{Context, Task, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::app::Laika;
#[cfg(target_os = "macos")]
use crate::imaging::space;
use crate::imaging::space::Target;
use crate::settings::{DISPLAY, DISPLAY_OVERRIDES, DisplayPreference, MonitorPreferences};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod linux;

#[cfg(target_os = "linux")]
pub(crate) fn secondary_x11_bounds(window: &Window) -> Option<gpui_pre::Bounds<gpui_pre::Pixels>> {
    let [x, y, width, height] = linux::secondary_bounds(x11_window(window)?)?;
    Some(x11_bounds(window, [x, y, width, height]))
}

#[cfg(target_os = "linux")]
fn x11_window(window: &Window) -> Option<u32> {
    let raw = HasWindowHandle::window_handle(window).ok()?.as_raw();
    match raw {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => Some(handle.window as u32),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn x11_window_outputs(window: &Window) -> Option<(String, Vec<(String, gpui_pre::Bounds<gpui_pre::Pixels>)>)> {
    let (current, outputs) = linux::window_outputs(x11_window(window)?)?;
    Some((current, outputs.into_iter().map(|(key, bounds)| (key, x11_bounds(window, bounds))).collect()))
}

#[cfg(target_os = "linux")]
fn x11_bounds(window: &Window, [x, y, width, height]: [i32; 4]) -> gpui_pre::Bounds<gpui_pre::Pixels> {
    let scale = window.scale_factor();
    let px = |value| gpui_pre::px(value as f32 / scale);
    gpui_pre::Bounds::new(
        gpui_pre::point(px(x), px(y)),
        gpui_pre::size(px(width), px(height)),
    )
}
#[path = "preferences.rs"]
mod preferences;

#[derive(Default)]
pub(crate) struct Shown {
    checked: Option<(Request, Instant)>,
    resolving: Option<Task<()>>,
    ready: Option<(Request, Report)>,
    monitors: Vec<MonitorStatus>,
    applied: Option<Target>,
    note: Note,
    poll: Option<Task<()>>,
    choosing: bool,
}

const LOOK_EVERY: Duration = Duration::from_secs(2);
pub(super) const MAX_ICC_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Monitor {
    pub key: String,
    pub name: String,
    /// None when the window system doesn't expose HDR capability.
    pub hdr: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MonitorStatus {
    pub monitor: Monitor,
    pub current: bool,
    pub profile: String,
    pub source: &'static str,
    pub detail: Option<&'static str>,
    pub allows_profile: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Choices {
    fallback: DisplayPreference,
    overrides: MonitorPreferences,
    forced: bool,
}

impl Choices {
    fn get(&self, key: &str) -> &DisplayPreference {
        self.overrides
            .get(key)
            .and_then(|entry| entry.profile.as_ref())
            .unwrap_or(&self.fallback)
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, PartialEq, Eq)]
struct MacOutput {
    id: u32,
    monitor: Monitor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Fallback(Note),
    #[cfg(target_os = "macos")]
    Mac {
        outputs: Vec<MacOutput>,
        current: Option<u32>,
        choices: Choices,
    },
    #[cfg(target_os = "linux")]
    Compositor {
        outputs: Vec<Monitor>,
        current: Option<String>,
        forced: bool,
    },
    #[cfg(target_os = "linux")]
    X11 {
        window: u32,
        bounds: [i32; 4],
        choices: Choices,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Note {
    #[default]
    None,
    Looking,
    Forced,
    SystemFallback,
    ProfileUnavailable,
    #[cfg(target_os = "macos")]
    SurfaceFallback,
    #[cfg(target_os = "linux")]
    Compositor,
}

impl Note {
    fn description(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Looking => Some("Reading the display profile…"),
            Self::Forced => Some("This session forces sRGB."),
            Self::SystemFallback => Some("No supported system ICC profile was found."),
            Self::ProfileUnavailable => {
                Some("The chosen profile is missing, unreadable or unsupported.")
            }
            #[cfg(target_os = "macos")]
            Self::SurfaceFallback => Some("macOS could not use this profile for the window."),
            #[cfg(target_os = "linux")]
            Self::Compositor => {
                Some("The Wayland compositor manages the display from an sRGB surface.")
            }
        }
    }

    fn source(self, profile: &DisplayPreference) -> &'static str {
        match self {
            Self::None => match profile {
                DisplayPreference::System => "System",
                DisplayPreference::Srgb | DisplayPreference::Profile(_) => "Chosen",
            },
            Self::Forced => "Forced",
            Self::Looking => "Checking",
            #[cfg(target_os = "linux")]
            Self::Compositor => "System · compositor",
            _ => "Fallback",
        }
    }

    fn allows_profile(self) -> bool {
        match self {
            Self::Forced => false,
            #[cfg(target_os = "linux")]
            Self::Compositor => false,
            _ => true,
        }
    }
}

struct Report {
    monitors: Vec<MonitorStatus>,
    current: Resolved,
}

impl Report {
    fn new(note: Note) -> Self {
        Self {
            monitors: Vec::new(),
            current: Resolved::srgb(note),
        }
    }

    fn add(
        &mut self,
        monitor: Monitor,
        current: bool,
        profile: &DisplayPreference,
        resolved: Resolved,
    ) {
        let entry = MonitorStatus {
            monitor,
            current,
            profile: resolved
                .profile
                .as_ref()
                .map_or_else(|| "sRGB".into(), |(target, _)| target.name().to_owned()),
            source: resolved.note.source(profile),
            detail: resolved.note.description(),
            allows_profile: resolved.note.allows_profile(),
        };
        self.monitors.push(entry);
        if current {
            self.current = resolved;
        }
    }
}

pub(super) struct Resolved {
    profile: Option<(Target, Vec<u8>)>,
    note: Note,
}

impl Resolved {
    fn srgb(note: Note) -> Self {
        Self {
            profile: None,
            note,
        }
    }

    pub(super) fn profile(icc: Vec<u8>) -> Option<Self> {
        let target = Target::from_icc(&icc)?;
        Some(Self {
            profile: Some((target, icc)),
            note: Note::None,
        })
    }

    fn resolve_choice(preference: &DisplayPreference, system: impl FnOnce() -> Self) -> Self {
        match preference {
            DisplayPreference::System => system(),
            DisplayPreference::Srgb => Self::srgb(Note::None),
            DisplayPreference::Profile(path) => Self::file(path),
        }
    }

    pub(super) fn system_fallback() -> Self {
        Self::srgb(Note::SystemFallback)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn compositor() -> Self {
        Self::srgb(Note::Compositor)
    }

    pub(super) fn file(path: &Path) -> Self {
        load_profile(path)
            .ok()
            .and_then(Self::profile)
            .unwrap_or_else(|| Self::srgb(Note::ProfileUnavailable))
    }
}

pub(super) fn load_profile(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_ICC_BYTES as u64 {
        return Err(std::io::Error::other("Expected an ICC file up to 16 MiB"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_ICC_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ICC_BYTES {
        return Err(std::io::Error::other("Expected an ICC file up to 16 MiB"));
    }
    Ok(bytes)
}

impl Request {
    fn for_window(app: &Laika, window: &Window, cx: &Context<Laika>) -> Self {
        let choices = Choices {
            fallback: app.prefs.get(&DISPLAY).clone(),
            overrides: app.prefs.get(&DISPLAY_OVERRIDES).clone(),
            forced: app.safe_mode
                || crate::runtime_options::display_forced_srgb(),
        };

        #[cfg(target_os = "macos")]
        {
            let outputs = mac_outputs(cx);
            let current = window
                .display(cx)
                .map(|display| u64::from(display.id()) as u32);
            Self::Mac {
                outputs,
                current,
                choices,
            }
        }

        #[cfg(target_os = "linux")]
        {
            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return Self::Fallback(Note::SystemFallback);
            };
            let window_id = match handle.as_raw() {
                RawWindowHandle::Wayland(_) => {
                    let current = window
                        .display(cx)
                        .and_then(|display| display.uuid().ok())
                        .map(|uuid| uuid.to_string());
                    let outputs = cx
                        .displays()
                        .iter()
                        .enumerate()
                        .filter_map(|(index, display)| {
                            Some(Monitor {
                                key: display.uuid().ok()?.to_string(),
                                name: generic_monitor_name(index, display.bounds().size),
                                hdr: None,
                            })
                        })
                        .collect();
                    return Self::Compositor {
                        outputs,
                        current,
                        forced: choices.forced,
                    };
                }
                RawWindowHandle::Xcb(handle) => handle.window.get(),
                RawWindowHandle::Xlib(handle) => handle.window as u32,
                _ => return Self::Fallback(Note::SystemFallback),
            };
            let bounds = window.bounds();
            Self::X11 {
                window: window_id,
                bounds: [
                    bounds.origin.x,
                    bounds.origin.y,
                    bounds.size.width,
                    bounds.size.height,
                ]
                .map(|pixels| f32::from(pixels).round() as i32),
                choices,
            }
        }
    }

    fn resolve(self) -> Report {
        match self {
            Self::Fallback(note) => Report::new(note),
            #[cfg(target_os = "macos")]
            Self::Mac {
                outputs,
                current,
                choices,
            } => {
                let mut report = Report::new(if choices.forced {
                    Note::Forced
                } else {
                    Note::SystemFallback
                });
                for MacOutput { id, monitor } in outputs {
                    let profile = choices.get(&monitor.key);
                    let selected = if choices.forced {
                        Resolved::srgb(Note::Forced)
                    } else {
                        Resolved::resolve_choice(profile, || {
                            space::display_icc(id)
                                .and_then(Resolved::profile)
                                .unwrap_or_else(Resolved::system_fallback)
                        })
                    };
                    report.add(monitor, current == Some(id), profile, selected);
                }
                report
            }
            #[cfg(target_os = "linux")]
            Self::X11 {
                window, choices, ..
            } => linux::resolve(window, choices),
            #[cfg(target_os = "linux")]
            Self::Compositor {
                outputs,
                current,
                forced,
            } => {
                let note = if forced {
                    Note::Forced
                } else {
                    Note::Compositor
                };
                let mut report = Report::new(note);
                for monitor in outputs {
                    let current = current.as_deref() == Some(&monitor.key);
                    report.add(
                        monitor,
                        current,
                        &DisplayPreference::System,
                        Resolved::srgb(note),
                    );
                }
                report
            }
        }
    }
}

fn generic_monitor_name(index: usize, size: gpui_pre::Size<gpui_pre::Pixels>) -> String {
    format!(
        "Display {} · {:.0} × {:.0}",
        index + 1,
        f32::from(size.width),
        f32::from(size.height)
    )
}

#[cfg(target_os = "macos")]
fn mac_outputs(cx: &gpui_pre::App) -> Vec<MacOutput> {
    let connected = mac_screen_details();
    cx.displays()
        .iter()
        .enumerate()
        .filter_map(|(index, display)| {
            let id = u64::from(display.id()) as u32;
            let key = format!("mac:{}", display.uuid().ok()?);
            let (name, hdr) = connected
                .get(&id)
                .cloned()
                .unwrap_or_else(|| (generic_monitor_name(index, display.bounds().size), None));
            Some(MacOutput {
                id,
                monitor: Monitor { key, name, hdr },
            })
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn mac_screen_details() -> std::collections::HashMap<u32, (String, Option<bool>)> {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel};
    use objc2_foundation::NSString;

    let mut result = std::collections::HashMap::new();
    // SAFETY: AppKit is accessed on the GUI thread. NSScreen owns the objects for the
    // duration of this call and the returned metadata is copied into Rust values.
    unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        let key = NSString::from_str("NSScreenNumber");
        for index in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
            let description: *mut AnyObject = msg_send![screen, deviceDescription];
            let number: *mut AnyObject = msg_send![description, objectForKey: &*key];
            if number.is_null() {
                continue;
            }
            let id: u32 = msg_send![number, unsignedIntValue];
            let name: *const NSString = msg_send![screen, localizedName];
            let name = name
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Display {id}"));
            let reports_hdr: bool = msg_send![screen, respondsToSelector: sel!(maximumPotentialExtendedDynamicRangeColorComponentValue)];
            let hdr = reports_hdr.then(|| {
                let potential: f64 = msg_send![
                    screen,
                    maximumPotentialExtendedDynamicRangeColorComponentValue
                ];
                potential > 1.0
            });
            result.insert(id, (name, hdr));
        }
    }
    result
}

#[cfg(target_os = "macos")]
pub(crate) fn tag_surface(window: &Window, icc: Option<&[u8]>) -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    use objc2_core_foundation::CFData;
    use objc2_core_graphics::{CGColorSpace, kCGColorSpaceSRGB};

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    let view = handle.ns_view.as_ptr() as *mut AnyObject;
    let space = match icc {
        // SAFETY: the ICC-data initializer takes CFData.
        Some(icc) => unsafe { CGColorSpace::with_icc_data(Some(&CFData::from_bytes(icc))) },
        // SAFETY: a Core Graphics constant.
        None => CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })),
    };
    let Some(space) = space else { return false };
    // SAFETY: the window owns the view and its layer while borrowed. Check for the
    // CAMetalLayer setter before sending it a Core Graphics colour space.
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        if layer.is_null() {
            return false;
        }
        let supports_color_space: bool = msg_send![layer, respondsToSelector: sel!(setColorspace:)];
        if !supports_color_space {
            return false;
        }
        let _: () = msg_send![layer, setColorspace: &*space];
    }
    true
}

impl Laika {
    pub(crate) fn watch_display(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) {
            return;
        }
        let timer = cx.background_executor().clone();
        self.display.poll = Some(cx.spawn(async move |app, cx| {
            loop {
                timer.timer(LOOK_EVERY).await;
                if app
                    .update(cx, |app, cx| {
                        if app.display.checked.as_ref().is_some() {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn sync_display(&mut self, window: &Window, cx: &mut Context<Self>) {
        // Headless app tests may set their own target.
        if cfg!(test) {
            return;
        }
        let request = Request::for_window(self, window, cx);
        if let Some((resolved_request, report)) = self.display.ready.take()
            && resolved_request == request
        {
            self.apply_report(report, window, cx);
        }
        if self.display.resolving.is_some()
            || self
                .display
                .checked
                .as_ref()
                .is_some_and(|(checked, at)| *checked == request && at.elapsed() < LOOK_EVERY)
        {
            return;
        }
        if self.display.applied.is_none() {
            self.display.note = Note::Looking;
        }
        self.display.checked = Some((request.clone(), Instant::now()));
        let work = cx.background_executor().spawn({
            let request = request.clone();
            async move { request.resolve() }
        });
        self.display.resolving = Some(cx.spawn(async move |app, cx| {
            let resolved = work.await;
            let _ = app.update(cx, |app, cx| {
                app.display.resolving = None;
                app.display.ready = Some((request, resolved));
                cx.notify();
            });
        }));
    }

    fn apply_report(&mut self, report: Report, window: &Window, cx: &mut Context<Self>) {
        let Report {
            mut monitors,
            current,
        } = report;
        self.apply_display(current, window, cx);
        #[cfg(target_os = "macos")]
        if self.display.note == Note::SurfaceFallback
            && let Some(active) = monitors.iter_mut().find(|monitor| monitor.current)
        {
            active.profile = "sRGB".into();
            active.source = "Fallback";
            active.detail = self.display.note.description();
        }
        if self.display.monitors != monitors {
            self.display.monitors = monitors;
            cx.notify();
        }
    }

    pub(crate) fn monitor_status(&self) -> &[MonitorStatus] {
        &self.display.monitors
    }

    #[cfg(test)]
    pub(crate) fn set_test_monitors(&mut self, monitors: Vec<MonitorStatus>) {
        self.display.monitors = monitors;
    }

    fn apply_display(&mut self, resolved: Resolved, _window: &Window, cx: &mut Context<Self>) {
        let Resolved { profile, note } = resolved;
        #[cfg_attr(target_os = "linux", allow(unused_mut))]
        let mut note = note;
        #[cfg_attr(target_os = "linux", allow(unused_mut))]
        let (mut target, _icc) =
            profile.map_or((Target::SRGB, None), |(target, icc)| (target, Some(icc)));
        if self.display.applied.as_ref() != Some(&target) {
            #[cfg(target_os = "macos")]
            if !tag_surface(_window, _icc.as_deref()) && _icc.is_some() {
                tag_surface(_window, None);
                target = Target::SRGB;
                note = Note::SurfaceFallback;
            }
            self.display.applied = Some(target.clone());
            self.use_display(target, cx);
        }
        if self.display.note != note {
            self.display.note = note;
            if note == Note::ProfileUnavailable {
                self.show_settings_notice(
                    "Laika couldn’t use the selected ICC profile and is displaying in sRGB.",
                    DISPLAY.definition,
                    cx,
                );
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

    use super::*;
    use crate::imaging::{self, DEFAULT_WHITE, Prepared, Settings, Show, output::ColorSpace};

    #[test]
    fn a_chosen_display_profile_preserves_wide_gamut_preview_patches() {
        let icc = imaging::space::named_icc(ColorSpace::DisplayP3).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Display P3.icc");
        std::fs::write(&path, &icc).unwrap();
        let (target, _) = Resolved::file(&path)
            .profile
            .expect("a usable display profile");

        // The left patch is P3 red and the right patch is sRGB red encoded in P3.
        let patches = image::RgbImage::from_fn(64, 32, |x, _| {
            image::Rgb(if x < 32 { [255, 0, 0] } else { [234, 51, 35] })
        });
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder.set_icc_profile(icc).unwrap();
        encoder
            .write_image(patches.as_raw(), 64, 32, ExtendedColorType::Rgb8)
            .unwrap();
        let source = imaging::decode::decode_bytes(&bytes, None).unwrap();
        let prepared = Prepared::new(Arc::new(source));
        for (target, expected) in [
            (&target, [[255, 0, 0], [234, 51, 35]]),
            (&Target::SRGB, [[255, 0, 0], [255, 0, 0]]),
        ] {
            let preview = imaging::develop_to(
                &prepared,
                &Settings::default(),
                DEFAULT_WHITE,
                Show::Photo,
                target,
            );
            let actual = [16, 48].map(|x| {
                let i = (16 * preview.width as usize + x) * 4;
                [preview.bgra[i + 2], preview.bgra[i + 1], preview.bgra[i]]
            });
            let max_error = actual
                .into_iter()
                .flatten()
                .zip(expected.into_iter().flatten())
                .map(|(actual, expected)| actual.abs_diff(expected))
                .max()
                .unwrap();
            assert!(
                max_error <= 1,
                "{}: {actual:?}, expected {expected:?}",
                target.name()
            );
            eprintln!(
                "{}: {actual:?}; max channel error {max_error}/255",
                target.name()
            );
        }
    }

    #[test]
    fn display_profiles_and_hdr_choices_follow_the_current_monitor() {
        use crate::settings::MonitorPreference;

        let dir = tempfile::tempdir().unwrap();
        let p3 = dir.path().join("P3.icc");
        std::fs::write(
            &p3,
            imaging::space::named_icc(ColorSpace::DisplayP3).unwrap(),
        )
        .unwrap();
        let choices = Choices {
            fallback: DisplayPreference::System,
            forced: false,
            overrides: [
                (
                    "wide".into(),
                    MonitorPreference {
                        profile: Some(DisplayPreference::Profile(p3)),
                        hdr_preview: true,
                    },
                ),
                (
                    "standard".into(),
                    MonitorPreference {
                        profile: Some(DisplayPreference::Srgb),
                        hdr_preview: false,
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        let windows_on = |current| {
            let mut report = Report::new(Note::SystemFallback);
            for (key, name, hdr) in [
                ("wide", "Wide gamut", true),
                ("standard", "Standard gamut", false),
            ] {
                let profile = choices.get(key);
                report.add(
                    Monitor {
                        key: key.into(),
                        name: name.into(),
                        hdr: Some(hdr),
                    },
                    key == current,
                    profile,
                    Resolved::resolve_choice(profile, Resolved::system_fallback),
                );
            }
            report
        };
        let first = windows_on("wide");
        assert_eq!(
            first
                .monitors
                .iter()
                .find(|entry| entry.current)
                .unwrap()
                .monitor
                .name,
            "Wide gamut"
        );
        assert_eq!(first.monitors[0].source, "Chosen");
        assert!(first.current.profile.is_some());
        assert!(choices.overrides["wide"].hdr_preview);
        let second = windows_on("standard");
        assert_eq!(
            second
                .monitors
                .iter()
                .find(|entry| entry.current)
                .unwrap()
                .profile,
            "sRGB"
        );
        assert!(second.current.profile.is_none());
        assert!(!choices.overrides["standard"].hdr_preview);

        let missing = DisplayPreference::Profile(dir.path().join("missing.icc"));
        let fallback = Resolved::resolve_choice(&missing, Resolved::system_fallback);
        assert_eq!(fallback.note.source(&missing), "Fallback");
        assert!(fallback.profile.is_none());
    }
}
