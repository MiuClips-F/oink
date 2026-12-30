//! Native Dock drag interaction for creating Oink Dock Groups.
//!
//! The Dock is a separate AppKit process, so this module observes its mouse
//! gesture through a global monitor and uses the Dock accessibility hierarchy
//! only at the beginning and end of a drag.  The monitor is deliberately small
//! at its public seam: startup installs it and shutdown removes it.  Permission
//! failures simply leave the feature disabled.

use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_char, c_void},
    path::{Component, Path},
    ptr::NonNull,
    rc::Rc,
};

use block2::RcBlock;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSRunningApplication};
use objc2_foundation::NSString;

const UTF8_ENCODING: u32 = 0x0800_0100;
const MIN_DRAG_DISTANCE_PT: f64 = 8.0;
const AX_SUCCESS: i32 = 0;
const MAX_PATH_BYTES: usize = 4096;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, timeout: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: *const c_void, value_type: u32, output: *mut c_void) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(value: *const c_void) -> usize;
    fn CFRetain(value: *const c_void) -> *const c_void;
    fn CFRelease(value: *const c_void);
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithCString(allocator: *const c_void, string: *const c_char, encoding: u32) -> *const c_void;
    fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, buffer_size: isize, encoding: u32) -> bool;
    fn CFURLGetTypeID() -> usize;
    fn CFURLGetFileSystemRepresentation(
        url: *const c_void,
        resolve_against_base: u8,
        buffer: *mut u8,
        max_buf_len: isize,
    ) -> u8;
}

/// A small RAII owner for values returned by CoreFoundation Copy/Create calls.
struct Owned(*const c_void);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: every Owned value comes from a successful Copy/Create call.
        unsafe { CFRelease(self.0) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Frame {
    fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.x <= self.x + self.width && point.y >= self.y && point.y <= self.y + self.height
    }
}

#[derive(Clone, Debug)]
struct DockItem {
    frame: Frame,
    path: String,
    is_folder: bool,
}

#[derive(Clone, Debug)]
struct DragStart {
    point: Point,
    path: String,
}

#[derive(Default)]
struct DragState {
    start: Option<DragStart>,
}

thread_local! {
    static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

fn cf_attribute(element: *const c_void, name: &str) -> Option<Owned> {
    let name = CString::new(name).ok()?;
    // SAFETY: the temporary CFString remains alive until the AX copy returns.
    let key = unsafe { CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8_ENCODING) };
    if key.is_null() {
        return None;
    }
    let key = Owned(key);
    let mut value = std::ptr::null();
    // SAFETY: AX owns `element`; `value` is a valid out parameter for the call.
    let status = unsafe { AXUIElementCopyAttributeValue(element, key.0, &mut value) };
    (status == AX_SUCCESS && !value.is_null()).then_some(Owned(value))
}

fn cf_string(value: *const c_void) -> Option<String> {
    // SAFETY: callers pass a live CoreFoundation value.
    if unsafe { CFGetTypeID(value) } != unsafe { CFStringGetTypeID() } {
        return None;
    }
    let mut buffer = [0_i8; 512];
    // SAFETY: the buffer is valid for the bounded conversion.
    let ok = unsafe { CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8_ENCODING) };
    if !ok {
        return None;
    }
    // SAFETY: CFStringGetCString writes a NUL-terminated UTF-8 string on success.
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn cf_url_path(value: *const c_void) -> Option<String> {
    // SAFETY: callers pass a live CoreFoundation value.
    if unsafe { CFGetTypeID(value) } != unsafe { CFURLGetTypeID() } {
        return None;
    }
    let mut buffer = [0_u8; MAX_PATH_BYTES];
    // SAFETY: the buffer is writable and large enough for the bounded path read.
    let ok = unsafe { CFURLGetFileSystemRepresentation(value, 1, buffer.as_mut_ptr(), buffer.len() as isize) } != 0;
    if !ok {
        return None;
    }
    // SAFETY: CFURLGetFileSystemRepresentation writes a NUL-terminated path.
    unsafe { CStr::from_ptr(buffer.as_ptr().cast()) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn cf_array_values(value: *const c_void) -> Option<Vec<Owned>> {
    // SAFETY: callers pass a live CoreFoundation value.
    if unsafe { CFGetTypeID(value) } != unsafe { CFArrayGetTypeID() } {
        return None;
    }
    // Keep the AX query bounded.  Dock lists are small, and a malformed AX tree
    // must not make the event monitor walk an unbounded collection.
    let count = unsafe { CFArrayGetCount(value) }.clamp(0, 128);
    Some(
        (0..count)
            .filter_map(|index| {
                let value = unsafe { CFArrayGetValueAtIndex(value, index) };
                (!value.is_null()).then(|| {
                    // AX children are borrowed from the returned CFArray. Retain
                    // each child because the array itself is released before the
                    // caller walks the vector.
                    let retained = unsafe { CFRetain(value) };
                    Owned(retained)
                })
            })
            .collect(),
    )
}

fn ax_frame(element: *const c_void) -> Option<Frame> {
    let position = cf_attribute(element, "AXPosition")?;
    let size = cf_attribute(element, "AXSize")?;
    // AXValue type 1 is CGPoint and type 2 is CGSize.
    if unsafe { CFGetTypeID(position.0) } != unsafe { AXValueGetTypeID() }
        || unsafe { CFGetTypeID(size.0) } != unsafe { AXValueGetTypeID() }
    {
        return None;
    }
    #[repr(C)]
    #[derive(Default)]
    struct Geometry {
        x: f64,
        y: f64,
    }
    let mut point = Geometry::default();
    let mut dimensions = Geometry::default();
    // SAFETY: AXValueGetValue writes the requested geometry type into our
    // matching C-layout buffers.
    let point_ok = unsafe { AXValueGetValue(position.0, 1, (&mut point as *mut Geometry).cast()) } != 0;
    let size_ok = unsafe { AXValueGetValue(size.0, 2, (&mut dimensions as *mut Geometry).cast()) } != 0;
    (point_ok
        && size_ok
        && point.x.is_finite()
        && point.y.is_finite()
        && dimensions.x.is_finite()
        && dimensions.y.is_finite()
        && dimensions.x > 0.0
        && dimensions.y > 0.0)
        .then_some(Frame {
            x: point.x,
            y: point.y,
            width: dimensions.x,
            height: dimensions.y,
        })
}

fn walk_dock_items(element: *const c_void, items: &mut Vec<DockItem>, depth: usize) {
    if depth > 4 || items.len() >= 128 {
        return;
    }
    let Some(role) = cf_attribute(element, "AXRole").and_then(|value| cf_string(value.0)) else {
        return;
    };
    if role == "AXDockItem"
        && let Some(frame) = ax_frame(element)
        && let Some(path) = cf_attribute(element, "AXURL").and_then(|value| cf_url_path(value.0))
        && (filter_app_path(&path).is_some() || crate::status_dock::is_supported_dock_folder(Path::new(&path)))
    {
        let is_folder = filter_app_path(&path).is_none();
        items.push(DockItem { frame, path, is_folder });
        return;
    }
    let Some(children) = cf_attribute(element, "AXChildren").and_then(|value| cf_array_values(value.0)) else {
        return;
    };
    for child in children {
        walk_dock_items(child.0, items, depth + 1);
    }
}

fn dock_items() -> Option<Vec<DockItem>> {
    let applications =
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str("com.apple.dock"));
    let pid = applications.firstObject()?.processIdentifier();
    // SAFETY: AXUIElementCreateApplication returns a retained AX object.
    let app = unsafe { AXUIElementCreateApplication(pid) };
    if app.is_null() {
        return None;
    }
    let app = Owned(app);
    // Keep AX calls short so an unresponsive Dock cannot stall event delivery.
    unsafe { AXUIElementSetMessagingTimeout(app.0, 0.025) };
    let children = cf_attribute(app.0, "AXChildren").and_then(|value| cf_array_values(value.0))?;
    let mut items = Vec::new();
    for child in children {
        walk_dock_items(child.0, &mut items, 0);
    }
    Some(items)
}

fn item_at(point: Point) -> Option<String> {
    dock_items()?
        .into_iter()
        .find(|item| item.frame.contains(point))
        .map(|item| item.path)
}

fn current_point() -> Point {
    let point = NSEvent::mouseLocation();
    Point { x: point.x, y: point.y }
}

fn moved_enough(start: Point, end: Point) -> bool {
    (end.x - start.x).hypot(end.y - start.y) >= MIN_DRAG_DISTANCE_PT
}

fn allowed_root(path: &Path) -> bool {
    if path.starts_with("/Applications") || path.starts_with("/System/Applications") {
        return true;
    }
    std::env::var_os("HOME").is_some_and(|home| path.starts_with(Path::new(&home).join("Applications")))
}

fn filter_app_path(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute()
        || path.extension().and_then(|extension| extension.to_str()) != Some("app")
        || !allowed_root(path)
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return None;
    }
    Some(path.to_string_lossy().into_owned())
}

fn group_name(source: &str, target: &str) -> String {
    let name = |path: &str| {
        Path::new(path)
            .file_stem()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .unwrap_or("App")
            .to_owned()
    };
    format!("{} - {}", name(source), name(target))
}

fn same_drag_path(left: &str, right: &str) -> bool {
    Path::new(left)
        .canonicalize()
        .unwrap_or_else(|_| Path::new(left).to_owned())
        == Path::new(right)
            .canonicalize()
            .unwrap_or_else(|_| Path::new(right).to_owned())
}

fn finish_drag(state: &mut DragState, point: Point) {
    let Some(start) = state.start.take() else {
        return;
    };
    if !moved_enough(start.point, point) {
        return;
    }
    if filter_app_path(&start.path).is_none() {
        return;
    }
    let Some(target) = dock_items().and_then(|items| items.into_iter().find(|item| item.frame.contains(point))) else {
        return;
    };
    if same_drag_path(&target.path, &start.path) {
        return;
    }
    if target.is_folder {
        let folder = Path::new(&target.path).to_owned();
        let app = filter_app_path(&start.path);
        std::thread::spawn(move || {
            let Some(app) = app else {
                return;
            };
            match crate::status_dock::dock_folder_add_app(&folder, &app) {
                Ok(()) => {
                    if let Err(error) = crate::status_dock::apply_folder_display(&folder) {
                        tracing::debug!(%error, "Dock drag did not refresh folder display");
                    }
                }
                Err(error) => tracing::debug!(%error, "Dock drag did not add app to folder"),
            }
        });
        return;
    }
    let name = group_name(&start.path, &target.path);
    std::thread::spawn(move || {
        if let Err(error) = crate::status_dock::dock_group_create(name, vec![start.path, target.path]) {
            tracing::debug!(%error, "Dock drag did not create a group");
        }
    });
}

/// Install the Dock drag monitor when accessibility is available.
pub(crate) fn install() {
    // AX queries are the source of truth for Dock item paths.  Do not prompt or
    // otherwise mutate TCC state from startup, and stay silently disabled when
    // the user has not granted Accessibility access.
    // SAFETY: AXIsProcessTrusted has no arguments and does not request access.
    if unsafe { AXIsProcessTrusted() } == 0 {
        return;
    }
    MONITOR.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let state = Rc::new(RefCell::new(DragState::default()));
        let callback_state = state.clone();
        let mask = NSEventMask::LeftMouseDown | NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp;
        let callback = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit supplies a live event for the duration of callback.
            let event = unsafe { event.as_ref() };
            let point = current_point();
            match event.r#type() {
                NSEventType::LeftMouseDown => {
                    callback_state.borrow_mut().start = item_at(point).map(|path| DragStart { point, path });
                }
                NSEventType::LeftMouseUp => finish_drag(&mut callback_state.borrow_mut(), point),
                _ => {}
            }
        });
        *slot.borrow_mut() = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &callback);
    });
}

/// Remove the monitor before Tauri tears down its AppKit event loop.
pub(crate) fn closed() {
    MONITOR.with(|slot| {
        if let Some(monitor) = slot.borrow_mut().take() {
            // SAFETY: this token was registered on the current AppKit thread.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_threshold_rejects_click_jitter_and_accepts_a_real_drag() {
        assert!(!moved_enough(Point { x: 1.0, y: 1.0 }, Point { x: 1.0 + 7.9, y: 1.0 }));
        assert!(moved_enough(Point { x: 1.0, y: 1.0 }, Point { x: 1.0 + 8.0, y: 1.0 }));
    }

    #[test]
    fn app_path_filter_requires_an_absolute_supported_bundle_path() {
        assert_eq!(
            filter_app_path("/Applications/Notes.app"),
            Some("/Applications/Notes.app".to_owned())
        );
        assert_eq!(filter_app_path("Applications/Notes.app"), None);
        assert_eq!(filter_app_path("/Applications/Notes"), None);
        assert_eq!(filter_app_path("/Applications/../Notes.app"), None);
        assert_eq!(filter_app_path("/tmp/Notes.app"), None);
    }

    #[test]
    fn drag_path_comparison_canonicalizes_aliases_when_available() {
        assert!(same_drag_path("/Applications/Notes.app", "/Applications/Notes.app"));
        assert!(!same_drag_path("/Applications/Notes.app", "/Applications/Calendar.app"));
    }
}
