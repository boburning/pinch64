// SPDX-License-Identifier: GPL-3.0-or-later

use std::{
    cell::RefCell,
    ffi::OsString,
    num::NonZeroIsize,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf, Prefix},
};

use fragile::Sticky;
use windows::Win32::{
    Foundation::{E_POINTER, HWND, LPARAM, LRESULT, POINTL, WPARAM},
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL},
        Ole::{
            CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
            RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
        },
        SystemServices::MODIFIERKEYS_FLAGS,
    },
    UI::{
        Shell::{
            DefSubclassProc, DragAcceptFiles, DragQueryFileW, HDROP, RemoveWindowSubclass,
            SetWindowSubclass,
        },
        WindowsAndMessaging::{
            GWL_EXSTYLE, STYLESTRUCT, WM_NCDESTROY, WM_STYLECHANGING, WS_EX_ACCEPTFILES,
        },
    },
};
use windows_core::{Ref, Result, implement};

use super::{Offer, Target};

pub(super) fn install(hwnd: NonZeroIsize, target: &Target) -> Result<()> {
    let result = register(hwnd, target.clone());
    target.set_available(result.is_ok());
    result
}

fn register(hwnd: NonZeroIsize, target: Target) -> Result<()> {
    let window = HWND(hwnd.get() as _);
    let handler: IDropTarget = Files::new(target).into();
    // Winit initialized OLE and registered a per-path handler on this HWND.
    // Replace it on the window thread. Winit revokes the registration on
    // WM_DESTROY, releasing the reference retained by RegisterDragDrop.
    unsafe {
        RevokeDragDrop(window)?;
        // Otherwise Windows can fall back to WM_DROPFILES and report Copy
        // to the source even after our OLE target has refused the files.
        DragAcceptFiles(window, false);
        SetWindowSubclass(window, Some(ole_only), 0, 0).ok()?;
        RegisterDragDrop(window, &handler)
    }
}

// Winit rebuilds the extended styles (including WS_EX_ACCEPTFILES) on
// fullscreen transitions. By DragEnter, Windows has already seen the flag.
unsafe extern "system" fn ole_only(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_STYLECHANGING && w.0 as i32 == GWL_EXSTYLE.0 {
        // WM_STYLECHANGING supplies a writable proposal for this call only.
        if let Some(styles) = unsafe { (l.0 as *mut STYLESTRUCT).as_mut() } {
            styles.styleNew &= !WS_EX_ACCEPTFILES.0;
        }
    } else if message == WM_NCDESTROY {
        let _ = unsafe { RemoveWindowSubclass(window, Some(ole_only), id) };
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

// OLE calls back in the window's single-threaded apartment. Even a non-agile
// COM object must tolerate a final release on another thread. Keep access
// to the weak Slint and desktop references, including their drop, local.
#[implement(IDropTarget, Agile = false)]
struct Files {
    window: Sticky<Window>,
}

struct Window {
    target: Target,
    offer: RefCell<Option<(Offer, PathBuf)>>,
}

impl Files {
    fn new(target: Target) -> Self {
        Self {
            window: Sticky::new(Window {
                target,
                offer: RefCell::default(),
            }),
        }
    }

    fn take_offer(&self) -> Option<(Offer, PathBuf)> {
        self.window
            .try_with(|window| window.offer.take())
            .ok()
            .flatten()
    }

    fn respond(&self, effect: *mut DROPEFFECT, accept: impl FnOnce(&Window) -> bool) -> Result<()> {
        // OLE supplies the source's permitted effects on every call, including
        // Drop. A proposed Move (Shift) can never become the returned effect.
        let effect = unsafe { effect.as_mut() }.ok_or(E_POINTER)?;
        let copy = effect.contains(DROPEFFECT_COPY);
        *effect = DROPEFFECT_NONE;
        if copy && self.window.try_with(accept).unwrap_or(false) {
            *effect = DROPEFFECT_COPY;
        }
        Ok(())
    }
}

impl IDropTarget_Impl for Files_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.take_offer();
        self.respond(effect, |window| {
            let Some(offer) = window.target.begin() else {
                return false;
            };
            let Some(path) = single_file(data) else {
                return false;
            };
            if !offer.current() {
                return false;
            }
            window.offer.replace(Some((offer, path)));
            true
        })
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.respond(effect, |window| {
            window
                .offer
                .borrow()
                .as_ref()
                .is_some_and(|(offer, _)| offer.current())
        })
    }

    fn DragLeave(&self) -> Result<()> {
        self.take_offer();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let offered = self.take_offer();
        self.respond(effect, |_| {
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

    fn target() -> Target {
        Target {
            state: Default::default(),
            window: Default::default(),
        }
    }

    #[test]
    fn replacing_the_target_keeps_legacy_file_drops_off_across_style_changes() -> Result<()> {
        use slint::ComponentHandle;
        use windows::Win32::{
            Foundation::E_NOINTERFACE,
            System::Com::IAgileObject,
            System::Ole::{OleInitialize, OleUninitialize},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetWindowLongW, SetWindowLongW, WS_EX_APPWINDOW,
            },
        };
        use windows_core::{Interface, w};

        i_slint_backend_testing::init_no_event_loop();
        let ui = super::super::AppWindow::new().unwrap();
        let target = Target {
            window: ui.as_weak(),
            ..target()
        };
        assert!(!ui.get_accepts_drops());
        let original: IDropTarget = Files::new(target.clone()).into();
        // A private hidden window with the two registrations Winit supplies.
        unsafe {
            OleInitialize(None)?;
            // Send + Sync on the implementation must not opt into agile COM calls.
            assert_eq!(
                original.cast::<IAgileObject>().unwrap_err().code(),
                E_NOINTERFACE
            );
            let window = CreateWindowExW(
                WS_EX_ACCEPTFILES,
                w!("STATIC"),
                w!(""),
                Default::default(),
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            RegisterDragDrop(window, &original)?;
            let styles = || GetWindowLongW(window, GWL_EXSTYLE) as u32;
            let before = styles();
            assert_ne!(before & WS_EX_ACCEPTFILES.0, 0);
            let handle = NonZeroIsize::new(window.0 as isize).unwrap();
            install(handle, &target)?;
            assert!(ui.get_accepts_drops());
            assert_eq!(styles(), before & !WS_EX_ACCEPTFILES.0);
            let proposed = before ^ WS_EX_APPWINDOW.0;
            SetWindowLongW(window, GWL_EXSTYLE, proposed as i32);
            assert_eq!(styles(), proposed & !WS_EX_ACCEPTFILES.0);
            RevokeDragDrop(window)?;
            // Without a Winit registration to replace, the same call
            // fails and Home must stop offering a drop.
            assert!(install(handle, &target).is_err());
            assert!(!ui.get_accepts_drops());
            DestroyWindow(window)?;
            OleUninitialize();
        }
        Ok(())
    }

    #[test]
    fn move_only_never_opens_and_copy_is_the_only_success_reply() {
        let files = Files::new(target());
        let mut allowed = DROPEFFECT_MOVE;
        files
            .respond(&mut allowed, |_| panic!("move-only drop reached Open"))
            .unwrap();
        assert_eq!(allowed, DROPEFFECT_NONE);
        allowed = DROPEFFECT_MOVE | DROPEFFECT_COPY;
        files.respond(&mut allowed, |_| true).unwrap();
        assert_eq!(allowed, DROPEFFECT_COPY);
        files.respond(&mut allowed, |_| false).unwrap();
        assert_eq!(allowed, DROPEFFECT_NONE);
    }

    #[test]
    fn only_the_window_thread_can_accept_a_drop() {
        // Exercise the Rust implementation without taking a COM pointer
        // outside its apartment.
        let files = Files::new(target());
        let mut allowed = DROPEFFECT_COPY;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                files
                    .respond(&mut allowed, |_| panic!("accessed another thread's window"))
                    .unwrap();
            });
        });
        assert_eq!(allowed, DROPEFFECT_NONE);
        allowed = DROPEFFECT_COPY;
        files.respond(&mut allowed, |_| true).unwrap();
        assert_eq!(allowed, DROPEFFECT_COPY);
        std::thread::spawn(move || drop(files)).join().unwrap();
    }
}
