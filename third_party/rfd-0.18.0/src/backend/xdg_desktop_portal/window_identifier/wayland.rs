use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle};
use wayland_backend::sys::client::Backend;
use wayland_client::{
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{wl_registry, wl_surface::WlSurface},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2::{self, ZxdgExportedV2},
    zxdg_exporter_v2::ZxdgExporterV2,
};

use super::WindowIdentifierType;

/// One lazy portal registry for an owned Wayland display. Clone for dialogs
/// on that display. No window, exporter or exported handle is cached.
#[derive(Clone)]
pub struct WaylandDisplay(Arc<Display>);

struct Display {
    registry: Mutex<Option<Registry>>,
    // The guest backend must be dropped before the real display owner.
    owner: Box<dyn HasDisplayHandle + Send + Sync>,
}

impl WaylandDisplay {
    /// The owner must keep its display alive, e.g. Winit's OwnedDisplayHandle.
    pub fn new(owner: impl HasDisplayHandle + Send + Sync + 'static) -> Self {
        Self(Arc::new(Display {
            registry: Mutex::new(None),
            owner: Box::new(owner),
        }))
    }
}

#[derive(Clone)]
pub(crate) struct WaylandParent {
    pub(crate) display: WaylandDisplay,
    pub(crate) _window: Arc<dyn HasWindowHandle + Send + Sync>,
}

impl fmt::Debug for WaylandParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WaylandParent").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct WaylandWindowIdentifier {
    // Keep the guest connection alive through explicit revocation, and
    // the actual display and surface owners alive through its drop.
    connection: Connection,
    exported: ZxdgExportedV2,
    type_: WindowIdentifierType,
    _parent: Option<WaylandParent>,
}

impl WaylandWindowIdentifier {
    // The caller owns both raw handles for this call and the lifetime of
    // the returned identifier. Only an owned display may keep a registry
    // alive beyond the request.
    pub(super) unsafe fn from_raw(
        surface_ptr: *mut std::ffi::c_void,
        display_ptr: *mut std::ffi::c_void,
        parent: Option<&WaylandParent>,
    ) -> Option<Self> {
        if surface_ptr.is_null() || display_ptr.is_null() {
            return None;
        }

        // Unscoped callers retain the original single-dialog lifetime.
        let single = Mutex::new(None);
        let registry = match parent {
            Some(parent) => {
                let shared = &parent.display.0;
                let raw = shared.owner.display_handle().ok()?.as_raw();
                if !matches!(raw, RawDisplayHandle::Wayland(w) if w.display.as_ptr() == display_ptr)
                {
                    return None;
                }
                &shared.registry
            }
            None => &single,
        };

        // AsyncFileDialog already runs here on its portal worker. Serialize
        // only setup and handle delivery, never the portal request itself.
        let mut guard = registry.lock().ok()?;
        let registry = match guard.as_mut() {
            Some(registry) => {
                if registry.connection.backend().display_ptr().cast() != display_ptr {
                    return None;
                }
                // Process additions and removals before choosing a fresh global.
                registry.queue.roundtrip(&mut State).ok()?;
                registry
            }
            None => {
                // SAFETY: the matching owner outlives this registry and all
                // connection clones. The unscoped case ends with the dialog.
                let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
                let connection = Connection::from_backend(backend);
                let (globals, queue) = registry_queue_init(&connection).ok()?;
                guard.insert(Registry {
                    globals,
                    queue,
                    connection,
                })
            }
        };
        // SAFETY: the caller supplies a live surface on this display.
        let obj_id = unsafe {
            wayland_backend::sys::client::ObjectId::from_ptr(
                WlSurface::interface(),
                surface_ptr.cast(),
            )
        }
        .ok()?;
        let surface = WlSurface::from_id(&registry.connection, obj_id).ok()?;
        let (exported, handle) = registry.export(&surface)?;
        Some(Self {
            connection: registry.connection.clone(),
            exported,
            type_: WindowIdentifierType::Wayland(handle),
            _parent: parent.cloned(),
        })
    }
}

impl fmt::Display for WaylandWindowIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.type_.fmt(f)
    }
}

impl Drop for WaylandWindowIdentifier {
    fn drop(&mut self) {
        self.exported.destroy();
        // The display belongs to the window, not this backend wrapper.
        let _ = self.connection.flush();
    }
}

struct Registry {
    globals: GlobalList,
    queue: EventQueue<State>,
    connection: Connection,
}

impl Registry {
    fn export(&mut self, surface: &WlSurface) -> Option<(ZxdgExportedV2, String)> {
        let qh = self.queue.handle();
        let exporter: ZxdgExporterV2 = self.globals.bind(&qh, 1..=1, ()).ok()?;
        // Attach the result to this export only, including after a failed visit.
        let exported = exporter.export_toplevel(surface, &qh, OnceLock::<String>::new());
        let result = self.queue.roundtrip(&mut State);
        exporter.destroy();
        let handle = exported.data::<OnceLock<String>>().and_then(OnceLock::get);
        match handle {
            Some(handle) if result.is_ok() && !handle.is_empty() => {
                let handle = handle.clone();
                Some((exported, handle))
            }
            _ => {
                exported.destroy();
                let _ = self.connection.flush();
                None
            }
        }
    }
}

struct State;

impl Dispatch<ZxdgExportedV2, OnceLock<String>> for State {
    fn event(
        _: &mut Self,
        _: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        result: &OnceLock<String>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            let _ = result.set(handle);
        }
    }
}

wayland_client::delegate_noop!(State: ZxdgExporterV2);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // GlobalList maintains its own live list.
    }
}
