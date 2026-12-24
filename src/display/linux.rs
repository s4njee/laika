//! Resolve the X11 output a window occupies and read its display ICC profile.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use x11rb::protocol::randr::{Connection as OutputConnection, ConnectionExt as _};
use x11rb::protocol::xinerama;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use zbus::{
    blocking::{
        Connection as BusConnection, Proxy, connection::Builder, proxy::Builder as ProxyBuilder,
    },
    proxy::CacheProperties,
    zvariant::OwnedObjectPath,
};

use crate::settings::DisplayPreference;

use super::{Choices, MAX_ICC_BYTES, Monitor, Note, Report, Resolved, load_profile};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    fn intersection(self, other: Self) -> u64 {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        u64::try_from(width.max(0) as i64 * height.max(0) as i64).unwrap_or(0)
    }
}

struct Output {
    id: u32,
    name: String,
    rect: Rect,
    primary: bool,
}

fn window_output(window: Rect, outputs: &[Output]) -> Option<&Output> {
    outputs
        .iter()
        .max_by_key(|output| (window.intersection(output.rect), output.primary))
}

pub(super) fn secondary_bounds(window: u32) -> Option<[i32; 4]> {
    let (connection, root) = connection(window)?;
    let window = window_rect(&connection, window, root)?;
    let outputs = outputs(&connection, root)?;
    let current = window_output(window, &outputs)?;
    let output = outputs.iter().find(|output| output.rect != current.rect)?;
    let Rect { x, y, width, height } = output.rect;
    Some([x, y, width, height])
}

pub(super) fn window_outputs(window: u32) -> Option<(String, Vec<(String, [i32; 4])>)> {
    let (connection, root) = connection(window)?;
    let rect = window_rect(&connection, window, root)?;
    let outputs = outputs(&connection, root)?;
    let current = window_output(rect, &outputs)?;
    let current = monitor(&connection, current).key;
    let displays = outputs.iter().map(|output| {
        let Rect { x, y, width, height } = output.rect;
        (monitor(&connection, output).key, [x, y, width, height])
    }).collect();
    Some((current, displays))
}

pub(super) fn resolve(window: u32, choices: Choices) -> Report {
    let Some((connection, root)) = connection(window) else {
        // A selected file can still be used when there is no RandR output information.
        let mut report = Report::new(Note::SystemFallback);
        report.current = match &choices.fallback {
            _ if choices.forced => Resolved::srgb(Note::Forced),
            DisplayPreference::Srgb => Resolved::srgb(Note::None),
            DisplayPreference::Profile(path) => Resolved::file(path),
            DisplayPreference::System => Resolved::system_fallback(),
        };
        return report;
    };
    // XWayland hands buffers to a Wayland compositor with the compositor's interpretation.
    let compositor = connection
        .query_extension(b"XWAYLAND")
        .ok()
        .and_then(|reply| reply.reply().ok())
        .is_some_and(|reply| reply.present)
        || atom(&connection, b"_XWAYLAND_GLOBAL_OUTPUT_SCALE").is_some_and(|property| {
            connection
                .get_property(false, root, property, AtomEnum::ANY, 0, 0)
                .ok()
                .and_then(|reply| reply.reply().ok())
                .is_some_and(|reply| reply.type_ != 0)
        });
    let outputs = outputs(&connection, root).unwrap_or_default();
    let compositor = compositor
        || outputs
            .iter()
            .any(|output| output.name.starts_with("XWAYLAND"));
    let active =
        window_rect(&connection, window, root).and_then(|rect| window_output(rect, &outputs));
    let default_note = if choices.forced {
        Note::Forced
    } else if compositor {
        Note::Compositor
    } else {
        Note::SystemFallback
    };
    let mut report = Report::new(default_note);
    if outputs.is_empty() && !choices.forced && !compositor {
        report.current = resolve_profile(&connection, root, None, 0, &choices.fallback);
    }
    for output in &outputs {
        let mut monitor = monitor(&connection, output);
        if compositor {
            monitor.hdr = None;
        }
        let selected = choices.get(&monitor.key);
        let resolved = if choices.forced || compositor {
            Resolved::srgb(default_note)
        } else {
            resolve_profile(&connection, root, Some(output), outputs.len(), selected)
        };
        report.add(
            monitor,
            active.is_some_and(|active| active.id == output.id),
            selected,
            resolved,
        );
    }
    report
}

fn resolve_profile(
    connection: &RustConnection,
    root: u32,
    output: Option<&Output>,
    count: usize,
    profile: &DisplayPreference,
) -> Resolved {
    Resolved::resolve_choice(profile, || {
        if let Some(profile) = output
            .and_then(|output| colord_profile(&output.name))
            .and_then(Resolved::profile)
        {
            return profile;
        }
        if let Some(profile) = output
            .and_then(|output| output_icc(connection, output.id))
            .and_then(Resolved::profile)
        {
            return profile;
        }
        root_icc(connection, root, output, count)
            .and_then(Resolved::profile)
            .unwrap_or_else(Resolved::system_fallback)
    })
}

fn monitor(connection: &RustConnection, output: &Output) -> Monitor {
    let edi = atom(connection, b"EDID").and_then(|property| {
        let reply = connection
            .randr_get_output_property(output.id, property, AtomEnum::ANY, 0, 1024, false, false)
            .ok()?
            .reply()
            .ok()?;
        (reply.format == 8 && reply.bytes_after == 0).then_some(reply.data)
    });
    let edid = edi.as_deref().and_then(Edid::read);
    let name = edid
        .as_ref()
        .and_then(|edid| edid.name.as_ref())
        .map_or_else(
            || output.name.clone(),
            |name| format!("{name} · {}", output.name),
        );
    let key = match &edid {
        Some(edid) => format!("x11:{}:{:016x}", output.name, edid.fingerprint),
        None => format!("x11:{}", output.name),
    };
    Monitor {
        key,
        name,
        hdr: edid.map(|edid| edid.hdr),
    }
}

struct Edid {
    fingerprint: u64,
    name: Option<String>,
    hdr: bool,
}

impl Edid {
    fn read(bytes: &[u8]) -> Option<Self> {
        let base = bytes.get(..128)?;
        if base[..8] != [0, 255, 255, 255, 255, 255, 255, 0] {
            return None;
        }
        let name = base[54..126]
            .chunks_exact(18)
            .find(|block| block[..5] == [0, 0, 0, 0xfc, 0])
            .and_then(|block| std::str::from_utf8(&block[5..]).ok())
            .map(|name| {
                name.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0')
                    .to_owned()
            })
            .filter(|name| !name.is_empty());
        let fingerprint = base[8..18]
            .iter()
            .chain(name.as_deref().unwrap_or("").as_bytes())
            .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
            });
        let hdr = bytes[128..]
            .chunks_exact(128)
            .take(usize::from(base[126]))
            .any(cta_has_hdr);
        Some(Self {
            fingerprint,
            name,
            hdr,
        })
    }
}

fn cta_has_hdr(extension: &[u8]) -> bool {
    let end = usize::from(extension[2]);
    if extension[0] != 0x02 || !(4..=127).contains(&end) {
        return false;
    }
    let mut position = 4;
    while position < end {
        let header = extension[position];
        let length = usize::from(header & 0x1f);
        let start = position + 1;
        position = start + length;
        if position > end {
            break;
        }
        if header >> 5 == 7 && length >= 2 && extension[start] == 0x06 {
            // SMPTE ST 2084 (PQ) or Hybrid Log-Gamma (HLG).
            return extension[start + 1] & 0x0c != 0;
        }
    }
    false
}

fn connection(window: u32) -> Option<(RustConnection, u32)> {
    let (connection, _) = x11rb::connect(None).ok()?;
    let root = connection.get_geometry(window).ok()?.reply().ok()?.root;
    Some((connection, root))
}

fn window_rect(connection: &RustConnection, window: u32, root: u32) -> Option<Rect> {
    let size = connection.get_geometry(window).ok()?.reply().ok()?;
    let origin = connection
        .translate_coordinates(window, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some(Rect {
        x: origin.dst_x.into(),
        y: origin.dst_y.into(),
        width: size.width.into(),
        height: size.height.into(),
    })
}

fn outputs(connection: &RustConnection, root: u32) -> Option<Vec<Output>> {
    let resources = connection
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    let primary = connection
        .randr_get_output_primary(root)
        .ok()?
        .reply()
        .ok()
        .map(|reply| reply.output);
    Some(
        resources
            .outputs
            .into_iter()
            .filter_map(|id| {
                let info = connection
                    .randr_get_output_info(id, resources.config_timestamp)
                    .ok()?
                    .reply()
                    .ok()?;
                if info.connection != OutputConnection::CONNECTED || info.crtc == 0 {
                    return None;
                }
                let crtc = connection
                    .randr_get_crtc_info(info.crtc, resources.config_timestamp)
                    .ok()?
                    .reply()
                    .ok()?;
                Some(Output {
                    id,
                    name: String::from_utf8(info.name).ok()?,
                    primary: primary == Some(id),
                    rect: Rect {
                        x: crtc.x.into(),
                        y: crtc.y.into(),
                        width: crtc.width.into(),
                        height: crtc.height.into(),
                    },
                })
            })
            .collect(),
    )
}

fn atom(connection: &RustConnection, name: &[u8]) -> Option<Atom> {
    let atom = connection.intern_atom(true, name).ok()?.reply().ok()?.atom;
    (atom != 0).then_some(atom)
}

fn output_icc(connection: &RustConnection, output: u32) -> Option<Vec<u8>> {
    let property = atom(connection, b"_ICC_PROFILE")?;
    let reply = connection
        .randr_get_output_property(
            output,
            property,
            AtomEnum::CARDINAL,
            0,
            (MAX_ICC_BYTES / 4) as u32,
            false,
            false,
        )
        .ok()?
        .reply()
        .ok()?;
    (reply.format == 8 && reply.bytes_after == 0).then_some(reply.data)
}

fn root_icc(
    connection: &RustConnection,
    root: u32,
    output: Option<&Output>,
    count: usize,
) -> Option<Vec<u8>> {
    let numbered = output.and_then(|output| {
        let screens = xinerama::query_screens(connection)
            .ok()?
            .reply()
            .ok()?
            .screen_info;
        screens.iter().position(|screen| {
            output.rect
                == Rect {
                    x: screen.x_org.into(),
                    y: screen.y_org.into(),
                    width: screen.width.into(),
                    height: screen.height.into(),
                }
        })
    });
    // Do not use the primary's profile for a different monitor whose screen index is unknown.
    let name = match numbered {
        Some(index) if index > 0 => format!("_ICC_PROFILE_{index}"),
        Some(_) => "_ICC_PROFILE".into(),
        None if count <= 1 || output.is_some_and(|output| output.primary) => "_ICC_PROFILE".into(),
        None => return None,
    };
    let property = atom(connection, name.as_bytes())?;
    let reply = connection
        .get_property(
            false,
            root,
            property,
            AtomEnum::CARDINAL,
            0,
            (MAX_ICC_BYTES / 4) as u32,
        )
        .ok()?
        .reply()
        .ok()?;
    (reply.format == 8 && reply.bytes_after == 0).then_some(reply.value)
}

fn colord_profile(output: &str) -> Option<Vec<u8>> {
    // Reuse the system bus connection across display checks. Recover if the bus restarts.
    static BUS: Mutex<Option<BusConnection>> = Mutex::new(None);
    let mut bus = BUS.lock().ok()?;
    if bus.is_none() {
        *bus = Some(
            Builder::system()
                .ok()?
                .method_timeout(Duration::from_millis(750))
                .build()
                .ok()?,
        );
    }
    let filename = match colord_filename(bus.as_ref()?, output) {
        Ok(filename) => filename?,
        Err(zbus::Error::InputOutput(_)) => {
            *bus = None;
            return None;
        }
        Err(_) => return None,
    };
    let filename = Path::new(&filename);
    filename
        .is_absolute()
        .then(|| load_profile(filename).ok())
        .flatten()
}

fn colord_filename(connection: &BusConnection, output: &str) -> zbus::Result<Option<String>> {
    const SERVICE: &str = "org.freedesktop.ColorManager";
    const QUALIFIERS: &[&str] = &["*"];
    let object = |path: OwnedObjectPath, interface: &'static str| -> zbus::Result<Proxy<'_>> {
        ProxyBuilder::new(connection)
            .destination(SERVICE)?
            .path(path)?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()
    };
    let manager = Proxy::new(
        connection,
        SERVICE,
        "/org/freedesktop/ColorManager",
        SERVICE,
    )?;
    let device: OwnedObjectPath = manager.call("FindDeviceByProperty", &("XRANDR_name", output))?;
    let device = object(device, "org.freedesktop.ColorManager.Device")?;
    if device.get_property::<String>("Kind")? != "display"
        || !device.get_property::<bool>("Enabled")?
    {
        return Ok(None);
    }
    let profile: OwnedObjectPath = device.call("GetProfileForQualifiers", &(QUALIFIERS,))?;
    let profile = object(profile, "org.freedesktop.ColorManager.Profile")?;
    profile.get_property("Filename").map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_monitor_with_the_most_window_coverage() {
        let rect = |x, width| Rect {
            x,
            y: 0,
            width,
            height: 600,
        };
        let outputs = [
            Output {
                id: 1,
                name: "DP-1".into(),
                rect: rect(-800, 800),
                primary: false,
            },
            Output {
                id: 2,
                name: "DP-2".into(),
                rect: rect(0, 1000),
                primary: true,
            },
        ];
        assert_eq!(window_output(rect(-400, 500), &outputs).unwrap().id, 1);
        assert_eq!(window_output(rect(-200, 400), &outputs).unwrap().id, 2);
        assert_eq!(window_output(rect(-50, 500), &outputs).unwrap().id, 2);
    }

    #[test]
    fn display_edid_reports_the_model_name_and_pq_capability() {
        let mut edid = [0; 256];
        edid[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        edid[54..59].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        edid[59..72].copy_from_slice(
            b"Wide display
",
        );
        edid[126] = 1;
        edid[128..135].copy_from_slice(&[2, 3, 7, 0, 0xe2, 0x06, 0x04]);
        let monitor = Edid::read(&edid).unwrap();
        assert_eq!(monitor.name.as_deref(), Some("Wide display"));
        assert!(monitor.hdr);
        edid[134] = 1;
        let monitor_sdr = Edid::read(&edid).unwrap();
        assert!(!monitor_sdr.hdr);
        assert_eq!(monitor.fingerprint, monitor_sdr.fingerprint);
        assert!(Edid::read(&edid[..127]).is_none());
    }

    #[test]
    #[ignore = "requires two active X11 RandR outputs"]
    fn x11_window_move_resolves_each_live_outputs_profile() {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{ConfigureWindowAux, CreateWindowAux, WindowClass};

        let (x11, screen) = x11rb::connect(None).unwrap();
        let root = x11.setup().roots[screen].root;
        let outputs = outputs(&x11, root).unwrap();
        let [first, second, ..] = outputs.as_slice() else {
            panic!("two active RandR connectors required")
        };
        let key = |output| monitor(&x11, output).key;
        let (first_key, second_key) = (key(first), key(second));
        assert_ne!(first_key, second_key);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Display P3.icc");
        std::fs::write(
            &path,
            crate::imaging::space::named_icc(crate::imaging::output::ColorSpace::DisplayP3)
                .unwrap(),
        )
        .unwrap();
        let choices = Choices {
            fallback: DisplayPreference::System,
            forced: false,
            overrides: [
                (
                    first_key.clone(),
                    crate::settings::MonitorPreference {
                        profile: Some(DisplayPreference::Profile(path)),
                        hdr_preview: false,
                    },
                ),
                (
                    second_key.clone(),
                    crate::settings::MonitorPreference {
                        profile: Some(DisplayPreference::Srgb),
                        hdr_preview: false,
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        let window = x11.generate_id().unwrap();
        x11.create_window(
            0,
            window,
            root,
            0,
            0,
            100,
            100,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .unwrap()
        .check()
        .unwrap();
        x11.map_window(window).unwrap().check().unwrap();
        for (output, expected, wide) in [(first, &first_key, true), (second, &second_key, false)] {
            x11.configure_window(
                window,
                &ConfigureWindowAux::new()
                    .x(output.rect.x + 20)
                    .y(output.rect.y + 20),
            )
            .unwrap()
            .check()
            .unwrap();
            let result = resolve(window, choices.clone());
            let active = result.monitors.iter().find(|entry| entry.current).unwrap();
            assert_eq!(&active.monitor.key, expected);
            assert_eq!(active.source, "Chosen");
            let target = result
                .current
                .profile
                .map_or(crate::imaging::space::Target::SRGB, |(target, _)| target);
            let actual = target.from_srgb_codes([255, 0, 0]);
            let expected = if wide { [234, 51, 35] } else { [255, 0, 0] };
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "{actual:?}"
            );
        }
        x11.destroy_window(window).unwrap().check().unwrap();
    }
}
