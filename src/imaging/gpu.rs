//! The develop pipeline on the GPU (L28).
//!
//! [`develop`] and [`develop16`] give what [`super::develop`] and [`super::develop16`] give,
//! computed by two wgpu compute passes: `gpu/core.wgsl` is the per-pixel pipeline (white
//! balance to vignette), stage for stage as `develop_core` has it, and `gpu/geometry.wgsl` is
//! the crop, straighten, transform and lens geometry and the grain. The CPU functions stay as
//! the reference: the tests here develop the same photos both ways and compare the bytes.
//!
//! [`develop_to`] and [`develop16_to`] write the pixels in a colour space other than sRGB
//! ([`Target`], L29), as the CPU's functions of the same names do: the first pass ends by
//! taking each pixel through the target's matrix and tone curves. Like the CPU's pipeline,
//! the pass keeps colours outside sRGB (channels below zero) all the way to that step, so
//! photos with such colours and targets that hold them are developed here like any other.
//!
//! What stays on the CPU is everything worked out once per photo or per Detail setting: the
//! photo's brightness and its two blurs ([`super::Prepared`]), and the sharpening and noise
//! reduction maps. They are uploaded once and kept with the photo, so an edit costs one
//! dispatch and one read back. Lookup tables (tone curve, mixer, grade, profile) are built by
//! the same code the CPU pipeline uses and sent as one buffer.
//!
//! Every function here returns `None` when there is no GPU to use (or `LAIKA_GPU=off`),
//! or when the photo asks for something the passes don't do: the caller then develops on the
//! CPU. Local adjustments (L26, [`super::masks`]) are one such thing: a photo with masks is
//! not developed on the GPU at all yet.
//!
//! In a browser (WebGPU) nothing can wait on the GPU: the device and every read back arrive
//! later. So the work is written once as futures ([`develop_to_async`], [`develop16_to_async`]),
//! which a page awaits after `open`. The functions without `_async` are those same futures
//! waited on, for the Mac app's background threads.

use std::sync::{Arc, Mutex, OnceLock};

use wgpu::util::DeviceExt;

use super::calibration::Calibration;
use super::curve::CurveLut;
use super::develop::{Developed, Developed16, Param, Settings, display_table, light_matrix, srgb_to_linear};
use super::effects::{Grain, Vignette, VignetteStyle};
use super::geometry::histogram_of;
use super::grading::Grade;
use super::lens::Defringe;
use super::mixer::Mixer;
use super::space::Target;
use super::{Prepared, SourceImage};

/// The most pixels a photo may have to be developed in one piece: its textures take about
/// 50 bytes a pixel while it runs.
const MOST_PIXELS: u64 = 64_000_000;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The per-pixel pipeline and the geometry, each writing 8 or 16 bits a channel.
    core: [wgpu::ComputePipeline; 2],
    geometry: [wgpu::ComputePipeline; 2],
    /// Stands in for the detail maps when there are none.
    blank: wgpu::TextureView,
    largest: u32,
}

/// What the GPU keeps for one photo between edits.
#[derive(Default)]
pub(crate) struct Cache {
    photo: OnceLock<Option<Photo>>,
    /// The detail maps last uploaded, by the address of the maps they were made from.
    detail: Mutex<Option<(usize, Arc<wgpu::TextureView>)>>,
}

struct Photo {
    src: wgpu::TextureView,
    maps: wgpu::TextureView,
}

/// Set when the GPU has refused work it was given (out of memory, a driver that can't run a
/// pass): develops go to the CPU from then on rather than failing one by one.
static BROKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static GPU: OnceLock<Option<Gpu>> = OnceLock::new();

#[cfg(any(target_os = "macos", target_os = "linux"))]
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(not(target_family = "wasm"))]
pub(crate) fn forced_off() -> bool {
    crate::runtime_options::gpu_forced_off()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn disabled() -> bool {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    forced_off()
}

#[cfg(not(target_family = "wasm"))]
fn gpu() -> Option<&'static Gpu> {
    if disabled() || BROKEN.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    GPU.get_or_init(|| {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            std::panic::catch_unwind(|| pollster::block_on(Gpu::open())).unwrap_or_else(|_| {
                log::warn!("Develop GPU initialization failed. Falling back to the CPU.");
                None
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        pollster::block_on(Gpu::open())
    })
    .as_ref()
}

/// In a browser the GPU is there once [`open`] has been awaited, and not before.
#[cfg(target_family = "wasm")]
fn gpu() -> Option<&'static Gpu> {
    if BROKEN.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    GPU.get()?.as_ref()
}

/// Find the GPU and build the passes, ahead of the first develop. Whether develops can run
/// on it. A browser only gives its GPU to something that waits for it, so there this has to
/// have been awaited before any develop is asked for.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub async fn open() -> bool {
    #[cfg(target_family = "wasm")]
    if GPU.get().is_none() {
        let _ = GPU.set(Gpu::open().await);
    }
    available()
}

/// Whether develops can run on the GPU on this machine.
pub fn available() -> bool {
    gpu().is_some()
}

/// The GPU's name, for the record.
pub fn adapter_name() -> Option<String> {
    gpu()?;
    ADAPTER.get().cloned()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn adapter_status() -> Option<(&'static str, bool)> {
    let name = ADAPTER.get()?;
    Some((name, !disabled() && !BROKEN.load(std::sync::atomic::Ordering::Relaxed)))
}

static ADAPTER: OnceLock<String> = OnceLock::new();

#[cfg(any(target_os = "macos", target_os = "linux"))]
static PREFERRED_ADAPTER: OnceLock<Option<String>> = OnceLock::new();
#[cfg(any(target_os = "macos", target_os = "linux"))]
static ADAPTER_CHOICES: OnceLock<Vec<(String, String)>> = OnceLock::new();

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn set_preferred_adapter(adapter: Option<String>) {
    let _ = PREFERRED_ADAPTER.set(adapter);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn adapter_choices() -> &'static [(String, String)] {
    ADAPTER_CHOICES.get().map_or(&[], Vec::as_slice)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn discover_adapters(instance: &wgpu::Instance) -> Vec<(String, String, wgpu::Adapter)> {
    let mut occurrences = std::collections::HashMap::<_, usize>::new();
    instance.enumerate_adapters(wgpu::Backends::all()).await.into_iter().filter_map(|adapter| {
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        let group = format!("{:?}:{}:{}:{}", info.backend, info.vendor, info.device, info.name);
        let index = occurrences.entry(group.clone()).or_default();
        *index += 1;
        Some((format!("{group}:{index}"), format!("{} ({:?})", info.name, info.backend), adapter))
    }).collect()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn probe_adapter_choices() {
    if ADAPTER_CHOICES.get().is_none() {
        let _ = std::panic::catch_unwind(|| {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let found = pollster::block_on(discover_adapters(&instance));
            let _ = ADAPTER_CHOICES.set(found.into_iter().map(|(id, name, _)| (id, name)).collect());
        });
    }
}

impl Gpu {
    async fn open() -> Option<Gpu> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // The passes are compute passes: of a browser's two backends only WebGPU has them.
        if cfg!(target_family = "wasm") {
            descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        }
        let instance = wgpu::Instance::new(descriptor);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let chosen = {
            let found = discover_adapters(&instance).await;
            let _ = ADAPTER_CHOICES.set(found.iter().map(|(id, label, _)| (id.clone(), label.clone())).collect());
            PREFERRED_ADAPTER.get().and_then(Option::as_ref).and_then(|requested| {
                found.into_iter().find_map(|(id, _, adapter)| (id == *requested).then_some(adapter))
            })
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let chosen: Option<wgpu::Adapter> = None;
        let adapter = match chosen {
            Some(adapter) => adapter,
            None => instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default()
            }).await.inspect_err(|error| log::debug!("Develop could not find a GPU adapter: {error}")).ok()?,
        };
        let info = adapter.get_info();
        // GPUI can draw the window with a software adapter. Develop already has a CPU
        // implementation, so running its compute shaders through that adapter adds overhead.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if info.device_type == wgpu::DeviceType::Cpu {
            log::info!("Develop is bypassing the software adapter {}", info.name);
            return None;
        }
        let limits = adapter.limits();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor { label: Some("laika develop"), required_limits: limits.clone(), ..Default::default() })
            .await
            .inspect_err(|error| log::warn!("Develop could not start the GPU device: {error}"))
            .ok()?;
        let texture = |binding: u32, sample_type: wgpu::TextureSampleType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let buffer = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let target = |binding: u32, format: wgpu::TextureFormat| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: wgpu::TextureViewDimension::D2 },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let pipeline = |source: &str, format: wgpu::TextureFormat, entries: &[wgpu::BindGroupLayoutEntry]| {
            let name = if format == wgpu::TextureFormat::Rgba8Uint { "rgba8uint" } else { "rgba16uint" };
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(source.replace("OUT_FORMAT", name).into()),
            });
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                ..Default::default()
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let formats = [wgpu::TextureFormat::Rgba8Uint, wgpu::TextureFormat::Rgba16Uint];
        let core = formats.map(|format| {
            pipeline(
                include_str!("gpu/core.wgsl"),
                format,
                &[
                    buffer(0, wgpu::BufferBindingType::Uniform),
                    buffer(1, wgpu::BufferBindingType::Storage { read_only: true }),
                    texture(2, float),
                    texture(3, float),
                    texture(4, float),
                    target(5, format),
                ],
            )
        });
        let geometry = formats.map(|format| {
            pipeline(
                include_str!("gpu/geometry.wgsl"),
                format,
                &[buffer(0, wgpu::BufferBindingType::Uniform), texture(1, wgpu::TextureSampleType::Uint), target(2, format)],
            )
        });
        let blank = upload(&device, &queue, 1, 1, &[1.0, 0.0, 0.0, 0.0]);
        let _ = ADAPTER.set(info.name);
        Some(Gpu { device, queue, core, geometry, blank, largest: limits.max_texture_dimension_2d })
    }

    fn fits(&self, w: u32, h: u32) -> bool {
        w > 0 && h > 0 && w <= self.largest && h <= self.largest && w as u64 * h as u64 <= MOST_PIXELS
    }
}

/// A texture of four floats a pixel, holding `data`.
fn upload(device: &wgpu::Device, queue: &wgpu::Queue, w: u32, h: u32, data: &[f32]) -> wgpu::TextureView {
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(data),
    );
    texture.create_view(&Default::default())
}

impl Photo {
    /// The photo's light as the pipeline reads it, and its maps.
    fn new(gpu: &Gpu, prepared: &Prepared) -> Photo {
        let source: &SourceImage = &prepared.source;
        let pixels = source.width as usize * source.height as usize;
        let mut light = Vec::with_capacity(pixels * 4);
        match &source.linear {
            Some(linear) => {
                for p in linear.chunks_exact(3) {
                    light.extend([p[0], p[1], p[2], 0.0]);
                }
            }
            None => {
                // The same table the reference reads 8-bit pixels through.
                let table: Vec<f32> = (0..256).map(|i| srgb_to_linear(i as f32 / 255.0)).collect();
                for p in source.rgb.chunks_exact(3) {
                    light.extend([table[p[0] as usize], table[p[1] as usize], table[p[2] as usize], 0.0]);
                }
            }
        }
        let (fine, coarse) = (prepared.fine(), prepared.coarse());
        let mut maps = Vec::with_capacity(pixels * 4);
        for i in 0..pixels {
            maps.extend([prepared.luma[i], fine[i], coarse[i], 0.0]);
        }
        Photo {
            src: upload(&gpu.device, &gpu.queue, source.width, source.height, &light),
            maps: upload(&gpu.device, &gpu.queue, source.width, source.height, &maps),
        }
    }
}

/// The uniform block both shaders read: floats in fours, then whole numbers in fours.
struct Block<const F: usize, const I: usize> {
    f: [[f32; 4]; F],
    i: [[u32; 4]; I],
}

impl<const F: usize, const I: usize> Block<F, I> {
    fn new() -> Self {
        Block { f: [[0.0; 4]; F], i: [[0; 4]; I] }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity((F + I) * 16);
        out.extend_from_slice(bytemuck::cast_slice(&self.f));
        out.extend_from_slice(bytemuck::cast_slice(&self.i));
        out
    }
}

// The flags `core.wgsl` reads.
const HAS_GAIN: u32 = 1;
const HAS_CHROMA: u32 = 2;
const HAS_CURVE: u32 = 4;
const HAS_MIXER: u32 = 8;
const BW: u32 = 16;
const HAS_GRADE: u32 = 32;
const HAS_LOOK: u32 = 64;
const HAS_VIGNETTE: u32 = 128;
const HAS_CALIBRATION: u32 = 256;
const HAS_DEFRINGE: u32 = 512;
const HAS_LENS_GAIN: u32 = 1024;
const DEEP: u32 = 2048;
const WARP_PLAIN: u32 = 4096;
const WARP_PROJECTIVE: u32 = 8192;
const HAS_UNRADIAL: u32 = 16384;
const HAS_TARGET: u32 = 32768;
const HAS_POINT_COLOUR: u32 = 65536;

// And the ones `geometry.wgsl` reads.
const PLAIN: u32 = 1;
const PROJECTIVE: u32 = 2;
const HAS_TCA: u32 = 4;
const HAS_GRAIN: u32 = 8;
const RESAMPLE: u32 = 16;

fn rows(m: &[[f32; 3]; 3], out: &mut [[f32; 4]]) {
    for (row, slot) in m.iter().zip(out) {
        *slot = [row[0], row[1], row[2], 0.0];
    }
}

/// Develop `prepared` on the GPU: what [`super::develop`] gives.
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(not(test), allow(dead_code))]
pub fn develop(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Option<Developed> {
    develop_to(prepared, settings, white, &Target::SRGB)
}

/// [`develop`], with the pixels written in `target`'s colour space: what
/// [`super::develop::develop_to`] gives.
#[cfg(not(target_family = "wasm"))]
pub fn develop_to(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Option<Developed> {
    pollster::block_on(develop_to_async(prepared, settings, white, target))
}

/// [`develop_to`], to be awaited.
pub async fn develop_to_async(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Option<Developed> {
    // A soft proof is a table the shaders don't have.
    if target.through_table() {
        return None;
    }
    // Blue, green, red, opaque: the bytes as they were read back.
    let (width, height, bgra) = run(prepared, settings, white, false, target).await?;
    let histogram = histogram_of(&bgra);
    let mut photo = Developed { width, height, bgra, histogram };
    settings.annotations.composite_preview(&mut photo, target);
    Some(photo)
}

/// Develop `prepared` at 16 bits a channel on the GPU: what [`super::develop16`] gives.
///
/// Export doesn't use it: a photo is exported once, and sending its pixels and maps to the
/// GPU takes longer than the CPU takes to develop them (see the timings in backlog L28). It
/// is kept, and tested against the CPU, for work that develops one photo many times.
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(not(test), allow(dead_code))]
pub fn develop16(prepared: &Prepared, settings: &Settings, white: (f32, f32)) -> Option<Developed16> {
    develop16_to(prepared, settings, white, &Target::SRGB)
}

/// [`develop16`], with the pixels written in `target`'s colour space: what
/// [`super::develop::develop16_to`] gives.
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(not(test), allow(dead_code))]
pub fn develop16_to(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Option<Developed16> {
    pollster::block_on(develop16_to_async(prepared, settings, white, target))
}

/// [`develop16_to`], to be awaited.
#[allow(dead_code)]
pub async fn develop16_to_async(prepared: &Prepared, settings: &Settings, white: (f32, f32), target: &Target) -> Option<Developed16> {
    // A soft proof is a table the shaders don't have.
    if target.through_table() {
        return None;
    }
    let (width, height, bytes) = run(prepared, settings, white, true, target).await?;
    let rgb = bytes.chunks_exact(8).flat_map(|p| [u16::from_le_bytes([p[0], p[1]]), u16::from_le_bytes([p[2], p[3]]), u16::from_le_bytes([p[4], p[5]])]).collect();
    Some(Developed16 { width, height, rgb })
}

/// Both passes and the read back: the output's size and its texels, row after row.
async fn run(prepared: &Prepared, settings: &Settings, white: (f32, f32), deep: bool, target: &Target) -> Option<(u32, u32, Vec<u8>)> {
    if gpu().is_none() || !settings.masks.is_none() {
        return None;
    }
    let corrected = prepared.retouched(settings.retouches);
    let capture = corrected.as_deref().unwrap_or(prepared);
    let Sent { device, staging, memory, validation, size: (ow, oh), row, padded } = send(capture, settings, white, deep, target)?;
    if let Some(error) = [memory.await, validation.await].into_iter().flatten().next() {
        eprintln!("The GPU refused a develop; developing on the CPU from now on. {error}");
        BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
        return None;
    }
    let slice = staging.slice(..);
    let (sender, receiver) = futures::channel::oneshot::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    // A browser maps the buffer in its own time; anywhere else it is waited for here, so the
    // answer is in the channel by the time it is asked.
    #[cfg(not(target_family = "wasm"))]
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    #[cfg(target_family = "wasm")]
    let _ = device;
    receiver.await.ok()?.ok()?;
    let mapped = slice.get_mapped_range();
    let mut out = vec![0u8; row * oh as usize];
    for (y, line) in out.chunks_exact_mut(row).enumerate() {
        line.copy_from_slice(&mapped[y * padded..y * padded + row]);
    }
    drop(mapped);
    staging.unmap();
    Some((ow, oh, out))
}

/// A develop the GPU has been given, and what is left to wait for: whether it refused the
/// work (out of memory first, then anything it found wrong), and the buffer the pixels come
/// back in, `row` bytes of each `padded` being a row of them.
struct Sent<M, V> {
    device: &'static wgpu::Device,
    staging: wgpu::Buffer,
    memory: M,
    validation: V,
    size: (u32, u32),
    row: usize,
    padded: usize,
}

/// Give the GPU both passes and the copy to read back. Nothing here waits: what catches the
/// GPU's objections can't be carried from thread to thread, and the Mac app waits for the
/// answers on a thread of its pool, so it is all closed before this returns.
fn send(
    capture: &Prepared,
    settings: &Settings,
    white: (f32, f32),
    deep: bool,
    target: &Target,
) -> Option<Sent<impl Future<Output = Option<wgpu::Error>> + use<>, impl Future<Output = Option<wgpu::Error>> + use<>>> {
    if !settings.masks.is_none() {
        return None;
    }
    let gpu = gpu()?;
    let (w, h) = (capture.width(), capture.height());
    let warp = capture.warp(settings);
    let positive = capture.positive(settings);
    let prepared = positive.as_deref().unwrap_or(capture);
    // The geometry pass has room for the manual change of radius and a profile's.
    if !gpu.fits(w, h) || warp.radial.len() > 2 {
        return None;
    }
    // Anything the GPU objects to from here on is caught, not left to stop the app.
    let scopes = [gpu.device.push_error_scope(wgpu::ErrorFilter::Validation), gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory)];
    let photo = prepared.gpu.photo.get_or_init(|| Some(Photo::new(gpu, prepared))).as_ref()?;
    let maps = prepared.detail_maps(settings);
    let detail = maps.as_ref().map(|maps| {
        let key = Arc::as_ptr(maps) as usize;
        let mut kept = prepared.gpu.detail.lock().unwrap_or_else(|e| e.into_inner());
        match &*kept {
            Some((made_for, view)) if *made_for == key => view.clone(),
            _ => {
                let pixels = w as usize * h as usize;
                let mut data = Vec::with_capacity(pixels * 4);
                for i in 0..pixels {
                    let gain = maps.gain.as_ref().map_or(1.0, |g| g[i]);
                    let [red, blue] = maps.chroma.as_ref().map_or([0.0; 2], |c| c[i]);
                    data.extend([gain, red, blue, 0.0]);
                }
                let view = Arc::new(upload(&gpu.device, &gpu.queue, w, h, &data));
                *kept = Some((key, view.clone()));
                view
            }
        }
    });

    // ---- the per-pixel pipeline's numbers and tables
    let mut block = Block::<23, 4>::new();
    let mut tables: Vec<f32> = display_table();
    let mut flags = if deep { DEEP } else { 0 };
    let s = |p: Param| settings.get(p) / 100.0;
    rows(&light_matrix(settings, white), &mut block.f[0..3]);
    block.f[3] = [s(Param::Shadows), s(Param::Highlights), s(Param::Whites), s(Param::Blacks)];
    block.f[4] = [s(Param::Texture), s(Param::Clarity), s(Param::Contrast), s(Param::Dehaze)];
    block.f[5] = [s(Param::Vibrance), s(Param::Saturation), 0.0, 0.0];
    if let Some(maps) = &maps {
        flags |= if maps.gain.is_some() { HAS_GAIN } else { 0 } | if maps.chroma.is_some() { HAS_CHROMA } else { 0 };
    }
    if let Some(calibration) = Calibration::new(settings) {
        flags |= HAS_CALIBRATION;
        block.f[5][3] = calibration.tint;
    }
    if let Some(d) = Defringe::new(settings) {
        flags |= HAS_DEFRINGE;
        block.f[6] = [d.purple, d.green, 0.0, 0.0];
        block.f[7] = [d.purple_hue.0, d.purple_hue.1, d.green_hue.0, d.green_hue.1];
    }
    if positive.is_none() && let Some(g) = capture.capture_gain(settings, (w, h)) {
        flags |= HAS_LENS_GAIN;
        block.f[8] = [g.centre.0, g.centre.1, g.per_pixel, g.amount];
        block.f[9] = [g.falloff[0], g.falloff[1], g.falloff[2], g.stops];
        block.f[10] = [g.start, 0.0, 0.0, 0.0];
    }
    if let Some(curve) = CurveLut::new(settings) {
        flags |= HAS_CURVE;
        block.i[1][1] = tables.len() as u32;
        for channel in &curve.0 {
            tables.extend_from_slice(channel);
        }
    }
    if let Some(mixer) = Mixer::new(settings) {
        flags |= HAS_MIXER;
        block.i[1][2] = tables.len() as u32;
        for table in [&mixer.hue, &mixer.saturation, &mixer.luminance, &mixer.grey] {
            tables.extend_from_slice(table);
        }
    }
    if settings.bw {
        flags |= BW;
    }
    if let Some(grade) = Grade::new(settings) {
        flags |= HAS_GRADE;
        block.i[2][0] = tables.len() as u32;
        tables.extend(grade.add.iter().flatten());
        block.i[2][1] = tables.len() as u32;
        tables.extend_from_slice(&grade.decode);
        block.i[2][2] = tables.len() as u32;
        tables.extend_from_slice(&grade.encode);
    }
    if !settings.bw && settings.mixer_on && let Some(swatches) = settings.point_colours.active() {
        use super::space::{FROM_PROPHOTO, TO_PROPHOTO};

        flags |= HAS_POINT_COLOUR;
        block.i[3][3] = tables.len() as u32;
        tables.push(swatches.iter().filter(|s| s.active()).count() as f32);
        tables.extend(TO_PROPHOTO.into_iter().flatten());
        tables.extend(FROM_PROPHOTO.into_iter().flatten());
        for swatch in swatches.iter().filter(|s| s.active()) {
            tables.extend(swatch.numbers());
            tables.push(swatch.variance);
        }
    }
    if let Some((look, amount)) = prepared.look(settings) {
        flags |= HAS_LOOK;
        block.f[5][2] = amount;
        block.i[2][3] = tables.len() as u32;
        look.pack_gpu(&mut tables);
    }
    if let Some(v) = Vignette::new(settings) {
        flags |= HAS_VIGNETTE;
        let frame = settings.crop.frame(&warp);
        block.f[11] = [v.amount, v.from, v.to, v.roundness];
        block.f[12] = [v.highlights, frame.aspect(), 0.0, 0.0];
        block.i[0][3] = match v.style {
            VignetteStyle::HighlightPriority => 0,
            VignetteStyle::ColorPriority => 1,
            VignetteStyle::PaintOverlay => 2,
        };
        block.f[13] = [frame.rot.0, frame.rot.1, frame.crop_centre.0, frame.crop_centre.1];
        block.f[14] = [frame.half.0, frame.half.1, warp.w, warp.h];
        block.f[15][0] = warp.norm;
        block.f[22] = warp.orientation.axes();
        rows(&warp.forward, &mut block.f[16..19]);
        flags |= if warp.plain { WARP_PLAIN } else { 0 } | if warp.projective { WARP_PROJECTIVE } else { 0 };
        if !warp.unradial.is_empty() {
            flags |= HAS_UNRADIAL;
            block.i[3][0] = tables.len() as u32;
            tables.extend_from_slice(&warp.unradial);
        }
    }
    // Where the finished pixels go. sRGB is the pass's own clamp; any other space sends its
    // matrix from linear sRGB and its three tone curves. (The fourth number of each of these
    // rows stays 0 whatever the target: the shader's grade counts on `f[19].w` being a zero.)
    if let (Some(matrix), Some(curves)) = (target.matrix(), target.curves()) {
        flags |= HAS_TARGET;
        rows(matrix, &mut block.f[19..22]);
        block.i[3][1] = tables.len() as u32;
        block.i[3][2] = super::space::STEPS as u32;
        for curve in curves {
            tables.extend_from_slice(&curve[..=super::space::STEPS]);
        }
    }
    block.i[0][0] = w;
    block.i[0][1] = h;
    block.i[0][2] = flags;
    // The display table starts the buffer.
    block.i[1][0] = 0;

    // ---- the geometry's
    let crop = settings.crop;
    let resample = !(crop.is_full() && warp.is_plain());
    let grain = Grain::new(settings);
    let (cw, ch) = settings.orientation.size(w, h);
    let (ow, oh) = if resample { crop.output_size(cw, ch) } else { (w, h) };
    let second = resample || grain.is_some();
    let mut shape = Block::<16, 2>::new();
    if second {
        let (sin, cos) = crop.angle.to_radians().sin_cos();
        let mut bits = if resample { RESAMPLE } else { 0 };
        shape.f[0] = [crop.left * cw as f32, crop.top * ch as f32, sin, cos];
        shape.f[1] = [warp.w, warp.h, warp.norm, 0.0];
        rows(&warp.back, &mut shape.f[2..5]);
        bits |= if warp.plain { PLAIN } else { 0 } | if warp.projective { PROJECTIVE } else { 0 };
        for (j, c) in warp.radial.iter().enumerate() {
            shape.f[5 + j * 2] = [c[0], c[1], c[2], c[3]];
            shape.f[6 + j * 2][0] = c[4];
        }
        if let Some(tca) = &warp.tca {
            bits |= HAS_TCA;
            for (j, c) in tca.iter().enumerate() {
                shape.f[9 + j * 2] = [c[0], c[1], c[2], c[3]];
                shape.f[10 + j * 2][0] = c[4];
            }
        }
        let scale = prepared.source.scale;
        let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        if let Some(grain) = &grain {
            bits |= HAS_GRAIN;
            shape.f[13] = [grain.amount, grain.size, grain.roughness, 0.0];
        }
        shape.f[14] = [if deep { 65535.0 } else { 255.0 }, scale, 0.0, 0.0];
        shape.f[15] = warp.orientation.inverse().axes();
        shape.i[0] = [ow, oh, bits, if warp.plain { 0 } else { warp.radial.len() as u32 }];
        // 8-bit photos are kept blue first, so red is the third channel.
        shape.i[1][0] = if deep { 0 } else { 2 };
    }

    // ---- run
    let (device, queue) = (&gpu.device, &gpu.queue);
    let format = if deep { wgpu::TextureFormat::Rgba16Uint } else { wgpu::TextureFormat::Rgba8Uint };
    let which = usize::from(deep);
    let texture = |w: u32, h: u32| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    };
    let uniform = |bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes, usage: wgpu::BufferUsages::UNIFORM });
    let developed = texture(w, h);
    let developed_view = developed.create_view(&Default::default());
    let numbers = uniform(&block.bytes());
    let table_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&tables),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let detail_view: &wgpu::TextureView = detail.as_deref().unwrap_or(&gpu.blank);
    let core_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &gpu.core[which].get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: numbers.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: table_buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&photo.src) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&photo.maps) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(detail_view) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&developed_view) },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&gpu.core[which]);
        pass.set_bind_group(0, &core_group, &[]);
        pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
    }
    let finished = if second {
        let finished = texture(ow, oh);
        let finished_view = finished.create_view(&Default::default());
        let shape_buffer = uniform(&shape.bytes());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &gpu.geometry[which].get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: shape_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&developed_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&finished_view) },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&gpu.geometry[which]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(ow.div_ceil(16), oh.div_ceil(16), 1);
        drop(pass);
        finished
    } else {
        developed
    };

    // ---- read back. A row in the buffer is padded to a multiple of 256 bytes.
    let texel = if deep { 8 } else { 4 };
    let row = ow as usize * texel;
    let padded = row.div_ceil(256) * 256;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (padded * oh as usize) as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        finished.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded as u32), rows_per_image: Some(oh) },
        },
        wgpu::Extent3d { width: ow, height: oh, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let [validation, memory] = scopes;
    Some(Sent { device, staging, memory: memory.pop(), validation: validation.pop(), size: (ow, oh), row, padded })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::imaging::curve::{Channel, PointCurve};
    use crate::imaging::grading::{Part, Zone};
    use crate::imaging::mixer::{Band, Mix};
    use crate::imaging::output::ColorSpace;
    use crate::imaging::{Crop, scene};

    /// The test set's settings: every stage alone, then several together.
    pub(crate) fn cases() -> Vec<(&'static str, Settings)> {
        let with = |values: &[(Param, f32)]| Settings::default().with(values);
        let mut cases = vec![
            ("default", Settings::default()),
            ("white balance and exposure", with(&[(Param::Temp, 35.0), (Param::Tint, -20.0), (Param::Exposure, 0.85)])),
            ("exposure down", with(&[(Param::Exposure, -1.6)])),
            ("tone", with(&[(Param::Contrast, 45.0), (Param::Highlights, -70.0), (Param::Shadows, 60.0), (Param::Whites, 30.0), (Param::Blacks, -35.0)])),
            ("presence", with(&[(Param::Texture, 55.0), (Param::Clarity, 60.0), (Param::Dehaze, 40.0), (Param::Vibrance, 45.0), (Param::Saturation, 20.0)])),
            ("haze", with(&[(Param::Dehaze, -50.0), (Param::Clarity, -40.0), (Param::Saturation, -30.0)])),
            ("parametric curve", with(&[(Param::CurveHighlights, -30.0), (Param::CurveLights, 25.0), (Param::CurveDarks, -20.0), (Param::CurveShadows, 15.0)])),
            (
                "mixer",
                with(&[
                    (Param::Mix(Mix::Hue, Band::Red), 60.0),
                    (Param::Mix(Mix::Hue, Band::Blue), -45.0),
                    (Param::Mix(Mix::Saturation, Band::Orange), 50.0),
                    (Param::Mix(Mix::Saturation, Band::Green), -60.0),
                    (Param::Mix(Mix::Luminance, Band::Blue), -55.0),
                    (Param::Mix(Mix::Luminance, Band::Yellow), 40.0),
                ]),
            ),
            (
                "grade",
                with(&[
                    (Param::Grade(Zone::Shadows, Part::Hue), 220.0),
                    (Param::Grade(Zone::Shadows, Part::Saturation), 45.0),
                    (Param::Grade(Zone::Highlights, Part::Hue), 40.0),
                    (Param::Grade(Zone::Highlights, Part::Saturation), 55.0),
                    (Param::Grade(Zone::Midtones, Part::Luminance), 20.0),
                    (Param::GradeBalance, -30.0),
                ]),
            ),
            ("calibration", with(&[(Param::CalRedHue, 60.0), (Param::CalGreenSaturation, -40.0), (Param::CalBlueHue, -50.0), (Param::CalShadowTint, 45.0)])),
            ("detail", with(&[(Param::SharpenAmount, 90.0), (Param::SharpenMasking, 30.0), (Param::NoiseLuminance, 40.0), (Param::NoiseColor, 50.0)])),
            ("lens vignetting and defringe", with(&[(Param::LensVignetting, 60.0), (Param::LensVignettingMidpoint, 30.0), (Param::DefringePurple, 12.0), (Param::DefringeGreen, 8.0)])),
            ("vignette", with(&[(Param::Vignette, -60.0), (Param::VignetteMidpoint, 35.0), (Param::VignetteRoundness, -40.0), (Param::VignetteFeather, 70.0)])),
            ("grain", with(&[(Param::GrainAmount, 55.0), (Param::GrainSize, 40.0), (Param::GrainRoughness, 70.0)])),
            ("distortion", with(&[(Param::LensDistortion, 45.0)])),
            (
                "transform",
                with(&[(Param::PerspVertical, -35.0), (Param::PerspHorizontal, 15.0), (Param::PerspRotate, 3.5), (Param::PerspScale, 92.0), (Param::PerspAspect, 15.0)]),
            ),
        ];
        let mut curve = Settings::default();
        *curve.curve.point_mut(Channel::Rgb) = PointCurve::from_points(&[(0, 10), (70, 50), (180, 205), (255, 245)]);
        *curve.curve.point_mut(Channel::Blue) = PointCurve::from_points(&[(0, 0), (128, 150), (255, 255)]);
        cases.push(("point curves", curve));
        let mut bw = with(&[(Param::Mix(Mix::Grey, Band::Red), 50.0), (Param::Mix(Mix::Grey, Band::Blue), -70.0), (Param::Contrast, 20.0)]);
        bw.bw = true;
        cases.push(("black & white mix", bw));
        for (name, style, amount) in [
            ("vignette, colour priority", VignetteStyle::ColorPriority, -55.0),
            ("vignette, highlight priority", VignetteStyle::HighlightPriority, -70.0),
            ("vignette, lightening", VignetteStyle::HighlightPriority, 50.0),
        ] {
            let mut s = with(&[(Param::Vignette, amount), (Param::VignetteRoundness, 50.0), (Param::VignetteHighlights, 60.0)]);
            s.effects.style = style;
            cases.push((name, s));
        }
        for profile in ["vivid", "faded-film", "bw-red", "teal-amber"] {
            let mut s = with(&[(Param::ProfileAmount, 130.0)]);
            s.profile = profile;
            cases.push((profile, s));
        }
        let mut cropped = with(&[(Param::Vignette, -40.0), (Param::GrainAmount, 30.0)]);
        cropped.crop = Crop { left: 0.12, top: 0.2, right: 0.9, bottom: 0.83, angle: -4.5 };
        cases.push(("crop, straighten, vignette and grain", cropped));
        let mut reflected = cropped;
        let orientation = super::super::orientation::Orientation::Transverse;
        reflected.orientation = orientation;
        reflected.crop = orientation.crop(cropped.crop);
        cases.push(("rotated and reflected crop with vignette and grain", reflected));
        let mut everything = crate::export::tests::busy_settings().with(&[
            (Param::LensDistortion, -20.0),
            (Param::PerspVertical, 18.0),
            (Param::GrainAmount, 25.0),
            (Param::Grade(Zone::Global, Part::Hue), 30.0),
            (Param::Grade(Zone::Global, Part::Saturation), 20.0),
            (Param::Mix(Mix::Saturation, Band::Blue), 30.0),
            (Param::CalBlueSaturation, 25.0),
        ]);
        everything.profile = "landscape";
        everything.crop = Crop { left: 0.05, top: 0.08, right: 0.97, bottom: 0.95, angle: 2.0 };
        everything.effects.style = VignetteStyle::HighlightPriority;
        cases.push(("everything", everything));
        let mut retouch = with(&[(Param::Exposure, 0.35), (Param::Texture, 25.0)]);
        retouch.retouches = crate::imaging::retouch::Retouches::from_json(&serde_json::json!([
            { "kind": "clone", "points": [[0.48, 0.44], [0.60, 0.51]], "source": [0.21, 0.29], "radius": 0.045, "opacity": 0.84 },
            { "kind": "red-eye", "points": [[0.62, 0.43]], "radius": 0.05 }
        ]));
        cases.push(("retouch with texture", retouch));
        cases
    }

    /// The test set's photos: three of the sample scenes as 8-bit photos, and one as a RAW
    /// would be (linear light, some of it past white).
    pub(crate) fn photos() -> Vec<(&'static str, Prepared, (f32, f32))> {
        let mut photos: Vec<_> = [(0, "scene 0"), (2, "scene 2"), (5, "scene 5")]
            .into_iter()
            .map(|(i, name)| (name, Prepared::new(Arc::new(scene::sample(i).render(600, 400))), crate::imaging::DEFAULT_WHITE))
            .collect();
        let flat = scene::sample(1).render(640, 420);
        let linear: Vec<f32> = flat.rgb.iter().map(|&v| srgb_to_linear(v as f32 / 255.0) * 1.7).collect();
        let raw = SourceImage::from_linear(640, 420, linear, (4800.0, 9.0)).at_scale(0.4);
        photos.push(("raw-like", Prepared::new(Arc::new(raw)), (4800.0, 9.0)));
        photos.push(("wide", wide_photo(600, 400), (5200.0, 4.0)));
        photos
    }

    /// Linear Display P3 to linear sRGB.
    pub(crate) const P3_TO_SRGB: [[f32; 3]; 3] = [[1.2249, -0.2247, 0.0], [-0.0420, 1.0419, 0.0], [-0.0197, -0.0786, 1.0979]];

    /// A photo of colours sRGB cannot hold, as a RAW from a camera that sees them would be:
    /// one of the sample scenes with its colours pushed out to the edge of Display P3 and
    /// past it, so its linear pixels have channels below 0, and bright enough that some are
    /// above 1.
    pub(crate) fn wide_photo(w: u32, h: u32) -> Prepared {
        let flat = scene::sample(3).render(w, h);
        let mut linear = Vec::with_capacity(flat.rgb.len());
        for (i, p) in flat.rgb.chunks_exact(3).enumerate() {
            let light = [p[0], p[1], p[2]].map(|v| srgb_to_linear(v as f32 / 255.0));
            // The scene's own colour, as Display P3 would have it, then further from grey: more
            // across the frame, so the photo runs from colours sRGB holds to ones P3 doesn't.
            let across = (i as u32 % w) as f32 / w as f32;
            let grey = crate::imaging::luma(light);
            let p3 = light.map(|c| (grey + (c - grey) * (1.0 + 5.0 * across)) * 1.5);
            linear.extend([0, 1, 2].map(|r| P3_TO_SRGB[r][0] * p3[0] + P3_TO_SRGB[r][1] * p3[1] + P3_TO_SRGB[r][2] * p3[2]));
        }
        Prepared::new(Arc::new(SourceImage::from_linear(w, h, linear, (5200.0, 4.0)).at_scale(0.5)))
    }

    #[test]
    fn creative_lut_keeps_a_33_point_gradient_smooth_at_16_bits() {
        use crate::imaging::creative_lut::tests::{COMBINED, ONE_D, cube};
        use crate::imaging::profile::{CreativeProfile, LutSpace};
        use crate::imaging::{DEFAULT_WHITE, SourceImage};

        const WIDTH: u32 = 1600;
        let linear = (0..WIDTH).flat_map(|x| {
            let x = 0.15 + 0.69 * x as f32 / (WIDTH - 1) as f32;
            [x, 0.87 * x + 0.05, 0.79 * x + 0.08].map(super::super::space::decode)
        }).collect();
        let prepared = Prepared::new(Arc::new(SourceImage::from_wide(WIDTH, 1, linear)));
        let default = Settings::default();
        let original = super::super::develop::develop16(&prepared, &default, DEFAULT_WHITE);
        let on_gpu = available();
        for (source, space, ramp) in [
            (cube(33), LutSpace::Srgb, true),
            (ONE_D.into(), LutSpace::LinearSrgb, false),
            (COMBINED.into(), LutSpace::Rec709, false),
        ] {
            let profile = CreativeProfile::from_cube(&source, "Gradient", space).unwrap();
            profile.register();
            let mut settings = default;
            settings.profile = profile.id();
            let cpu = super::super::develop::develop16(&prepared, &settings, DEFAULT_WHITE);
            assert_ne!(cpu.rgb, original.rgb);
            let check_smooth = |rgb: &[u16]| {
                let red: Vec<_> = rgb.iter().step_by(3).copied().collect();
                let jumps: Vec<_> = red.windows(2).map(|p| i32::from(p[1]) - i32::from(p[0])).collect();
                assert!(jumps.iter().all(|jump| (0..257).contains(jump)), "a red step degraded to an 8-bit band");
                assert!(jumps.iter().filter(|&&jump| jump > 0).count() > 1200, "expected distinct high-bit levels");
            };
            if ramp {
                check_smooth(&cpu.rgb);
            }
            if on_gpu {
                let gpu = develop16(&prepared, &settings, DEFAULT_WHITE).expect("GPU accepted the creative LUT");
                if ramp {
                    check_smooth(&gpu.rgb);
                }
                let error = cpu.rgb.iter().zip(&gpu.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(error <= 3, "CPU and GPU differ by {error} levels for {space:?}");
            } else {
                eprintln!("No GPU available to compare the LUT gradient");
            }
            settings.set(Param::ProfileAmount, 0.0);
            assert_eq!(super::super::develop::develop16(&prepared, &settings, DEFAULT_WHITE).rgb, original.rgb);
        }
    }

    #[test]
    fn point_colour_matches_on_gpu() {
        use crate::imaging::point_colour::{PointColours, Swatch};
        let prepared = Prepared::new(Arc::new(scene::sample(0).render(240, 160)));
        let mut red = Swatch::sampled([0.75, 0.20, 0.25]).unwrap();
        let mut blue = Swatch::sampled([0.4, 0.65, 0.85]).unwrap();
        red.shift = [0.7, -0.35, 0.3];
        blue.shift = [-0.6, 0.3, -0.25];
        blue.variance = -0.45;
        let mut settings = Settings::default();
        settings.point_colours = PointColours::of([red, blue]);
        let white = crate::imaging::DEFAULT_WHITE;
        if !available() {
            eprintln!("No GPU available for Point Colour");
            return;
        }
        let gpu = develop(&prepared, &settings, white).expect("the GPU accepted Point Colour");
        let cpu = super::super::develop::develop(&prepared, &settings, white);
        let gap = gpu.bgra.iter().zip(&cpu.bgra).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(gap <= 1, "GPU and CPU Point Colour differ by {gap} levels");
    }

    /// The backlog's check: on the test set, the GPU's output is within 1/255 of the CPU's
    /// in every channel of every pixel, at 8 bits and at 16. And L29's: the same for every
    /// colour space the pixels may be written in, on photos inside sRGB and on one outside it.
    #[test]
    fn the_gpu_matches_the_cpu_on_the_test_set() {
        if !available() {
            eprintln!("no GPU here: nothing compared");
            return;
        }
        let targets = [Target::SRGB, Target::of(ColorSpace::DisplayP3), Target::of(ColorSpace::AdobeRgb), Target::proofing()];
        assert!(targets[1..].iter().all(|target| !target.is_srgb()), "the wide spaces have profiles here");
        let (mut worst, mut compared, mut differing) = (0u32, 0u64, 0u64);
        for (photo, prepared, white) in photos() {
            if photo == "wide" {
                // The photo the wide spaces are for: a good part of it is outside sRGB, and some past white.
                let light = prepared.source.linear.as_ref().unwrap();
                let pixels = light.len() / 3;
                let outside = light.chunks_exact(3).filter(|p| p.iter().any(|&c| c < -0.01)).count();
                let past = light.chunks_exact(3).filter(|p| p.iter().any(|&c| c > 1.0)).count();
                assert!(outside * 4 > pixels && past * 50 > pixels, "{outside} of {pixels} pixels outside sRGB, {past} past white");
            }
            for (case, settings) in cases() {
                for target in &targets {
                    let name = target.name();
                    let cpu = crate::imaging::develop_to(&prepared, &settings, white, crate::imaging::Show::Photo, target);
                    let gpu = develop_to(&prepared, &settings, white, target).unwrap_or_else(|| panic!("{photo}, {case}, {name}: the GPU declined"));
                    assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height), "{photo}, {case}, {name}");
                    let (mut far, mut off) = (0u32, 0u64);
                    for (a, b) in cpu.bgra.iter().zip(&gpu.bgra) {
                        let d = a.abs_diff(*b) as u32;
                        far = far.max(d);
                        off += u64::from(d > 0);
                    }
                    compared += cpu.bgra.len() as u64;
                    differing += off;
                    worst = worst.max(far);
                    assert!(far <= 1, "{photo}, {case}, {name}: a channel is {far} levels out ({off} of {} differ)", cpu.bgra.len());
                    // A level apart is rounding, and rounding is rare: a wrong constant would
                    // put a great many values a level out without putting any two out.
                    assert!(off * 500 < cpu.bgra.len() as u64, "{photo}, {case}, {name}: {off} of {} values differ", cpu.bgra.len());
                    // The histogram is counted from the same pixels.
                    let total: u32 = gpu.histogram.r.iter().sum();
                    assert_eq!(total, gpu.width * gpu.height);

                    let cpu = crate::imaging::develop16_to(&prepared, &settings, white, target);
                    let gpu = develop16_to(&prepared, &settings, white, target).unwrap_or_else(|| panic!("{photo}, {case}, {name}: the GPU declined at 16 bits"));
                    assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height), "{photo}, {case}, {name}");
                    let far = cpu.rgb.iter().zip(&gpu.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
                    // 1/255 of full scale is 257 of 65535.
                    assert!(far <= 257, "{photo}, {case}, {name}: at 16 bits a channel is {far} of 65535 out");
                }
            }
        }
        println!("{compared} channel values compared at 8 bits; {differing} differ, by at most {worst} level");
    }

    /// The edge of the photo, where a turn or a transform leaves empty space beside it, at the
    /// size photos are edited at. A pixel there once came out the edge's colour here and empty
    /// on the CPU (the "transform" case on scene 0, 70 levels apart): the two round where a
    /// pixel comes from differently, and the photo ended at a line. It ends in a fall now
    /// (`geometry::cover`), which they agree along.
    #[test]
    fn the_gpu_matches_the_cpu_along_the_edge_of_the_photo() {
        if !available() {
            eprintln!("no GPU here: nothing compared");
            return;
        }
        let white = crate::imaging::DEFAULT_WHITE;
        let compare = |photo: &Prepared, case: &str, settings: &Settings| {
            let cpu = crate::imaging::develop(photo, settings, white);
            let gpu = develop(photo, settings, white).unwrap_or_else(|| panic!("{case}: the GPU declined"));
            assert_eq!((gpu.width, gpu.height), (cpu.width, cpu.height), "{case}");
            // The empty space is in the picture, so its edge is.
            let empty = cpu.bgra.chunks_exact(4).filter(|p| p[..3] == [0, 0, 0]).count();
            assert!(empty > 1000, "{case}: {empty} empty pixels");
            let far = cpu.bgra.iter().zip(&gpu.bgra).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            assert!(far <= 1, "{case}: a channel is {far} levels out");
        };
        let scene = Prepared::new(Arc::new(scene::sample(0).render(1800, 1200)));
        let mut turned = Settings::default();
        turned.crop = Crop { angle: 6.0, ..Crop::default() };
        let transform = cases().into_iter().find(|(name, _)| *name == "transform").expect("the test set has a transform").1;
        compare(&scene, "transform", &transform);
        compare(&scene, "turned", &turned);
        // And with red and blue read from places of their own: a chromatic aberration fix.
        let fringed = Prepared::new(Arc::new(crate::imaging::lens::tests::fringed(900, 600, 1.0016, 0.9990)));
        turned.lens.remove_ca = true;
        assert!(fringed.warp(&turned).tca.is_some(), "the photo has fringes to close");
        compare(&fringed, "turned, fringes closed", &turned);
    }

    /// Masks are not done on the GPU: a photo with any is left to the CPU, at 8 bits and 16.
    #[test]
    fn a_masked_photo_is_left_to_the_cpu() {
        use crate::imaging::masks::{MaskSet, tests::three};
        let prepared = Prepared::new(Arc::new(scene::sample(0).render(300, 200)));
        let mut masked = Settings::default().with(&[(Param::Exposure, 0.3)]);
        masked.masks = MaskSet::of(three());
        assert!(develop(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_none());
        assert!(develop16(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_none());
        // Also when its masks are all switched off: the CPU's fast path takes those.
        let mut off = three();
        for mask in &mut off.masks {
            mask.on = false;
        }
        masked.masks = MaskSet::of(off);
        assert!(develop(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_none());
        // Masks made of found things and ranges are masks like any other.
        masked.masks = MaskSet::of(crate::imaging::develop::tests::found_and_ranges([40, 90, 210]));
        assert!(develop(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_none());
        assert!(develop16(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_none());
        // The same photo without masks is developed here, where there is a GPU.
        masked.masks = MaskSet::NONE;
        assert_eq!(develop(&prepared, &masked, crate::imaging::DEFAULT_WHITE).is_some(), available());
    }
}
