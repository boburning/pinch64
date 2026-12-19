// SPDX-License-Identifier: GPL-3.0-or-later

use futures_lite::StreamExt;
use slint::{ComponentHandle, Weak};
use zbus::{Connection, Proxy, zvariant::OwnedValue};

use crate::{AppWindow, Theme};

const APPEARANCE: &str = "org.freedesktop.appearance";
const KEY: &str = "contrast";

pub struct Watch(Option<slint::JoinHandle<()>>);

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(listener) = self.0.take() {
            listener.abort();
        }
    }
}

pub fn watch(ui: &AppWindow) -> Watch {
    let weak = ui.as_weak();
    Watch(
        slint::spawn_local(async move {
            // Desktops can have no portal, or an old backend without this key.
            let _ = listen(weak).await;
        })
        .ok(),
    )
}

// The older Read method wraps the returned variant twice. downcast_ref
// accepts the extra layer. Ignore malformed settings and unknown values.
fn preference(value: &OwnedValue) -> Option<bool> {
    match value.downcast_ref::<u32>().ok()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

async fn read(proxy: &Proxy<'_>) -> zbus::Result<OwnedValue> {
    let args = (APPEARANCE, KEY);
    match proxy.call("ReadOne", &args).await {
        Err(zbus::Error::MethodError(name, ..))
            if name.as_str() == "org.freedesktop.DBus.Error.UnknownMethod" =>
        {
            proxy.call("Read", &args).await
        }
        result => result,
    }
}

async fn listen(weak: Weak<AppWindow>) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let settings = Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    // Start watching before reading so an intervening change is not lost.
    let mut updates = settings
        .receive_signal_with_args("SettingChanged", &[(0, APPEARANCE), (1, KEY)])
        .await
        .ok();
    let apply = |value: OwnedValue| {
        if let Some(high) = preference(&value)
            && let Some(ui) = weak.upgrade()
        {
            ui.global::<Theme>().set_high_contrast(high);
        }
    };
    if let Ok(value) = read(&settings).await {
        apply(value);
    }
    if let Some(stream) = &mut updates {
        while let Some(message) = stream.next().await {
            if let Ok((group, key, value)) =
                message.body().deserialize::<(String, String, OwnedValue)>()
                && group == APPEARANCE
                && key == KEY
            {
                apply(value);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn normal_and_legacy_variants_are_optional_preferences() {
        assert_eq!(preference(&0u32.into()), Some(false));
        assert_eq!(preference(&1u32.into()), Some(true));
        assert_eq!(preference(&2u32.into()), None);
        assert_eq!(preference(&true.into()), None);
        let nested = Value::Value(Box::new(Value::U32(1)));
        assert_eq!(
            preference(&OwnedValue::try_from(nested).unwrap()),
            Some(true)
        );
    }
}
