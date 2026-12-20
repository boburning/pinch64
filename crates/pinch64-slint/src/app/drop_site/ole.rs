// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    cell::RefCell,
    ffi::OsString,
    num::NonZeroIsize,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf, Prefix},
};

use windows::Win32::{
    Foundation::{E_POINTER, HWND, POINTL},
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL},
        Ole::{
            CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
            RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
        },
        SystemServices::MODIFIERKEYS_FLAGS,
    },
    UI::Shell::{DragQueryFileW, HDROP},
};
use windows_core::{Ref, Result, implement};

use super::{Offer, Target};

pub(super) fn install(hwnd: NonZeroIsize, target: Target) -> Result<()> {
    let window = HWND(hwnd.get() as _);
    let handler: IDropTarget = Files {
        target,
        offer: RefCell::default(),
    }
    .into();
    // Winit initialized OLE and registered a per-path handler on this HWND.
    // Replace it on the window thread. Winit revokes the registration on
    // WM_DESTROY, releasing the reference retained by RegisterDragDrop.
    unsafe {
        RevokeDragDrop(window)?;
        RegisterDragDrop(window, &handler)
    }
}

// Callbacks use the window's single-threaded apartment. Do not marshal the
// weak Slint and desktop references as an agile object.
#[implement(IDropTarget, Agile = false)]
struct Files {
    target: Target,
    offer: RefCell<Option<(Offer, PathBuf)>>,
}

fn respond(effect: *mut DROPEFFECT, accept: impl FnOnce() -> bool) -> Result<()> {
    // OLE supplies the source's permitted effects on every call, including
    // Drop. A proposed Move (Shift) can never become the returned effect.
    let effect = unsafe { effect.as_mut() }.ok_or(E_POINTER)?;
    let copy = effect.contains(DROPEFFECT_COPY);
    *effect = DROPEFFECT_NONE;
    if copy && accept() {
        *effect = DROPEFFECT_COPY;
    }
    Ok(())
}

impl IDropTarget_Impl for Files_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.offer.take();
        respond(effect, || {
            let Some(offer) = self.target.begin() else {
                return false;
            };
            let Some(path) = single_file(data) else {
                return false;
            };
            if !offer.current() {
                return false;
            }
            self.offer.replace(Some((offer, path)));
            true
        })
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        respond(effect, || {
            self.offer
                .borrow()
                .as_ref()
                .is_some_and(|(offer, _)| offer.current())
        })
    }

    fn DragLeave(&self) -> Result<()> {
        self.offer.take();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let offered = self.offer.take();
        respond(effect, || {
            let Some((offer, path)) = offered else {
                return false;
            };
            offer.current() && single_file(data).as_ref() == Some(&path) && offer.open(path)
        })
    }
}

// GetData transfers a storage medium, not ownership of the source's files.
struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn single_file(data: Ref<IDataObject>) -> Option<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    let medium = Medium(unsafe { data.as_ref()?.GetData(&format) }.ok()?);
    if medium.0.tymed != format.tymed {
        return None;
    }
    // CF_HDROP with TYMED_HGLOBAL supplies a handle valid until the medium
    // is released. Check the count before reading even the first name.
    let files = HDROP(unsafe { medium.0.u.hGlobal }.0);
    if files.is_invalid() || unsafe { DragQueryFileW(files, u32::MAX, None) } != 1 {
        return None;
    }
    let len = unsafe { DragQueryFileW(files, 0, None) };
    if !(1..=32767).contains(&len) {
        return None;
    }
    let mut name = vec![0; len as usize + 1];
    if unsafe { DragQueryFileW(files, 0, Some(&mut name)) } != len {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&name[..len as usize]));
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    (path.is_absolute() && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        .then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::DROPEFFECT_MOVE;

    #[test]
    fn move_only_never_opens_and_copy_is_the_only_success_reply() {
        let mut allowed = DROPEFFECT_MOVE;
        respond(&mut allowed, || panic!("move-only drop reached Open")).unwrap();
        assert_eq!(allowed, DROPEFFECT_NONE);
        allowed = DROPEFFECT_MOVE | DROPEFFECT_COPY;
        respond(&mut allowed, || true).unwrap();
        assert_eq!(allowed, DROPEFFECT_COPY);
        respond(&mut allowed, || false).unwrap();
        assert_eq!(allowed, DROPEFFECT_NONE);
    }
}
