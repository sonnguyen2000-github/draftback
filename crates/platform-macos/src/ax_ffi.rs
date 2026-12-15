//! Minimal CoreFoundation, CoreGraphics, and ApplicationServices Accessibility FFI.

use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};

pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type AXUIElementRef = *const c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type Boolean = u8;
pub type AXError = i32;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: i32 = 3;
const K_CF_NUMBER_FLOAT64_TYPE: i32 = 6;
const K_AX_ERROR_SUCCESS: AXError = 0;
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
const K_CG_NULL_WINDOW_ID: u32 = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> CFStringRef;
    fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: u32,
    ) -> Boolean;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFArrayGetCount(the_array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: CFTypeRef, idx: CFIndex) -> CFTypeRef;
    fn CFDictionaryGetTypeID() -> CFTypeID;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetTypeID() -> CFTypeID;
    fn CFNumberGetValue(number: CFTypeRef, the_type: i32, value_ptr: *mut c_void) -> Boolean;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;

    fn AXIsProcessTrusted() -> Boolean;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> AXError;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: CFStringRef,
        settable: *mut Boolean,
    ) -> AXError;
    fn AXUIElementGetTypeID() -> CFTypeID;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> Boolean;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFTypeRef;
}

/// Owned `+1` retained CoreFoundation object released on drop.
/// Never wrap static globals such as `kCFBooleanTrue` or `kCFBooleanFalse`.
pub struct CfType(NonNull<c_void>);

impl CfType {
    /// Wraps an already-retained (`+1`) CoreFoundation reference.
    ///
    /// # Safety
    /// `ptr` must be null or a valid `+1` retained CoreFoundation object.
    unsafe fn from_retained(ptr: CFTypeRef) -> Option<Self> {
        NonNull::new(ptr as *mut c_void).map(Self)
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0.as_ptr() as CFTypeRef
    }
}

impl Drop for CfType {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.as_ptr());
        }
    }
}

/// Owned CoreFoundation string helper.
pub struct CfString(CfType);

impl CfString {
    pub fn from_str(s: &str) -> Option<Self> {
        let len = CFIndex::try_from(s.len()).ok()?;
        let ptr = unsafe {
            CFStringCreateWithBytes(
                ptr::null(),
                s.as_ptr(),
                len,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        unsafe { CfType::from_retained(ptr) }.map(Self)
    }

    fn as_ptr(&self) -> CFStringRef {
        self.0.as_ptr()
    }

    /// Converts a borrowed `CFTypeRef` to a Rust `String` if its type ID is `CFString`.
    pub fn to_rust_string(cf: CFTypeRef) -> Option<String> {
        if cf.is_null() {
            return None;
        }
        unsafe {
            if CFGetTypeID(cf) != CFStringGetTypeID() {
                return None;
            }
            let len = CFStringGetLength(cf);
            if len == 0 {
                return Some(String::new());
            }
            let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8);
            if max_size < 0 {
                return None;
            }
            let buf_size = (max_size as usize).checked_add(1)?;
            let mut buf = vec![0u8; buf_size];
            let ok = CFStringGetCString(
                cf,
                buf.as_mut_ptr() as *mut c_char,
                buf_size as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
            );
            if ok == 0 {
                return None;
            }
            let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8(buf[..nul_pos].to_vec()).ok()
        }
    }
}

/// Owned `AXUIElementRef` wrapper.
pub struct AxElement(CfType);

impl AxElement {
    pub fn from_pid(pid: i32) -> Option<Self> {
        let ptr = unsafe { AXUIElementCreateApplication(pid) };
        unsafe { CfType::from_retained(ptr) }.map(Self)
    }

    pub fn system_wide() -> Option<Self> {
        let ptr = unsafe { AXUIElementCreateSystemWide() };
        unsafe { CfType::from_retained(ptr) }.map(Self)
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid: i32 = 0;
        let err = unsafe { AXUIElementGetPid(self.0.as_ptr(), &mut pid) };
        if err == K_AX_ERROR_SUCCESS && pid > 0 {
            Some(pid)
        } else {
            None
        }
    }

    pub fn copy_attribute(&self, attr: &str) -> Result<CfType, AXError> {
        let attr_cf = CfString::from_str(attr).ok_or(-1)?;
        let mut out: CFTypeRef = ptr::null();
        let err = unsafe { AXUIElementCopyAttributeValue(self.0.as_ptr(), attr_cf.as_ptr(), &mut out) };
        if err != K_AX_ERROR_SUCCESS {
            return Err(err);
        }
        unsafe { CfType::from_retained(out) }.ok_or(-1)
    }

    pub fn copy_string_attribute(&self, attr: &str) -> Option<String> {
        let value = self.copy_attribute(attr).ok()?;
        CfString::to_rust_string(value.as_ptr())
    }

    pub fn copy_element_attribute(&self, attr: &str) -> Option<AxElement> {
        let value = self.copy_attribute(attr).ok()?;
        let is_ax_el = unsafe { CFGetTypeID(value.as_ptr()) == AXUIElementGetTypeID() };
        if is_ax_el {
            Some(AxElement(value))
        } else {
            None
        }
    }

    pub fn set_bool_attribute(&self, attr: &str, value: bool) -> Result<(), AXError> {
        let attr_cf = CfString::from_str(attr).ok_or(-1)?;
        let bool_ref = unsafe {
            if value {
                kCFBooleanTrue
            } else {
                kCFBooleanFalse
            }
        };
        let err = unsafe { AXUIElementSetAttributeValue(self.0.as_ptr(), attr_cf.as_ptr(), bool_ref) };
        if err == K_AX_ERROR_SUCCESS {
            Ok(())
        } else {
            Err(err)
        }
    }

    pub fn is_attribute_settable(&self, attr: &str) -> bool {
        let Some(attr_cf) = CfString::from_str(attr) else {
            return false;
        };
        let mut settable: Boolean = 0;
        let err = unsafe {
            AXUIElementIsAttributeSettable(self.0.as_ptr(), attr_cf.as_ptr(), &mut settable)
        };
        err == K_AX_ERROR_SUCCESS && settable != 0
    }
}

pub fn ax_is_process_trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

pub fn ax_is_process_trusted_with_prompt() -> bool {
    unsafe {
        let key = kAXTrustedCheckOptionPrompt;
        let val = kCFBooleanTrue;
        let dict = CFDictionaryCreate(
            ptr::null(),
            &key as *const CFStringRef,
            &val as *const CFTypeRef,
            1,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );
        let Some(dict_owned) = CfType::from_retained(dict) else {
            return AXIsProcessTrusted() != 0;
        };
        AXIsProcessTrustedWithOptions(dict_owned.as_ptr()) != 0
    }
}

pub fn cg_preflight_listen_event_access() -> bool {
    unsafe { CGPreflightListenEventAccess() != 0 }
}

fn cf_number_to_i32(cf: CFTypeRef) -> Option<i32> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) != CFNumberGetTypeID() {
            return None;
        }
        let mut out: i32 = 0;
        if CFNumberGetValue(cf, K_CF_NUMBER_SINT32_TYPE, &mut out as *mut i32 as *mut c_void) != 0 {
            Some(out)
        } else {
            None
        }
    }
}

fn cf_number_to_f64(cf: CFTypeRef) -> Option<f64> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) != CFNumberGetTypeID() {
            return None;
        }
        let mut out: f64 = 0.0;
        if CFNumberGetValue(
            cf,
            K_CF_NUMBER_FLOAT64_TYPE,
            &mut out as *mut f64 as *mut c_void,
        ) != 0
        {
            Some(out)
        } else {
            None
        }
    }
}

/// Returns the PID of the frontmost on-screen normal window (layer 0) via CoreGraphics.
pub fn frontmost_pid_from_window_list() -> Option<i32> {
    let options = K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS;
    let raw_list = unsafe { CGWindowListCopyWindowInfo(options, K_CG_NULL_WINDOW_ID) };
    let list = unsafe { CfType::from_retained(raw_list) }?;

    let layer_key = CfString::from_str("kCGWindowLayer")?;
    let pid_key = CfString::from_str("kCGWindowOwnerPID")?;
    let alpha_key = CfString::from_str("kCGWindowAlpha")?;

    let count = unsafe { CFArrayGetCount(list.as_ptr()) };
    for idx in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(list.as_ptr(), idx) };
        if dict.is_null() || unsafe { CFGetTypeID(dict) != CFDictionaryGetTypeID() } {
            continue;
        }

        let layer = unsafe { CFDictionaryGetValue(dict, layer_key.as_ptr()) };
        if cf_number_to_i32(layer) != Some(0) {
            continue;
        }

        let alpha = unsafe { CFDictionaryGetValue(dict, alpha_key.as_ptr()) };
        if cf_number_to_f64(alpha).is_some_and(|a| a <= 0.0) {
            continue;
        }

        let pid_val = unsafe { CFDictionaryGetValue(dict, pid_key.as_ptr()) };
        if let Some(pid) = cf_number_to_i32(pid_val)
            && pid > 0
        {
            return Some(pid);
        }
    }

    None
}
