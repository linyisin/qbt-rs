// Modified by qbt-rs (https://github.com/linyisin/qbt-rs), 2027-01-02: links and text can be dropped
// too (see ../linux/x11/dnd.rs); the effect is one that the source allows.
// Licensed under Apache-2.0 like the rest of winit; this notice satisfies section 4(b).

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::{w, IUnknown, GUID, HRESULT};
use windows_sys::Win32::Foundation::{DV_E_FORMATETC, HWND, POINTL, S_OK};
use windows_sys::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{
    ReleaseStgMedium, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};

use tracing::debug;

use crate::platform_impl::platform::definitions::{
    IDataObjectVtbl, IDropTarget, IDropTargetVtbl, IUnknownVtbl,
};
use crate::platform_impl::platform::WindowId;

use crate::event::Event;
use crate::window::WindowId as RootWindowId;

#[repr(C)]
pub struct FileDropHandlerData {
    pub interface: IDropTarget,
    refcount: AtomicUsize,
    window: HWND,
    send_event: Box<dyn Fn(Event<()>)>,
    cursor_effect: u32,
    hovered_is_valid: bool, /* If the currently hovered item is not valid there must not be any
                             * `HoveredFileCancelled` emitted */
}

pub struct FileDropHandler {
    pub data: *mut FileDropHandlerData,
}

#[allow(non_snake_case)]
impl FileDropHandler {
    pub fn new(window: HWND, send_event: Box<dyn Fn(Event<()>)>) -> FileDropHandler {
        let data = Box::new(FileDropHandlerData {
            interface: IDropTarget { lpVtbl: &DROP_TARGET_VTBL as *const IDropTargetVtbl },
            refcount: AtomicUsize::new(1),
            window,
            send_event,
            cursor_effect: DROPEFFECT_NONE,
            hovered_is_valid: false,
        });
        FileDropHandler { data: Box::into_raw(data) }
    }

    // Implement IUnknown
    pub unsafe extern "system" fn QueryInterface(
        _this: *mut IUnknown,
        _riid: *const GUID,
        _ppvObject: *mut *mut c_void,
    ) -> HRESULT {
        // This function doesn't appear to be required for an `IDropTarget`.
        // An implementation would be nice however.
        unimplemented!();
    }

    pub unsafe extern "system" fn AddRef(this: *mut IUnknown) -> u32 {
        let drop_handler_data = unsafe { Self::from_interface(this) };
        let count = drop_handler_data.refcount.fetch_add(1, Ordering::Release) + 1;
        count as u32
    }

    pub unsafe extern "system" fn Release(this: *mut IUnknown) -> u32 {
        let drop_handler = unsafe { Self::from_interface(this) };
        let count = drop_handler.refcount.fetch_sub(1, Ordering::Release) - 1;
        if count == 0 {
            // Destroy the underlying data
            drop(unsafe { Box::from_raw(drop_handler as *mut FileDropHandlerData) });
        }
        count as u32
    }

    pub unsafe extern "system" fn DragEnter(
        this: *mut IDropTarget,
        pDataObj: *const IDataObject,
        _grfKeyState: u32,
        _pt: *const POINTL,
        pdwEffect: *mut u32,
    ) -> HRESULT {
        use crate::event::WindowEvent::HoveredFile;
        let drop_handler = unsafe { Self::from_interface(this) };
        let hover = |filename| {
            drop_handler.send_event(Event::WindowEvent {
                window_id: RootWindowId(WindowId(drop_handler.window)),
                event: HoveredFile(filename),
            });
        };
        let valid = unsafe {
            Self::iterate_filenames(pDataObj, hover).is_some() || Self::text(pDataObj, hover)
        };
        drop_handler.hovered_is_valid = valid;
        // The source says what it allows; some only allow links to be linked.
        let allowed = unsafe { *pdwEffect };
        drop_handler.cursor_effect = match valid {
            true if allowed & DROPEFFECT_COPY == 0 => allowed & DROPEFFECT_LINK,
            true => DROPEFFECT_COPY,
            false => DROPEFFECT_NONE,
        };
        unsafe {
            *pdwEffect = drop_handler.cursor_effect;
        }

        S_OK
    }

    pub unsafe extern "system" fn DragOver(
        this: *mut IDropTarget,
        _grfKeyState: u32,
        _pt: *const POINTL,
        pdwEffect: *mut u32,
    ) -> HRESULT {
        let drop_handler = unsafe { Self::from_interface(this) };
        unsafe {
            *pdwEffect = drop_handler.cursor_effect;
        }

        S_OK
    }

    pub unsafe extern "system" fn DragLeave(this: *mut IDropTarget) -> HRESULT {
        use crate::event::WindowEvent::HoveredFileCancelled;
        let drop_handler = unsafe { Self::from_interface(this) };
        if drop_handler.hovered_is_valid {
            drop_handler.send_event(Event::WindowEvent {
                window_id: RootWindowId(WindowId(drop_handler.window)),
                event: HoveredFileCancelled,
            });
        }

        S_OK
    }

    pub unsafe extern "system" fn Drop(
        this: *mut IDropTarget,
        pDataObj: *const IDataObject,
        _grfKeyState: u32,
        _pt: *const POINTL,
        pdwEffect: *mut u32,
    ) -> HRESULT {
        use crate::event::WindowEvent::DroppedFile;
        let drop_handler = unsafe { Self::from_interface(this) };
        let dropped = |filename| {
            drop_handler.send_event(Event::WindowEvent {
                window_id: RootWindowId(WindowId(drop_handler.window)),
                event: DroppedFile(filename),
            });
        };
        if let Some(hdrop) = unsafe { Self::iterate_filenames(pDataObj, dropped) } {
            unsafe { DragFinish(hdrop) };
        } else {
            unsafe { Self::text(pDataObj, dropped) };
        }
        // Without this, a source that allows moving may remove the text.
        unsafe {
            *pdwEffect = drop_handler.cursor_effect;
        }

        S_OK
    }

    unsafe fn from_interface<'a, InterfaceT>(this: *mut InterfaceT) -> &'a mut FileDropHandlerData {
        unsafe { &mut *(this as *mut _) }
    }

    /// The link or the text that is dragged, as one item. Whether there was any.
    unsafe fn text(data_obj: *const IDataObject, callback: impl Fn(PathBuf)) -> bool {
        let link = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) } as u16;
        let text = [link, CF_UNICODETEXT]
            .into_iter()
            .filter(|format| *format != 0)
            .find_map(|format| unsafe { Self::text_as(data_obj, format) });
        let found = text.is_some();
        if let Some(text) = text {
            callback(text.into());
        }
        found
    }

    /// The data in a format that is UTF-16 text ending with a null character.
    unsafe fn text_as(data_obj: *const IDataObject, format: u16) -> Option<String> {
        let format = FORMATETC {
            cfFormat: format,
            ptd: ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut medium = unsafe { std::mem::zeroed() };
        let get_data_fn = unsafe { (*(*data_obj).cast::<IDataObjectVtbl>()).GetData };
        if unsafe { get_data_fn(data_obj as *mut _, &format, &mut medium) } < 0 {
            return None;
        }
        let global = unsafe { medium.u.hGlobal };
        let start = unsafe { GlobalLock(global) }.cast::<u16>();
        let text = (!start.is_null()).then(|| {
            let length = unsafe { GlobalSize(global) } / 2;
            let units = unsafe { std::slice::from_raw_parts(start, length) };
            let end = units.iter().position(|unit| *unit == 0).unwrap_or(length);
            let text = String::from_utf16_lossy(&units[..end]);
            unsafe { GlobalUnlock(global) };
            text
        });
        unsafe { ReleaseStgMedium(&mut medium) };
        text.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty())
    }

    unsafe fn iterate_filenames<F>(data_obj: *const IDataObject, callback: F) -> Option<HDROP>
    where
        F: Fn(PathBuf),
    {
        let drop_format = FORMATETC {
            cfFormat: CF_HDROP,
            ptd: ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };

        let mut medium = unsafe { std::mem::zeroed() };
        let get_data_fn = unsafe { (*(*data_obj).cast::<IDataObjectVtbl>()).GetData };
        let get_data_result = unsafe { get_data_fn(data_obj as *mut _, &drop_format, &mut medium) };
        if get_data_result >= 0 {
            let hdrop = unsafe { medium.u.hGlobal as HDROP };

            // The second parameter (0xFFFFFFFF) instructs the function to return the item count
            let item_count = unsafe { DragQueryFileW(hdrop, 0xffffffff, ptr::null_mut(), 0) };

            for i in 0..item_count {
                // Get the length of the path string NOT including the terminating null character.
                // Previously, this was using a fixed size array of MAX_PATH length, but the
                // Windows API allows longer paths under certain circumstances.
                let character_count =
                    unsafe { DragQueryFileW(hdrop, i, ptr::null_mut(), 0) as usize };
                let str_len = character_count + 1;

                // Fill path_buf with the null-terminated file name
                let mut path_buf = Vec::with_capacity(str_len);
                unsafe {
                    DragQueryFileW(hdrop, i, path_buf.as_mut_ptr(), str_len as u32);
                    path_buf.set_len(str_len);
                }

                callback(OsString::from_wide(&path_buf[0..character_count]).into());
            }

            Some(hdrop)
        } else if get_data_result == DV_E_FORMATETC {
            // If the dropped item is not a file this error will occur.
            // In this case it is OK to return without taking further action.
            debug!("Error occurred while processing dropped/hovered item: item is not a file.");
            None
        } else {
            debug!("Unexpected error occurred while processing dropped/hovered item.");
            None
        }
    }
}

impl FileDropHandlerData {
    fn send_event(&self, event: Event<()>) {
        (self.send_event)(event);
    }
}

impl Drop for FileDropHandler {
    fn drop(&mut self) {
        unsafe {
            FileDropHandler::Release(self.data as *mut IUnknown);
        }
    }
}

static DROP_TARGET_VTBL: IDropTargetVtbl = IDropTargetVtbl {
    parent: IUnknownVtbl {
        QueryInterface: FileDropHandler::QueryInterface,
        AddRef: FileDropHandler::AddRef,
        Release: FileDropHandler::Release,
    },
    DragEnter: FileDropHandler::DragEnter,
    DragOver: FileDropHandler::DragOver,
    DragLeave: FileDropHandler::DragLeave,
    Drop: FileDropHandler::Drop,
};

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};
    use windows_sys::Win32::System::Ole::{OleGetClipboard, OleInitialize, DROPEFFECT_MOVE};

    use super::*;
    use crate::event::WindowEvent;

    /// The clipboard hands out the same kind of object as a drag does.
    unsafe fn with_text(text: &str) -> *const IDataObject {
        unsafe {
            assert!(OleInitialize(ptr::null_mut()) >= 0);
            let opened = (0..50).any(|_| {
                OpenClipboard(0) != 0 || {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    false
                }
            });
            assert!(opened);
            EmptyClipboard();
            let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let global = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
            let start = GlobalLock(global).cast::<u16>();
            ptr::copy_nonoverlapping(units.as_ptr(), start, units.len());
            GlobalUnlock(global);
            assert_ne!(SetClipboardData(CF_UNICODETEXT as u32, global as _), 0);
            CloseClipboard();
            let mut data: *mut IDataObject = ptr::null_mut();
            assert!(OleGetClipboard((&mut data as *mut *mut IDataObject).cast()) >= 0);
            data
        }
    }

    #[test]
    fn text_can_be_dropped_and_is_copied() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        let handler = FileDropHandler::new(
            0,
            Box::new(move |event| {
                if let Event::WindowEvent { event, .. } = event {
                    seen.borrow_mut().push(event);
                }
            }),
        );
        let text = PathBuf::from("magnet:?xt=urn:btih:ab&dn=a%20b");
        unsafe {
            let data = with_text(" magnet:?xt=urn:btih:ab&dn=a%20b\r\n");
            let this = handler.data.cast::<IDropTarget>();
            let mut effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            FileDropHandler::DragEnter(this, data, 0, ptr::null(), &mut effect);
            assert_eq!(effect, DROPEFFECT_COPY);
            effect = DROPEFFECT_COPY | DROPEFFECT_MOVE;
            FileDropHandler::Drop(this, data, 0, ptr::null(), &mut effect);
            assert_eq!(effect, DROPEFFECT_COPY, "never a move");
            effect = DROPEFFECT_LINK;
            FileDropHandler::DragEnter(this, data, 0, ptr::null(), &mut effect);
            assert_eq!(effect, DROPEFFECT_LINK);
        }
        let hovered = WindowEvent::HoveredFile(text.clone());
        assert_eq!(*events.borrow(), [hovered.clone(), WindowEvent::DroppedFile(text), hovered]);
    }
}
