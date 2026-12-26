//! Read-only Windows Portable Devices sessions for USB MTP and PTP.

use std::collections::HashSet;
use std::io::Write;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use gpui_pre::AsyncApp;
use windows::Win32::{
    Devices::PortableDevices::*,
    Foundation::{GENERIC_READ, PROPERTYKEY, RPC_E_CHANGED_MODE},
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, STGM_READ,
        StructuredStorage::{PROPVARIANT, PropVariantToStringAlloc},
    },
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::{
    Device,
    staging::{self, Downloaded, File, Transfers},
};
use crate::ingest::{Candidate, Progress, ScanOptions};

struct Com(bool);

impl Com {
    fn enter() -> windows::core::Result<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        result.ok().map(|()| Self(true))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

struct DeviceIds(Vec<PWSTR>);

impl Drop for DeviceIds {
    fn drop(&mut self) {
        for id in &self.0 {
            unsafe { CoTaskMemFree(Some(id.0.cast())) }
        }
    }
}

fn take_string(value: PWSTR) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let text = unsafe { value.to_string() }
        .ok()
        .filter(|text| !text.is_empty());
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    text
}

pub(super) fn discover() -> Result<Vec<Device>, String> {
    discover_usb().map_err(|error| error.to_string())
}

fn discover_usb() -> windows::core::Result<Vec<Device>> {
    let _com = Com::enter()?;
    unsafe {
        let manager: IPortableDeviceManager =
            CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)?;
        let mut count = 0;
        manager.GetDevices(std::ptr::null_mut(), &mut count)?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut ids = DeviceIds(vec![PWSTR::null(); count as usize]);
        manager.GetDevices(ids.0.as_mut_ptr(), &mut count)?;
        Ok(ids
            .0
            .iter()
            .take(count as usize)
            .filter_map(|id| {
                if id.is_null() {
                    return None;
                }
                let pnp_id = id.to_string().ok()?;
                // WPD also advertises network devices and disk volumes. The USB camera and
                // media-device interfaces carry the USB VID/PID in their PnP instance path.
                if !pnp_id.to_ascii_lowercase().contains("usb#vid_") {
                    return None;
                }
                let id = PCWSTR(id.0);
                let mut len = 0;
                let name = (|| {
                    manager
                        .GetDeviceFriendlyName(id, PWSTR::null(), &mut len)
                        .ok()?;
                    let mut buffer = vec![0; len as usize];
                    manager
                        .GetDeviceFriendlyName(id, PWSTR(buffer.as_mut_ptr()), &mut len)
                        .ok()?;
                    let end = buffer
                        .iter()
                        .position(|&word| word == 0)
                        .unwrap_or(buffer.len());
                    String::from_utf16(&buffer[..end])
                        .ok()
                        .filter(|name| !name.is_empty())
                })()
                .unwrap_or_else(|| "USB media device".into());
                Some(Device { name, id: pnp_id })
            })
            .collect())
    }
}

struct Session(IPortableDevice);

impl Session {
    fn open(id: &str) -> windows::core::Result<Self> {
        unsafe {
            let client: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            client.SetStringValue(&WPD_CLIENT_NAME, w!("Laika"))?;
            client.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, GENERIC_READ.0)?;
            let device: IPortableDevice =
                CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)?;
            let id = HSTRING::from(id);
            device.Open(PCWSTR(id.as_ptr()), &client)?;
            Ok(Self(device))
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Close() };
    }
}

pub(super) struct Access(String);

pub(super) async fn scan(
    device: Device,
    options: ScanOptions,
    cancel: Arc<AtomicBool>,
    cx: &AsyncApp,
) -> Result<(Vec<File>, Access), String> {
    cx.background_executor()
        .spawn(async move {
            let files = scan_objects(&device.id, &options, &cancel).map_err(|error| {
                format!(
                    "Unlock the device and choose File Transfer or Photo Transfer on it. {error}"
                )
            })?;
            Ok((files, Access(device.id)))
        })
        .await
}

fn string(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<String> {
    take_string(unsafe { values.GetStringValue(key) }.ok()?)
}

fn scan_objects(
    id: &str,
    options: &ScanOptions,
    cancel: &AtomicBool,
) -> windows::core::Result<Vec<File>> {
    let _com = Com::enter()?;
    let session = Session::open(id)?;
    let mut folders = vec![unsafe { WPD_DEVICE_OBJECT_ID.to_string()? }];
    let mut visited = HashSet::new();
    let mut files = Vec::new();
    let patterns = options.patterns();
    unsafe {
        let content = session.0.Content()?;
        let properties = content.Properties()?;
        let keys: IPortableDeviceKeyCollection =
            CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)?;
        for key in [
            &WPD_OBJECT_CONTENT_TYPE,
            &WPD_OBJECT_NAME,
            &WPD_OBJECT_ORIGINAL_FILE_NAME,
            &WPD_OBJECT_PERSISTENT_UNIQUE_ID,
            &WPD_OBJECT_SIZE,
        ] {
            keys.Add(key)?;
        }

        while let Some(folder) = folders.pop() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if !visited.insert(folder.clone()) {
                continue;
            }
            let folder_id = HSTRING::from(&folder);
            let children = content.EnumObjects(0, PCWSTR(folder_id.as_ptr()), None)?;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let mut batch = DeviceIds(vec![PWSTR::null(); 32]);
                let mut count = 0;
                children.Next(&mut batch.0, &mut count).ok()?;
                if count == 0 {
                    break;
                }
                for item in batch.0.iter().take(count as usize) {
                    if item.is_null() || cancel.load(Ordering::Relaxed) {
                        continue;
                    }
                    let Ok(values) = properties.GetValues(PCWSTR(item.0), &keys) else {
                        continue;
                    };
                    let kind = values.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
                    let name = string(&values, &WPD_OBJECT_ORIGINAL_FILE_NAME)
                        .or_else(|| string(&values, &WPD_OBJECT_NAME));
                    if matches!(
                        kind,
                        Some(WPD_CONTENT_TYPE_FOLDER | WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT)
                    ) {
                        if !(options.hide_folders && name.is_some_and(|name| name.starts_with('.')))
                            && let Ok(id) = item.to_string()
                        {
                            folders.push(id);
                        }
                        continue;
                    }
                    let Some(name) = name else { continue };
                    let size = values
                        .GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE)
                        .unwrap_or_default();
                    if !options.accepts_device_file(&name, size, &patterns) {
                        continue;
                    }
                    let Some(id) = string(&values, &WPD_OBJECT_PERSISTENT_UNIQUE_ID) else {
                        continue;
                    };
                    files.push(File {
                        id,
                        folder: folder.clone(),
                        name,
                        size,
                    });
                }
            }
        }
    }
    Ok(files)
}

impl Access {
    pub(super) async fn download(
        &self,
        transfers: Transfers,
        directory: Arc<tempfile::TempDir>,
        cancel: Arc<AtomicBool>,
        cx: &AsyncApp,
        progress: Arc<Mutex<Progress>>,
    ) -> Downloaded {
        let device = self.0.clone();
        cx.background_executor()
            .spawn(async move {
                let _directory = directory;
                let connection = Connection::open(&device);
                staging::download_all(transfers, &cancel, &progress, |file, id| {
                    connection
                        .as_ref()
                        .map_err(|error| format!("Couldn’t open the device. {error}"))?
                        .download(file, &id, &cancel)
                })
            })
            .await
    }
}

struct Connection {
    content: IPortableDeviceContent,
    resources: IPortableDeviceResources,
    // Fields drop in order, so release the interfaces before closing the session and COM.
    _session: Session,
    _com: Com,
}

impl Connection {
    fn open(device: &str) -> windows::core::Result<Self> {
        let com = Com::enter()?;
        let session = Session::open(device)?;
        let content = unsafe { session.0.Content()? };
        let resources = unsafe { content.Transfer()? };
        Ok(Self {
            content,
            resources,
            _session: session,
            _com: com,
        })
    }

    fn object_id(&self, id: &str) -> windows::core::Result<Option<String>> {
        // An object ID can change when the scan's session closes. Resolve its persistent ID
        // before reading in the transfer session, instead of opening a stale object ID.
        unsafe {
            let values: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            let id = HSTRING::from(id);
            values.SetStringValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID, PCWSTR(id.as_ptr()))?;
            let value = values.GetValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID)?;
            let ids: IPortableDevicePropVariantCollection = CoCreateInstance(
                &PortableDevicePropVariantCollection,
                None,
                CLSCTX_INPROC_SERVER,
            )?;
            ids.Add(&value)?;
            let resolved = self.content.GetObjectIDsFromPersistentUniqueIDs(&ids)?;
            let mut value = PROPVARIANT::default();
            resolved.GetAt(0, &mut value)?;
            Ok(take_string(PropVariantToStringAlloc(&value)?))
        }
    }

    fn download(&self, file: &Candidate, id: &str, cancel: &AtomicBool) -> Result<(), String> {
        let device_error = |error: windows::core::Error| {
            format!("Couldn’t read the file from the device. {error}")
        };
        let id = self
            .object_id(id)
            .map_err(device_error)?
            .ok_or("The item is no longer on the device. Refresh the list.")?;
        let id = HSTRING::from(id);
        let mut size = 0;
        let mut stream = None;
        unsafe {
            self.resources.GetStream(
                PCWSTR(id.as_ptr()),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut size,
                &mut stream,
            )
        }
        .map_err(device_error)?;
        let stream = stream.ok_or("The device did not provide a file stream.")?;
        let mut buffer = vec![0u8; size.clamp(4096, 1024 * 1024) as usize];
        let mut target =
            std::fs::File::create_new(&file.path).map_err(|error| error.to_string())?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Transfer cancelled.".into());
            }
            let mut count = 0;
            unsafe {
                stream.Read(
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    Some(&mut count),
                )
            }
            .ok()
            .map_err(device_error)?;
            if count == 0 {
                break;
            }
            let bytes = buffer
                .get(..count as usize)
                .ok_or("The device returned an invalid file block.")?;
            target.write_all(bytes).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}
