#![cfg(target_arch = "wasm32")]

pub use nsh_platform_web::*;

use nsh_engine::{App, Bundle};

/// Negative error codes returned by Canopy WASM entry points.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebRuntimeErrorCode {
    InvalidUtf8 = -2,
    InvalidBundle = -5,
}

impl From<WebRuntimeErrorCode> for f64 {
    fn from(code: WebRuntimeErrorCode) -> Self {
        f64::from(code as i32)
    }
}

fn ensure_ui_sets() {
    static INIT: std::sync::Once = std::sync::Once::new();

    INIT.call_once(|| {
        nsh_platform_web::set_ui_sets(vec![nsh_base::registry(), nsh_longbridge::registry()]);
    });
}

/// Allocates a zeroed byte buffer of exact length `len` in WASM linear memory.
#[unsafe(no_mangle)]
pub extern "C" fn canopy_alloc(len: usize) -> *mut u8 {
    let boxed = vec![0u8; len].into_boxed_slice();
    Box::into_raw(boxed) as *mut u8
}

/// Frees a byte buffer previously allocated via [`canopy_alloc`] without starting an app.
///
/// # Safety
///
/// `ptr..ptr+len` must have been allocated by [`canopy_alloc`] and not yet consumed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn canopy_dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(unsafe { take_owned(ptr, len) });
    }
}

unsafe fn take_owned(ptr: *mut u8, len: usize) -> Vec<u8> {
    let slice = std::ptr::slice_from_raw_parts_mut(ptr, len);

    unsafe { Box::from_raw(slice) }.into_vec()
}

/// Starts a JS bundle inside Canopy's embedded QuickJS-in-WASM VM.
///
/// # Safety
///
/// `source_ptr..source_ptr+source_len` and `caps_ptr..caps_ptr+caps_len` (when
/// `caps_len > 0`) must point to UTF-8 buffers allocated via [`canopy_alloc`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn canopy_start_js(
    source_ptr: *mut u8,
    source_len: usize,
    caps_ptr: *mut u8,
    caps_len: usize,
    width: f32,
    height: f32,
    dark: u32,
    pixel_ratio: f32,
) -> f64 {
    let source_bytes = unsafe { take_owned(source_ptr, source_len) };
    let caps_bytes = (caps_len > 0).then(|| unsafe { take_owned(caps_ptr, caps_len) });

    let Ok(source) = String::from_utf8(source_bytes) else {
        return WebRuntimeErrorCode::InvalidUtf8.into();
    };

    let mut bundle = Bundle::source(source);

    if let Some(caps_bytes) = caps_bytes {
        let Ok(raw_caps) = String::from_utf8(caps_bytes) else {
            return WebRuntimeErrorCode::InvalidUtf8.into();
        };

        let Ok(updated) = bundle.with_capabilities_json(Some(&raw_caps)) else {
            return WebRuntimeErrorCode::InvalidBundle.into();
        };

        bundle = updated;
    }

    ensure_ui_sets();

    nsh_platform_web::start_app(
        App::from(bundle),
        width,
        height,
        dark != 0,
        pixel_ratio,
    )
}
