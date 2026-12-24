/// The namespaces Laika reads or writes, by prefix.
pub const NAMESPACES: &[(&str, &str)] = &[
    ("xmp", "http://ns.adobe.com/xap/1.0/"),
    ("xmpRights", "http://ns.adobe.com/xap/1.0/rights/"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("lr", "http://ns.adobe.com/lightroom/1.0/"),
    ("crs", "http://ns.adobe.com/camera-raw-settings/1.0/"),
    ("photoshop", "http://ns.adobe.com/photoshop/1.0/"),
    ("Iptc4xmpCore", "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"),
    ("exif", "http://ns.adobe.com/exif/1.0/"),
    ("exifEX", "http://cipa.jp/exif/1.0/"),
    ("aux", "http://ns.adobe.com/exif/1.0/aux/"),
    ("tiff", "http://ns.adobe.com/tiff/1.0/"),
    // Keep the existing wire namespace so earlier sidecars and embedded edits still work.
    ("silverprint", "https://silverprint.dev/ns/1.0/"),
];

/// Laika fields with no Camera Raw equivalent. Their paths are part of the XMP format.
pub mod laika {
    pub const ORIENTATION: &str = "silverprint:Orientation";
    pub const PROFILE: &str = "silverprint:Profile";
    pub const PROFILE_AMOUNT: &str = "silverprint:ProfileAmount";
    pub const LENS_MAKER: &str = "silverprint:LensMaker";
    pub const LENS_MODEL: &str = "silverprint:LensModel";
    pub const UPRIGHT: &str = "silverprint:Upright";
    pub const UPRIGHT_GUIDES: &str = "silverprint:UprightGuides";
}
