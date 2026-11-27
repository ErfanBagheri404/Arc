//! OLE drop target for the island.
//!
//! `DragAcceptFiles`/`WM_DROPFILES` only tells us about a drop *after* the
//! mouse button is released, and Windows silently drops the message when the
//! window under the cursor is not the one that registered — which is what made
//! dropping a file look like nothing happened. The shell's drag loop talks to
//! `IDropTarget` instead: `DragEnter` fires while the cursor is still hanging
//! over the island (so the panel can expand onto the Shelf *before* the drop),
//! and `Drop` hands us the `CF_HDROP` list directly.

use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium,
    RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// What the shell is doing to the island right now.
pub enum DropEvent {
    /// A file list entered the island: the panel should open on the Shelf.
    Enter,
    /// The drag left without dropping.
    Leave,
    /// The drop happened; these are the pinned paths.
    Drop(Vec<String>),
}

/// Register the island as a drop target. The returned interface must stay
/// alive for as long as the window does; revoke with [`uninstall`] first.
pub fn install(hwnd: HWND, notify: impl Fn(DropEvent) + 'static) -> Option<IDropTarget> {
    // SAFETY: the window's own thread, before any other COM apartment choice
    // on it (the services that use MTA spawn their own threads).
    unsafe {
        let _ = OleInitialize(None);
    }
    let target: IDropTarget = Target {
        notify: Box::new(notify),
    }
    .into();
    match unsafe { RegisterDragDrop(hwnd, &target) } {
        Ok(()) => Some(target),
        Err(e) => {
            log::warn!("arc: RegisterDragDrop failed ({e}); drops stay dead");
            None
        }
    }
}

/// Take the window back off the shell's target list.
pub fn uninstall(hwnd: HWND) {
    // SAFETY: our own HWND, still alive at this point.
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

/// `CF_HDROP` as the shell advertises it on a `IDataObject`.
fn files_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has_files(data: &IDataObject) -> bool {
    // SAFETY: plain format probe; no data is transferred.
    unsafe { data.QueryGetData(&files_format()) }.is_ok()
}

/// Pull the file list out of the shell's data object.
fn files(data: &IDataObject) -> Vec<String> {
    // SAFETY: the medium is ours to release once read.
    let mut medium = match unsafe { data.GetData(&files_format()) } {
        Ok(m) => m,
        Err(e) => {
            log::warn!("arc: drop GetData failed ({e})");
            return Vec::new();
        }
    };
    // SAFETY: CF_HDROP+HGLOBAL is the shape we asked for; the handle is live
    // until `ReleaseStgMedium` below.
    let hdrop = HDROP(unsafe { medium.u.hGlobal.0 });
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        let n = unsafe { DragQueryFileW(hdrop, i, None) };
        let mut buf = vec![0u16; n as usize + 1];
        if unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) } > 0 {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            paths.push(String::from_utf16_lossy(&buf[..len]));
        }
    }
    // SAFETY: `GetData` gave us a medium we own; the handle is freed here, not
    // by `DragFinish` (that is the `WM_DROPFILES` lifetime).
    unsafe { ReleaseStgMedium(&mut medium) };
    paths
}

#[implement(IDropTarget)]
struct Target {
    notify: Box<dyn Fn(DropEvent)>,
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let accepts = data.as_ref().is_some_and(has_files);
        // SAFETY: the shell passes a live out-param for this call.
        unsafe {
            *effect = if accepts {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        if accepts {
            (self.notify)(DropEvent::Enter);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: the shell passes a live out-param for this call.
        unsafe {
            *effect = DROPEFFECT_COPY;
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        (self.notify)(DropEvent::Leave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let paths = data.as_ref().map(files).unwrap_or_default();
        // SAFETY: the shell passes a live out-param for this call.
        unsafe {
            *effect = DROPEFFECT_COPY;
        }
        (self.notify)(DropEvent::Drop(paths));
        Ok(())
    }
}
