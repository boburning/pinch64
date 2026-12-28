use std::fmt;

#[derive(Debug)]
#[non_exhaustive]
pub enum WindowIdentifier {
    #[cfg(feature = "wayland")]
    Wayland(WaylandWindowIdentifier),
    X11(WindowIdentifierType),
}

impl std::fmt::Display for WindowIdentifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(feature = "wayland")]
            Self::Wayland(identifier) => identifier.fmt(f),
            Self::X11(identifier) => identifier.fmt(f),
        }
    }
}

impl WindowIdentifier {
    pub fn from_dialog(dialog: &crate::FileDialog) -> Option<Self> {
        use raw_window_handle::RawWindowHandle::{Xcb, Xlib};
        #[cfg(feature = "wayland")]
        use raw_window_handle::{
            RawDisplayHandle::Wayland as DisplayHandle, RawWindowHandle::Wayland,
        };
        match (dialog.parent?, dialog.parent_display) {
            #[cfg(feature = "wayland")]
            (Wayland(wl_handle), Some(DisplayHandle(wl_display))) => unsafe {
                WaylandWindowIdentifier::from_raw(
                    wl_handle.surface.as_ptr(),
                    wl_display.display.as_ptr(),
                    dialog.wayland_parent.as_ref(),
                )
                .map(Self::Wayland)
            },
            (Xlib(x_handle), _) => Some(Self::from_xid(x_handle.window)),
            (Xcb(x_handle), _) => Some(Self::from_xid(x_handle.window.get().into())),
            _ => None,
        }
    }

    pub fn from_xid(xid: std::os::raw::c_ulong) -> Self {
        Self::X11(WindowIdentifierType::X11(xid))
    }
}

/// Supported WindowIdentifier kinds
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowIdentifierType {
    /// X11.
    X11(std::os::raw::c_ulong),
    #[allow(dead_code)]
    /// Wayland.
    Wayland(String),
}

impl fmt::Display for WindowIdentifierType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::X11(xid) => {
                f.write_str("x11:")?;
                write!(f, "{xid:x}")
            }
            Self::Wayland(handle) => {
                f.write_str("wayland:")?;
                f.write_str(handle)
            }
        }
    }
}

#[cfg(feature = "wayland")]
mod wayland;

#[cfg(feature = "wayland")]
pub(crate) use self::wayland::WaylandParent;
#[cfg(feature = "wayland")]
pub use self::wayland::{WaylandDisplay, WaylandWindowIdentifier};
