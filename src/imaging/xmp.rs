//! XMP packets through Apple's `CGImageMetadata` (ImageIO's XMP toolkit).
//!
//! An [`Xmp`] is a mutable XMP tree. Parsing a sidecar and serializing it again keeps every
//! property Laika doesn't know about (other apps' namespaces, structures, sequences), so
//! only the fields set here change. [`read_embedded`] reads what ImageIO exposes as XMP for a
//! file (its XMP packet plus EXIF, TIFF and IPTC mapped into XMP), and [`embed`] rewrites a
//! file's metadata in place without re-encoding its pixels.

use std::ffi::c_void;
use std::path::Path;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::{CFURL, CFURLRef};

type MetadataRef = *const c_void;
type TagRef = *const c_void;
type SourceRef = *const c_void;
type DestinationRef = *const c_void;

const TYPE_STRING: i32 = 1;
const TYPE_ARRAY_UNORDERED: i32 = 2;
const TYPE_ARRAY_ORDERED: i32 = 3;
const TYPE_ALTERNATE_TEXT: i32 = 5;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageMetadataCreateMutable() -> MetadataRef;
    fn CGImageMetadataCreateMutableCopy(metadata: MetadataRef) -> MetadataRef;
    fn CGImageMetadataCreateFromXMPData(data: CFDataRef) -> MetadataRef;
    fn CGImageMetadataCreateXMPData(metadata: MetadataRef, options: CFDictionaryRef) -> CFDataRef;
    fn CGImageMetadataRegisterNamespaceForPrefix(
        metadata: MetadataRef,
        xmlns: CFStringRef,
        prefix: CFStringRef,
        err: *mut CFTypeRef,
    ) -> bool;
    fn CGImageMetadataCopyTagWithPath(metadata: MetadataRef, parent: TagRef, path: CFStringRef) -> TagRef;
    fn CGImageMetadataCopyStringValueWithPath(metadata: MetadataRef, parent: TagRef, path: CFStringRef)
    -> CFStringRef;
    fn CGImageMetadataSetTagWithPath(metadata: MetadataRef, parent: TagRef, path: CFStringRef, tag: TagRef) -> bool;
    fn CGImageMetadataSetValueWithPath(
        metadata: MetadataRef,
        parent: TagRef,
        path: CFStringRef,
        value: CFTypeRef,
    ) -> bool;
    fn CGImageMetadataRemoveTagWithPath(metadata: MetadataRef, parent: TagRef, path: CFStringRef) -> bool;
    fn CGImageMetadataTagCreate(
        xmlns: CFStringRef,
        prefix: CFStringRef,
        name: CFStringRef,
        kind: i32,
        value: CFTypeRef,
    ) -> TagRef;
    fn CGImageMetadataTagCopyValue(tag: TagRef) -> CFTypeRef;
    fn CGImageMetadataTagGetType(tag: TagRef) -> i32;

    fn CGImageSourceCreateWithURL(url: CFURLRef, options: CFDictionaryRef) -> SourceRef;
    fn CGImageSourceGetType(source: SourceRef) -> CFStringRef;
    fn CGImageSourceGetCount(source: SourceRef) -> usize;
    fn CGImageSourceGetPrimaryImageIndex(source: SourceRef) -> usize;
    fn CGImageSourceCopyMetadataAtIndex(source: SourceRef, index: usize, options: CFDictionaryRef) -> MetadataRef;
    fn CGImageDestinationCreateWithURL(
        url: CFURLRef,
        kind: CFStringRef,
        count: usize,
        options: CFDictionaryRef,
    ) -> DestinationRef;
    fn CGImageDestinationCopyImageSource(
        destination: DestinationRef,
        source: SourceRef,
        options: CFDictionaryRef,
        err: *mut CFTypeRef,
    ) -> bool;

    static kCGImageDestinationMetadata: CFStringRef;
    static kCGImageDestinationMergeMetadata: CFStringRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFNull: CFTypeRef;
    fn CFCopyDescription(cf: CFTypeRef) -> CFStringRef;
}

/// The namespaces Laika reads or writes, by prefix.
pub const NAMESPACES: &[(&str, &str)] = &[
    ("xmp", "http://ns.adobe.com/xap/1.0/"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("lr", "http://ns.adobe.com/lightroom/1.0/"),
    ("crs", "http://ns.adobe.com/camera-raw-settings/1.0/"),
    ("photoshop", "http://ns.adobe.com/photoshop/1.0/"),
    ("exif", "http://ns.adobe.com/exif/1.0/"),
    ("exifEX", "http://cipa.jp/exif/1.0/"),
    ("aux", "http://ns.adobe.com/exif/1.0/aux/"),
    ("tiff", "http://ns.adobe.com/tiff/1.0/"),
    // Keep the existing wire namespace so earlier sidecars and embedded edits still work.
    ("silverprint", "https://silverprint.dev/ns/1.0/"),
];

/// Laika fields with no Camera Raw equivalent. Their paths are part of the XMP format.
pub mod laika {
    pub const PROFILE: &str = "silverprint:Profile";
    pub const PROFILE_AMOUNT: &str = "silverprint:ProfileAmount";
    pub const LENS_MAKER: &str = "silverprint:LensMaker";
    pub const LENS_MODEL: &str = "silverprint:LensModel";
    pub const UPRIGHT: &str = "silverprint:Upright";
    pub const UPRIGHT_GUIDES: &str = "silverprint:UprightGuides";
}

fn namespace(prefix: &str) -> &'static str {
    NAMESPACES.iter().find(|(p, _)| *p == prefix).map(|(_, ns)| *ns).unwrap_or_else(|| panic!("unknown prefix {prefix}"))
}

/// A mutable XMP tree. Paths are ImageIO's ("dc:title", "xmp:Rating", "crs:Exposure2012").
pub struct Xmp {
    metadata: CFType,
    /// A set of changes for [`embed`] rather than a whole packet: removing a property records
    /// its deletion instead of dropping it from the tree.
    delta: bool,
    /// Changes for a format whose metadata ImageIO can't delete from (PNG): cleared text and
    /// lists are written empty instead.
    blank: bool,
    /// Top-level properties the parsed packet had with an empty value (`crd:LookName=""`), as
    /// (prefix, name, namespace). ImageIO drops these, so [`Xmp::serialize`] puts them back.
    empties: Vec<(String, String, String)>,
}

// SAFETY: a CGMutableImageMetadata is only used by the thread holding this value; ImageIO
// objects aren't tied to a thread.
unsafe impl Send for Xmp {}

impl Xmp {
    pub fn new() -> Self {
        // SAFETY: create rule.
        let metadata = unsafe { CFType::wrap_under_create_rule(CGImageMetadataCreateMutable() as CFTypeRef) };
        let xmp = Xmp { metadata, delta: false, blank: false, empties: Vec::new() };
        xmp.register();
        xmp
    }

    /// An empty set of changes to merge into a file with [`embed`].
    pub fn delta() -> Self {
        Xmp { delta: true, ..Self::new() }
    }

    /// Changes for a PNG: see [`Xmp::clear_text`].
    pub fn delta_blank() -> Self {
        Xmp { delta: true, blank: true, ..Self::new() }
    }

    fn from_ref(metadata: MetadataRef) -> Self {
        // SAFETY: `metadata` is a valid CGImageMetadata owned by the caller (create rule); the
        // mutable copy is ours.
        let copy = unsafe { CGImageMetadataCreateMutableCopy(metadata) };
        unsafe { CFType::wrap_under_create_rule(metadata as CFTypeRef) };
        let xmp = Xmp {
            metadata: unsafe { CFType::wrap_under_create_rule(copy as CFTypeRef) },
            delta: false,
            blank: false,
            empties: Vec::new(),
        };
        xmp.register();
        xmp
    }

    /// Parse an XMP packet (a sidecar's contents).
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let data = CFData::from_buffer(bytes);
        // SAFETY: valid data; create rule.
        let metadata = unsafe { CGImageMetadataCreateFromXMPData(data.as_concrete_TypeRef()) };
        if metadata.is_null() {
            return Err("not a valid XMP packet".into());
        }
        let mut xmp = Self::from_ref(metadata);
        xmp.empties = empty_properties(&String::from_utf8_lossy(bytes));
        Ok(xmp)
    }

    fn ptr(&self) -> MetadataRef {
        self.metadata.as_CFTypeRef()
    }

    fn register(&self) {
        for (prefix, ns) in NAMESPACES {
            // Registering a prefix that's already bound (the built-in ones, or one the parsed
            // packet declared) fails harmlessly.
            unsafe {
                CGImageMetadataRegisterNamespaceForPrefix(
                    self.ptr(),
                    CFString::new(ns).as_concrete_TypeRef(),
                    CFString::new(prefix).as_concrete_TypeRef(),
                    std::ptr::null_mut(),
                )
            };
        }
    }

    /// The packet as XML, ready to write as a sidecar.
    pub fn serialize(&self) -> Vec<u8> {
        // SAFETY: valid metadata; create rule.
        let data = unsafe { CGImageMetadataCreateXMPData(self.ptr(), std::ptr::null()) };
        if data.is_null() {
            return Vec::new();
        }
        let xml = unsafe { CFData::wrap_under_create_rule(data) }.bytes().to_vec();
        restore_empties(xml, &self.empties)
    }

    fn tag(&self, path: &str) -> Option<CFType> {
        let path = CFString::new(path);
        // SAFETY: valid metadata and path; copy rule.
        let tag = unsafe { CGImageMetadataCopyTagWithPath(self.ptr(), std::ptr::null(), path.as_concrete_TypeRef()) };
        (!tag.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(tag as CFTypeRef) })
    }

    pub fn contains(&self, path: &str) -> bool {
        self.tag(path).is_some()
    }

    /// A simple value, or the default entry of a language alternative (dc:title).
    pub fn get(&self, path: &str) -> Option<String> {
        let tag = self.tag(path)?;
        // SAFETY: valid tag.
        if unsafe { CGImageMetadataTagGetType(tag.as_CFTypeRef()) } == TYPE_ALTERNATE_TEXT {
            return self.list(path)?.into_iter().next();
        }
        let path = CFString::new(path);
        // SAFETY: valid metadata and path; copy rule.
        let s = unsafe {
            CGImageMetadataCopyStringValueWithPath(self.ptr(), std::ptr::null(), path.as_concrete_TypeRef())
        };
        (!s.is_null()).then(|| unsafe { CFString::wrap_under_create_rule(s) }.to_string())
    }

    /// The string items of an array (a bag, a sequence or a language alternative).
    pub fn list(&self, path: &str) -> Option<Vec<String>> {
        let tag = self.tag(path)?;
        // SAFETY: valid tag; copy rule.
        let value = unsafe { CGImageMetadataTagCopyValue(tag.as_CFTypeRef()) };
        if value.is_null() {
            return None;
        }
        let value = unsafe { CFType::wrap_under_create_rule(value) };
        let items = value.downcast::<CFArray>()?;
        let mut out = Vec::new();
        for item in items.get_all_values() {
            if item.is_null() {
                continue;
            }
            // SAFETY: borrowed from `items`.
            let item = unsafe { CFType::wrap_under_get_rule(item as CFTypeRef) };
            if let Some(s) = item.downcast::<CFString>() {
                out.push(s.to_string());
            } else if unsafe { CGImageMetadataTagGetType(item.as_CFTypeRef()) } == TYPE_STRING {
                let v = unsafe { CGImageMetadataTagCopyValue(item.as_CFTypeRef()) };
                if !v.is_null()
                    && let Some(s) = unsafe { CFType::wrap_under_create_rule(v) }.downcast::<CFString>()
                {
                    out.push(s.to_string());
                }
            }
        }
        Some(out)
    }

    fn set_tag(&mut self, path: &str, kind: i32, value: CFTypeRef) -> bool {
        let (prefix, name) = path.split_once(':').expect("prefixed path");
        let (ns, prefix, name) = (CFString::new(namespace(prefix)), CFString::new(prefix), CFString::new(name));
        // SAFETY: valid strings and value; create rule.
        let tag = unsafe {
            CGImageMetadataTagCreate(
                ns.as_concrete_TypeRef(),
                prefix.as_concrete_TypeRef(),
                name.as_concrete_TypeRef(),
                kind,
                value,
            )
        };
        if tag.is_null() {
            return false;
        }
        let tag = unsafe { CFType::wrap_under_create_rule(tag as CFTypeRef) };
        let path = CFString::new(path);
        unsafe { CGImageMetadataSetTagWithPath(self.ptr(), std::ptr::null(), path.as_concrete_TypeRef(), tag.as_CFTypeRef()) }
    }

    pub fn set(&mut self, path: &str, value: &str) {
        self.set_tag(path, TYPE_STRING, CFString::new(value).as_CFTypeRef());
    }

    /// An unordered array (dc:subject).
    pub fn set_bag(&mut self, path: &str, values: &[String]) {
        let items: Vec<CFString> = values.iter().map(|v| CFString::new(v)).collect();
        let array = CFArray::from_CFTypes(&items);
        self.set_tag(path, TYPE_ARRAY_UNORDERED, array.as_CFTypeRef());
    }

    /// An ordered array (the points of crs:ToneCurvePV2012).
    pub fn set_seq(&mut self, path: &str, values: &[String]) {
        let items: Vec<CFString> = values.iter().map(|v| CFString::new(v)).collect();
        let array = CFArray::from_CFTypes(&items);
        self.set_tag(path, TYPE_ARRAY_ORDERED, array.as_CFTypeRef());
    }

    /// A language alternative with only an x-default entry (dc:title, dc:description).
    pub fn set_text(&mut self, path: &str, value: &str) {
        // ImageIO only fills an alternative through its "[x-default]" path; a tag created with
        // the value directly comes out empty.
        let empty = CFArray::<CFString>::from_CFTypes(&[]);
        self.set_tag(path, TYPE_ALTERNATE_TEXT, empty.as_CFTypeRef());
        let entry = CFString::new(&format!("{path}[x-default]"));
        unsafe {
            CGImageMetadataSetValueWithPath(
                self.ptr(),
                std::ptr::null(),
                entry.as_concrete_TypeRef(),
                CFString::new(value).as_CFTypeRef(),
            )
        };
    }

    /// Clear a language alternative: removed, or set empty where removal can't be written.
    pub fn clear_text(&mut self, path: &str) {
        if self.blank { self.set_text(path, "") } else { self.remove(path) }
    }

    /// Clear a simple value: removed, or set empty where removal can't be written.
    pub fn clear_value(&mut self, path: &str) {
        if self.blank { self.set(path, "") } else { self.remove(path) }
    }

    /// Clear an array: removed, or set empty where removal can't be written.
    pub fn clear_bag(&mut self, path: &str) {
        if self.blank { self.set_bag(path, &[]) } else { self.remove(path) }
    }

    pub fn remove(&mut self, path: &str) {
        if self.delta {
            // SAFETY: kCFNull is an immortal constant. ImageIO deletes properties set to it when
            // merging metadata into a file.
            self.set_tag(path, TYPE_STRING, unsafe { kCFNull });
            return;
        }
        let path = CFString::new(path);
        unsafe { CGImageMetadataRemoveTagWithPath(self.ptr(), std::ptr::null(), path.as_concrete_TypeRef()) };
    }
}

impl Clone for Xmp {
    fn clone(&self) -> Self {
        // SAFETY: valid metadata; the mutable copy is ours (create rule).
        let copy = unsafe { CGImageMetadataCreateMutableCopy(self.ptr()) };
        Xmp {
            metadata: unsafe { CFType::wrap_under_create_rule(copy as CFTypeRef) },
            delta: self.delta,
            blank: self.blank,
            empties: self.empties.clone(),
        }
    }
}

impl Default for Xmp {
    fn default() -> Self {
        Self::new()
    }
}

/// Empty-valued properties directly on an `rdf:Description`: attributes (`p:Name=""`) and empty
/// elements (`<p:Name/>`, `<p:Name></p:Name>`) whose prefix is declared in the packet.
fn empty_properties(xml: &str) -> Vec<(String, String, String)> {
    let mut declared = std::collections::HashMap::new();
    for part in xml.split("xmlns:").skip(1) {
        if let Some((prefix, rest)) = part.split_once("=\"")
            && let Some((uri, _)) = rest.split_once('"')
        {
            declared.insert(prefix.trim().to_string(), uri.to_string());
        }
    }
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.';
    let mut found: Vec<(String, String, String)> = Vec::new();
    let mut add = |qname: &str| {
        let Some((prefix, name)) = qname.split_once(':') else { return };
        if ["rdf", "xml", "xmlns", "x"].contains(&prefix) || !name.chars().all(name_char) {
            return;
        }
        if let Some(ns) = declared.get(prefix)
            && !found.iter().any(|(p, n, _)| p == prefix && n == name)
        {
            found.push((prefix.to_string(), name.to_string(), ns.clone()));
        }
    };
    // Attributes: ` p:Name=""`.
    for (i, _) in xml.match_indices("=\"\"") {
        let start = xml[..i].rfind(|c: char| c.is_whitespace()).map_or(0, |s| s + 1);
        add(&xml[start..i]);
    }
    // Elements: `<p:Name/>` and `<p:Name></p:Name>`.
    for (i, _) in xml.match_indices('<') {
        let rest = &xml[i + 1..];
        let end = rest.find(|c: char| !(name_char(c) || c == ':')).unwrap_or(rest.len());
        let qname = &rest[..end];
        let after = rest[end..].trim_start();
        if after.starts_with("/>") || after.starts_with(&format!("></{qname}>")) {
            add(qname);
        }
    }
    found
}

/// Put back the empty properties ImageIO dropped, as attributes of the first `rdf:Description`.
fn restore_empties(xml: Vec<u8>, empties: &[(String, String, String)]) -> Vec<u8> {
    let Ok(mut text) = String::from_utf8(xml.clone()) else { return xml };
    let Some(at) = text.find("<rdf:Description").map(|i| i + "<rdf:Description".len()) else { return xml };
    let mut insert = String::new();
    for (prefix, name, ns) in empties {
        let qname = format!("{prefix}:{name}");
        if text.contains(&format!("{qname}=")) || text.contains(&format!("<{qname}")) {
            continue;
        }
        if !text.contains(&format!("xmlns:{prefix}=")) && !insert.contains(&format!("xmlns:{prefix}=")) {
            insert.push_str(&format!(" xmlns:{prefix}=\"{ns}\""));
        }
        insert.push_str(&format!(" {qname}=\"\""));
    }
    text.insert_str(at, &insert);
    text.into_bytes()
}

struct Source {
    src: CFType,
    index: usize,
}

fn open(path: &Path) -> Result<Source, String> {
    let url = CFURL::from_path(path, false).ok_or("bad path")?;
    // SAFETY: valid URL; create rule.
    let src = unsafe { CGImageSourceCreateWithURL(url.as_concrete_TypeRef(), std::ptr::null()) };
    if src.is_null() {
        return Err("unreadable file".into());
    }
    let src = unsafe { CFType::wrap_under_create_rule(src as CFTypeRef) };
    let count = unsafe { CGImageSourceGetCount(src.as_CFTypeRef()) };
    if count == 0 {
        return Err("unsupported or damaged file".into());
    }
    let primary = unsafe { CGImageSourceGetPrimaryImageIndex(src.as_CFTypeRef()) };
    Ok(Source { index: if primary < count { primary } else { 0 }, src })
}

/// Everything ImageIO exposes as XMP for a file: its XMP packet plus EXIF, TIFF and IPTC values
/// mapped into XMP.
pub fn read_embedded(path: &Path) -> Option<Xmp> {
    let source = open(path).ok()?;
    // SAFETY: valid source; create rule.
    let metadata = unsafe { CGImageSourceCopyMetadataAtIndex(source.src.as_CFTypeRef(), source.index, std::ptr::null()) };
    (!metadata.is_null()).then(|| Xmp::from_ref(metadata))
}

/// Merge `changes` (an [`Xmp::delta`]) into the file's own metadata without re-encoding its
/// pixels. Properties removed from `changes` are deleted; everything else in the file is kept.
/// JPEG is the format this is used for: ImageIO can't write DNG, and ignores deletions in PNG. The new file is written
/// beside the original and renamed over it, so a failure leaves the original untouched.
pub fn embed(path: &Path, changes: &Xmp) -> Result<(), String> {
    let source = open(path)?;
    let kind = unsafe { CGImageSourceGetType(source.src.as_CFTypeRef()) };
    if kind.is_null() {
        return Err("unsupported file type".into());
    }
    let name = path.file_name().ok_or("bad path")?.to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.laika-partial"));
    let url = CFURL::from_path(&temp, false).ok_or("bad path")?;
    // SAFETY: valid URL and type; create rule.
    let dest = unsafe { CGImageDestinationCreateWithURL(url.as_concrete_TypeRef(), kind, 1, std::ptr::null()) };
    if dest.is_null() {
        return Err("this file type can't be written".into());
    }
    let dest = unsafe { CFType::wrap_under_create_rule(dest as CFTypeRef) };
    let options = CFDictionary::from_CFType_pairs(&[
        (unsafe { CFString::wrap_under_get_rule(kCGImageDestinationMetadata) }, changes.metadata.clone()),
        (unsafe { CFString::wrap_under_get_rule(kCGImageDestinationMergeMetadata) }, CFBoolean::true_value().as_CFType()),
    ]);
    let mut err: CFTypeRef = std::ptr::null();
    // SAFETY: valid destination, source and options; `err` receives a CFError (create rule).
    let ok = unsafe {
        CGImageDestinationCopyImageSource(
            dest.as_CFTypeRef(),
            source.src.as_CFTypeRef(),
            options.as_concrete_TypeRef(),
            &mut err,
        )
    };
    drop(dest);
    if !ok {
        let why = if err.is_null() {
            "ImageIO can't update this file's metadata".to_string()
        } else {
            let e = unsafe { CFType::wrap_under_create_rule(err) };
            format!("ImageIO can't update this file's metadata ({})", describe(&e))
        };
        std::fs::remove_file(&temp).ok();
        return Err(why);
    }
    let synced = std::fs::File::open(&temp).and_then(|f| f.sync_all());
    if let Err(e) = synced {
        std::fs::remove_file(&temp).ok();
        return Err(e.to_string());
    }
    std::fs::rename(&temp, path).map_err(|e| {
        std::fs::remove_file(&temp).ok();
        e.to_string()
    })
}

fn describe(value: &CFType) -> String {
    let s = unsafe { CFCopyDescription(value.as_CFTypeRef()) };
    if s.is_null() { String::new() } else { unsafe { CFString::wrap_under_create_rule(s) }.to_string() }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A sidecar in the shape Lightroom Classic writes, with fields Laika doesn't model:
    /// a tone curve sequence, a structure, a history sequence of structures and a foreign
    /// namespace.
    pub const LIGHTROOM_SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000 1.000000, 0000/00/00-00:00:00        ">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
    xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:foo="http://example.com/foo/1.0/"
   xmp:Rating="3"
   xmp:Label="Red"
   crs:Version="15.0"
   crs:ProcessVersion="11.0"
   crs:Exposure2012="+0.50"
   crs:Sharpness="40"
   foo:Unknown="keep me"
   foo:Empty="">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Harbour at dusk</rdf:li></rdf:Alt></dc:title>
   <dc:subject><rdf:Bag><rdf:li>harbour</rdf:li><rdf:li>dusk</rdf:li></rdf:Bag></dc:subject>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>Places|harbour</rdf:li><rdf:li>dusk</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>128, 140</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
   <crs:Look><rdf:Description crs:Name="Adobe Color" crs:Amount="1"/></crs:Look>
   <xmpMM:History><rdf:Seq><rdf:li stEvt:action="saved" stEvt:softwareAgent="Adobe Photoshop Lightroom Classic"/></rdf:Seq></xmpMM:History>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    #[test]
    fn reads_lightroom_fields() {
        let xmp = Xmp::parse(LIGHTROOM_SIDECAR.as_bytes()).unwrap();
        assert_eq!(xmp.get("xmp:Rating").as_deref(), Some("3"));
        assert_eq!(xmp.get("dc:title").as_deref(), Some("Harbour at dusk"));
        assert_eq!(xmp.list("dc:subject").unwrap(), ["harbour", "dusk"]);
        assert_eq!(xmp.get("crs:Exposure2012").as_deref(), Some("+0.50"));
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let mut xmp = Xmp::parse(LIGHTROOM_SIDECAR.as_bytes()).unwrap();
        xmp.set("xmp:Rating", "5");
        xmp.set_bag("dc:subject", &["harbour".into(), "night".into()]);
        xmp.set_text("dc:description", "Long exposure");
        xmp.set("crs:Exposure2012", "+1.00");
        let text = String::from_utf8(xmp.serialize()).unwrap();
        println!("{text}");
        let back = Xmp::parse(text.as_bytes()).unwrap();
        assert_eq!(back.get("xmp:Rating").as_deref(), Some("5"));
        assert_eq!(back.list("dc:subject").unwrap(), ["harbour", "night"]);
        assert_eq!(back.get("dc:description").as_deref(), Some("Long exposure"));
        assert_eq!(back.get("dc:title").as_deref(), Some("Harbour at dusk"));
        assert_eq!(back.get("crs:Exposure2012").as_deref(), Some("+1.00"));
        // Untouched, including ones Laika has no model for.
        assert_eq!(back.get("xmp:Label").as_deref(), Some("Red"));
        assert_eq!(back.get("crs:Sharpness").as_deref(), Some("40"));
        for needle in ["foo:Unknown", "keep me", "128, 140", "Adobe Color", "Places|harbour", "softwareAgent", "foo:Empty=\"\""] {
            assert!(text.contains(needle), "lost {needle}");
        }
        // And again: a packet written by Laika keeps them too.
        let again = String::from_utf8(Xmp::parse(text.as_bytes()).unwrap().serialize()).unwrap();
        assert!(again.contains("foo:Empty=\"\"") && Xmp::parse(again.as_bytes()).is_ok());
    }

    fn pixels(path: &Path) -> Vec<u8> {
        crate::imaging::macos::decode(path, None).unwrap().rgb
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("laika-xmp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn changes() -> Xmp {
        let mut x = Xmp::delta();
        x.set("xmp:Rating", "4");
        x.set_bag("dc:subject", &["alpha".into(), "beta".into()]);
        x.set_text("dc:title", "Embedded title");
        x
    }

    /// JPEG: the XMP lands in the file, pixels are byte-identical and the rest of
    /// the file's metadata stays.
    #[test]
    fn embeds_without_touching_pixels() {
        let dir = temp_dir("embed");
        let img = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 90]));
        for ext in ["jpg"] {
            let path = dir.join(format!("test.{ext}"));
            img.save(&path).unwrap();
            let before = pixels(&path);
            let mut first = Xmp::delta();
            first.set("xmp:Label", "Green");
            embed(&path, &first).unwrap();
            embed(&path, &changes()).unwrap();
            let read = read_embedded(&path).unwrap();
            assert_eq!(read.get("xmp:Rating").as_deref(), Some("4"), "{ext}");
            assert_eq!(read.list("dc:subject").unwrap(), ["alpha", "beta"], "{ext}");
            assert_eq!(read.get("dc:title").as_deref(), Some("Embedded title"), "{ext}");
            assert_eq!(read.get("xmp:Label").as_deref(), Some("Green"), "{ext}: earlier XMP kept");
            assert_eq!(pixels(&path), before, "{ext}: pixels changed");
            let mut removal = Xmp::delta();
            removal.remove("dc:title");
            embed(&path, &removal).unwrap();
            let read = read_embedded(&path).unwrap();
            assert_eq!(read.get("dc:title"), None, "{ext}: removed");
            assert_eq!(read.get("xmp:Rating").as_deref(), Some("4"), "{ext}");
            assert!(!dir.join(format!(".test.{ext}.laika-partial")).exists());
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
