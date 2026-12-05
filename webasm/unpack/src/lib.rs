//! The page's module is published packed with brotli, which takes it from 21 MB to under 5,
//! and browsers have no brotli a page can call. This is one: a module of its own, small
//! enough to fetch first, with no JavaScript to it but three calls. (Whoever serves the page
//! packs files on the way too, with gzip, which leaves half as much again.)
//!
//! The page asks for [`room`] for the packed bytes, copies them in, calls [`unpack`], and
//! reads the module out from [`unpacked`].

use std::io::Read;
use std::sync::Mutex;

/// What was last unpacked: the page copies it out of this module's memory.
static UNPACKED: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Room for `len` bytes, for the page to copy the packed module into.
#[unsafe(no_mangle)]
pub extern "C" fn room(len: usize) -> *mut u8 {
    let mut bytes = Vec::<u8>::with_capacity(len);
    let at = bytes.as_mut_ptr();
    std::mem::forget(bytes);
    at
}

/// Unpack the `len` bytes at `packed` (room that [`room`] gave, which this takes back).
/// `expect` is how many bytes they should come to. The number they did come to, or 0 if
/// they are not brotli's.
///
/// # Safety
///
/// `packed` must be what [`room`] returned for `len`, with all `len` bytes written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unpack(packed: *mut u8, len: usize, expect: usize) -> usize {
    // SAFETY: the page's side of the bargain above.
    let packed = unsafe { Vec::from_raw_parts(packed, len, len) };
    let mut out = Vec::with_capacity(expect);
    let read = brotli_decompressor::Decompressor::new(&packed[..], 1 << 16).read_to_end(&mut out);
    let mut unpacked = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    *unpacked = if read.is_ok() { out } else { Vec::new() };
    unpacked.len()
}

/// Where the unpacked bytes are, until the next [`unpack`].
#[unsafe(no_mangle)]
pub extern "C" fn unpacked() -> *const u8 {
    UNPACKED.lock().unwrap_or_else(|e| e.into_inner()).as_ptr()
}
