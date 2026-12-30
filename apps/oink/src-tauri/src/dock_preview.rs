//! Read-only Dock metadata seam for the macOS hover preview.
//!
//! The public surface deliberately stays small.  The pure role classifier is used by
//! tests and callers that already have metadata.  The Tauri command is a read-only
//! adapter over Accessibility and Core Graphics and reports capability failures as
//! an explicit `unsupported` snapshot instead of changing any system state.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DockPreviewStatus {
    Supported,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DockTargetKind {
    App,
    Group,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockItemMetadata {
    pub index: usize,
    pub title: Option<String>,
    pub role: Option<String>,
    pub subrole: Option<String>,
    pub identifier: Option<String>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockHoverTarget {
    pub kind: DockTargetKind,
    pub item: DockItemMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockPreviewSnapshot {
    pub status: DockPreviewStatus,
    pub items: Vec<DockItemMetadata>,
    pub hover: Option<DockHoverTarget>,
    pub reason: Option<String>,
}

impl DockPreviewSnapshot {
    fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            status: DockPreviewStatus::Unsupported,
            items: Vec::new(),
            hover: None,
            reason: Some(reason.into()),
        }
    }
}

/// Classify one already-read AX item without touching the desktop.
///
/// Dock implementations have used a few different role/subrole combinations over
/// time.  Group-like roles are checked first so a group never becomes an app merely
/// because it exposes a button-like subrole.
pub fn classify_target(role: Option<&str>, subrole: Option<&str>, title: Option<&str>) -> Option<DockTargetKind> {
    let role = role.unwrap_or_default();
    let subrole = subrole.unwrap_or_default();
    let role_lower = role.to_ascii_lowercase();
    let subrole_lower = subrole.to_ascii_lowercase();

    if role_lower == "axgroup" || role_lower == "axlist" || role_lower == "axmenu" || subrole_lower.contains("group") {
        return Some(DockTargetKind::Group);
    }

    let app_role = matches!(
        role_lower.as_str(),
        "axapplication" | "axdockitem" | "axbutton" | "axmenuitem"
    );
    (app_role && title.is_some_and(|value| !value.trim().is_empty())).then_some(DockTargetKind::App)
}

/// Select the item under the pointer from metadata supplied by an adapter.
///
/// Coordinates are in the same global display space as the item rectangles.  The
/// function is intentionally pure so callers can exercise hover selection without
/// Accessibility permissions or a running Dock.
pub fn select_hover_target<'a>(
    items: &'a [(DockItemMetadata, DockTargetKind)],
    index: usize,
) -> Option<DockHoverTarget> {
    items.get(index).map(|(item, kind)| DockHoverTarget {
        kind: *kind,
        item: item.clone(),
    })
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use core::ffi::c_void;
    use std::{ffi::CStr, ptr};

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type AXUIElementRef = *const c_void;
    type AXError = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: u32 = 3;
    const K_AX_ERROR_SUCCESS: AXError = 0;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 16;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> AXError;
        fn AXUIElementCopyElementAtPosition(
            application: AXUIElementRef,
            x: f32,
            y: f32,
            element: *mut AXUIElementRef,
        ) -> AXError;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CFTypeRef);
        fn CFStringCreateWithCString(allocator: CFTypeRef, value: *const i8, encoding: u32) -> CFStringRef;
        fn CFStringGetCString(value: CFStringRef, buffer: *mut i8, buffer_size: isize, encoding: u32) -> bool;
        fn CFArrayGetCount(array: CFArrayRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFArrayRef, index: isize) -> CFTypeRef;
        fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberGetValue(number: CFTypeRef, number_type: u32, value: *mut c_void) -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, relative_to_window: u32) -> CFArrayRef;
        fn CGEventCreate(source: CFTypeRef) -> CFTypeRef;
        fn CGEventGetLocation(event: CFTypeRef) -> CGPoint;
    }

    struct OwnedCf(CFTypeRef);

    impl Drop for OwnedCf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: values wrapped here are retained Core Foundation values
                // returned by Copy/Create functions.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(value: &str) -> Option<OwnedCf> {
        let value = std::ffi::CString::new(value).ok()?;
        // SAFETY: CString supplies a stable NUL-terminated UTF-8 buffer for the call.
        let value = unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
        (!value.is_null()).then_some(OwnedCf(value))
    }

    fn read_cf_string(value: CFTypeRef) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let mut buffer = vec![0_i8; 4096];
        // SAFETY: buffer is writable and large enough for the bounded metadata field.
        let ok = unsafe {
            CFStringGetCString(
                value,
                buffer.as_mut_ptr(),
                buffer.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if !ok {
            return None;
        }
        // SAFETY: CFStringGetCString writes a NUL-terminated string on success.
        unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_str()
            .ok()
            .map(str::to_owned)
    }

    fn read_attribute_string_owned(element: AXUIElementRef, name: &str) -> Option<String> {
        let attribute = cf_string(name)?;
        let mut value = ptr::null();
        // SAFETY: AX owns the element and writes one retained CF value into `value`.
        let error = unsafe { AXUIElementCopyAttributeValue(element, attribute.0, &mut value) };
        if error != K_AX_ERROR_SUCCESS || value.is_null() {
            return None;
        }
        let result = read_cf_string(value);
        // SAFETY: CopyAttributeValue returned a retained value that belongs to us.
        unsafe { CFRelease(value) };
        result
    }

    fn find_dock_pid() -> Result<i32, String> {
        // CGWindowList is the capability probe.  A null/empty result is reported to
        // the caller as unsupported so a missing Screen Recording/WindowServer path
        // never turns into a guessed target.
        // SAFETY: Core Graphics returns a retained array or null.
        let windows = unsafe {
            CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                0,
            )
        };
        if windows.is_null() {
            return Err("unsupported: CGWindowList unavailable".to_owned());
        }
        let _windows = OwnedCf(windows);
        // SAFETY: `windows` is a valid CFArray returned by Core Graphics.
        let count = unsafe { CFArrayGetCount(windows) };
        if count <= 0 {
            return Err("unsupported: CGWindowList returned no metadata".to_owned());
        }
        let owner_key =
            cf_string("kCGWindowOwnerName").ok_or_else(|| "unsupported: Core Foundation unavailable".to_owned())?;
        let pid_key =
            cf_string("kCGWindowOwnerPID").ok_or_else(|| "unsupported: Core Foundation unavailable".to_owned())?;
        for index in 0..count {
            // SAFETY: index is within the array count returned above.
            let dictionary = unsafe { CFArrayGetValueAtIndex(windows, index) } as CFDictionaryRef;
            if dictionary.is_null() {
                continue;
            }
            // SAFETY: dictionary and keys are valid CF objects for this array.
            let owner = unsafe { CFDictionaryGetValue(dictionary, owner_key.0) };
            if read_cf_string(owner).as_deref() != Some("Dock") {
                continue;
            }
            let pid_value = unsafe { CFDictionaryGetValue(dictionary, pid_key.0) };
            let mut pid = 0_i32;
            // SAFETY: Core Graphics stores kCGWindowOwnerPID as a CFNumber.
            if unsafe { CFNumberGetValue(pid_value, K_CF_NUMBER_SINT32_TYPE, (&mut pid as *mut i32).cast()) } && pid > 0
            {
                return Ok(pid);
            }
        }
        Err("unsupported: Dock window metadata unavailable".to_owned())
    }

    fn current_mouse_location() -> Result<CGPoint, String> {
        // SAFETY: a null event source asks WindowServer for the current cursor event.
        let event = unsafe { CGEventCreate(ptr::null()) };
        if event.is_null() {
            return Err("unsupported: current mouse location unavailable".to_owned());
        }
        let _event = OwnedCf(event);
        // SAFETY: event is a valid CGEvent returned above.
        Ok(unsafe { CGEventGetLocation(event) })
    }

    fn item_metadata(element: AXUIElementRef, index: usize, pid: i32) -> DockItemMetadata {
        DockItemMetadata {
            index,
            title: read_attribute_string_owned(element, "AXTitle"),
            role: read_attribute_string_owned(element, "AXRole"),
            subrole: read_attribute_string_owned(element, "AXSubrole"),
            identifier: read_attribute_string_owned(element, "AXIdentifier"),
            pid: u32::try_from(pid).ok(),
        }
    }

    fn children(root: AXUIElementRef, pid: i32) -> Vec<(DockItemMetadata, DockTargetKind)> {
        let Some(attribute) = cf_string("AXChildren") else {
            return Vec::new();
        };
        let mut value = ptr::null();
        // SAFETY: AX writes a retained CFArray into `value` on success.
        let error = unsafe { AXUIElementCopyAttributeValue(root, attribute.0, &mut value) };
        if error != K_AX_ERROR_SUCCESS || value.is_null() {
            return Vec::new();
        }
        let array = OwnedCf(value);
        // SAFETY: value is the CFArray returned by AX.
        let count = unsafe { CFArrayGetCount(array.0) };
        let mut result = Vec::new();
        for index in 0..count {
            // SAFETY: index is within the AX children array.
            let element = unsafe { CFArrayGetValueAtIndex(array.0, index) } as AXUIElementRef;
            if element.is_null() {
                continue;
            }
            let metadata = item_metadata(element, result.len(), pid);
            let Some(kind) = classify_target(
                metadata.role.as_deref(),
                metadata.subrole.as_deref(),
                metadata.title.as_deref(),
            ) else {
                continue;
            };
            result.push((metadata, kind));
        }
        result
    }

    fn hit_target(root: AXUIElementRef, pid: i32, point: CGPoint) -> Option<DockHoverTarget> {
        let mut element = ptr::null();
        // SAFETY: AX writes a retained element pointer on success.
        let error = unsafe { AXUIElementCopyElementAtPosition(root, point.x as f32, point.y as f32, &mut element) };
        if error != K_AX_ERROR_SUCCESS || element.is_null() {
            return None;
        }
        let _element = OwnedCf(element);
        let metadata = item_metadata(element, 0, pid);
        let kind = classify_target(
            metadata.role.as_deref(),
            metadata.subrole.as_deref(),
            metadata.title.as_deref(),
        )?;
        Some(DockHoverTarget { kind, item: metadata })
    }

    pub(super) fn snapshot() -> DockPreviewSnapshot {
        let pid = match find_dock_pid() {
            Ok(pid) => pid,
            Err(reason) => return DockPreviewSnapshot::unsupported(reason),
        };
        let point = match current_mouse_location() {
            Ok(point) => point,
            Err(reason) => return DockPreviewSnapshot::unsupported(reason),
        };
        // SAFETY: AX returns a retained application element or null.
        let root = unsafe { AXUIElementCreateApplication(pid) };
        if root.is_null() {
            return DockPreviewSnapshot::unsupported("unsupported: Dock Accessibility element unavailable");
        }
        let _root = OwnedCf(root);
        let item_pairs = children(root, pid);
        if item_pairs.is_empty() {
            return DockPreviewSnapshot::unsupported("unsupported: Dock AX items unavailable");
        }
        let items = item_pairs.iter().map(|(item, _)| item.clone()).collect();
        DockPreviewSnapshot {
            status: DockPreviewStatus::Supported,
            items,
            hover: hit_target(root, pid, point),
            reason: None,
        }
    }
}

/// Read Dock metadata and resolve the item below the current pointer.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn dock_hover_target() -> Result<DockPreviewSnapshot, String> {
    Ok(macos::snapshot())
}

#[cfg(not(target_os = "macos"))]
pub fn dock_hover_target() -> Result<DockPreviewSnapshot, String> {
    Ok(DockPreviewSnapshot::unsupported(
        "unsupported: Dock AX/CG metadata is only available on macOS",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(role: Option<&str>, subrole: Option<&str>, title: Option<&str>) -> DockItemMetadata {
        DockItemMetadata {
            index: 2,
            title: title.map(str::to_owned),
            role: role.map(str::to_owned),
            subrole: subrole.map(str::to_owned),
            identifier: None,
            pid: Some(42),
        }
    }

    #[test]
    fn classifies_group_roles_before_button_roles() {
        assert_eq!(
            classify_target(Some("AXGroup"), Some("AXButton"), Some("Apps")),
            Some(DockTargetKind::Group)
        );
        assert_eq!(
            classify_target(Some("AXList"), None, Some("Recent")),
            Some(DockTargetKind::Group)
        );
    }

    #[test]
    fn classifies_titled_app_roles() {
        assert_eq!(
            classify_target(Some("AXApplication"), None, Some("Safari")),
            Some(DockTargetKind::App)
        );
        assert_eq!(
            classify_target(Some("AXDockItem"), None, Some("Terminal")),
            Some(DockTargetKind::App)
        );
        assert_eq!(classify_target(Some("AXButton"), None, None), None);
    }

    #[test]
    fn select_hover_target_clones_metadata_at_index() {
        let metadata = item(Some("AXDockItem"), None, Some("Terminal"));
        let selected = select_hover_target(&[(metadata.clone(), DockTargetKind::App)], 0).unwrap();
        assert_eq!(selected.kind, DockTargetKind::App);
        assert_eq!(selected.item, metadata);
        assert!(select_hover_target(&[(metadata, DockTargetKind::App)], 1).is_none());
    }

    #[test]
    fn non_macos_command_reports_explicit_unsupported() {
        #[cfg(not(target_os = "macos"))]
        {
            let snapshot = dock_hover_target().unwrap();
            assert_eq!(snapshot.status, DockPreviewStatus::Unsupported);
            assert!(snapshot.reason.unwrap().contains("unsupported"));
        }
    }
}
