// SPDX-License-Identifier: GPL-3.0-or-later

//! This program under `Applications` in the account's part of the registry,
//! with the types it supports. Windows then has it under "Open with".
//!
//! A name in a type's `OpenWithProgids` would do that too. But then Windows
//! asks at every double-click which application to use, even where another one
//! was the default, or takes the type from it. This way the other one goes on
//! opening its files, and the default is up to whoever uses the account.

use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, ASSOCSTR_PROGID, AssocQueryStringW,
    SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST, SHChangeNotify,
};
use windows_core::{HSTRING, PWSTR};

use super::{Done, Failure, Listed};

const CLASSES: &str = r"Software\Classes";
/// Longer than any change takes, in milliseconds.
const PATIENCE: u32 = 30_000;
const KINDS: [&str; 3] = [".z64", ".n64", ".v64"];

pub struct Registration {
    /// Its key, below the account's own one.
    key: String,
    /// What Windows calls it as the default of a type.
    name: String,
    kinds: [String; 3],
    command: String,
}

/// Asks Windows what opens a type, by the name of its class.
type Ask<'a> = dyn Fn(&str) -> Option<String> + 'a;

impl Registration {
    /// For this program and the profile it uses now, so that a game opens
    /// with the same progress. None where a command can't name them.
    pub fn new(profile: &Path, portable: bool) -> Option<Self> {
        let program = crate::startup::application()?;
        Self::at(CLASSES, KINDS, &program, profile, portable)
    }

    fn at(
        classes: &str,
        kinds: [&str; 3],
        program: &Path,
        profile: &Path,
        portable: bool,
    ) -> Option<Self> {
        // Windows knows a program by the name of its file.
        let name = format!(r"Applications\{}", program.file_name()?.to_str()?);
        Some(Self {
            key: format!(r"{classes}\{name}"),
            name,
            kinds: kinds.map(str::to_owned),
            command: command(program, profile, portable)?,
        })
    }

    /// There is no folder to look at.
    pub fn folder(&self) -> &Path {
        Path::new("")
    }

    pub fn listed(&self) -> Listed {
        match self.present() {
            Ok(None) => Listed::Nowhere,
            Ok(Some(command)) if command == self.command && self.supports() == [true; 3] => {
                Listed::This
            }
            Ok(Some(_)) | Err(_) => Listed::Other,
        }
    }

    /// Do what a window offers that last saw this: take this player back,
    /// or add it. Also say what is there afterwards.
    pub fn change(&self, seen: Listed) -> (Result<Done, Failure>, Listed) {
        self.change_seen(seen, &default)
    }

    /// Every window of this account changes the same keys, so they take
    /// turns, and none acts on what another one has changed since.
    fn change_seen(&self, seen: Listed, ask: &Ask) -> (Result<Done, Failure>, Listed) {
        let turn = Turn::take(&self.name, PATIENCE);
        let done = if turn.is_none() {
            Err(Failure::Storage)
        } else if self.listed() != seen {
            Err(Failure::Changed)
        } else if seen == Listed::This {
            self.remove()
                .map(|()| Done::Removed)
                .map_err(|_| Failure::Storage)
        } else {
            self.add(ask)
        };
        (done, self.listed())
    }

    fn add(&self, ask: &Ask) -> Result<Done, Failure> {
        let before = self.present().map_err(|_| Failure::Storage)?;
        let supports = self.supports();
        if self.write(&self.command, [true; 3]).is_err() {
            let _ = self.remove();
            if let Some(command) = before {
                let _ = self.write(&command, supports);
            }
            return Err(Failure::Storage);
        }
        Ok(self.answer(ask))
    }

    fn answer(&self, ask: &Ask) -> Done {
        let defaults = self.kinds.each_ref().map(|kind| ask(kind));
        let ours = |it: &str| it.eq_ignore_ascii_case(&self.name);
        if defaults.iter().flatten().any(|it| !ours(it)) {
            Done::Offered
        } else if defaults.iter().all(Option::is_some) {
            Done::Opens
        } else {
            Done::Unchosen
        }
    }

    /// The program, and which of the types it supports.
    fn write(&self, command: &str, supports: [bool; 3]) -> windows_core::Result<()> {
        let key = &self.key;
        Key::create(key)?.set_text("FriendlyAppName", "Pinch64")?;
        Key::create(&format!(r"{key}\DefaultIcon"))?
            .set_text("", &format!("\"{}\",0", program(command)))?;
        Key::create(&format!(r"{key}\shell\open\command"))?.set_text("", command)?;
        // Only now, so that Windows never finds a type without a command.
        let types = Key::create(&self.types())?;
        for (kind, _) in self.kinds.iter().zip(supports).filter(|it| it.1) {
            types.set_text(kind, "")?;
        }
        changed();
        Ok(())
    }

    fn remove(&self) -> windows_core::Result<()> {
        // SAFETY: The name outlives the call.
        let removed = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.key)) };
        changed();
        match removed {
            ERROR_FILE_NOT_FOUND => Ok(()),
            other => other.ok(),
        }
    }

    fn types(&self) -> String {
        format!(r"{}\SupportedTypes", self.key)
    }

    fn supports(&self) -> [bool; 3] {
        let types = self.types();
        self.kinds
            .each_ref()
            .map(|kind| matches!(read(&types, kind), Ok(Some(_))))
    }

    /// The command that is there now.
    fn present(&self) -> windows_core::Result<Option<String>> {
        read(&format!(r"{}\shell\open\command", self.key), "")
    }
}

/// The program of a command that was made here.
fn program(command: &str) -> &str {
    command.split('"').nth(1).unwrap_or_default()
}

fn command(program: &Path, profile: &Path, portable: bool) -> Option<String> {
    let program = argument(program)?;
    // Always said, so that nothing beside the program changes it later.
    let profile = if portable {
        "--portable".to_owned()
    } else {
        format!("--profile {}", argument(profile)?)
    };
    Some(format!("{program} {profile} \"%1\""))
}

/// One argument in quotes, which a path can't hold itself.
fn argument(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    // Explorer puts the file's name in place of some percent signs, and has
    // no escape for them.
    if text.contains(['%', '"']) || text.chars().any(char::is_control) {
        return None;
    }
    // A backslash before a quote would escape it.
    let end = text.len() - text.trim_end_matches('\\').len();
    Some(format!("\"{text}{}\"", "\\".repeat(end)))
}

/// The class that opens this type, as Explorer sees it.
fn default(kind: &str) -> Option<String> {
    let mut name = [0; 260];
    let mut length = name.len() as u32;
    // SAFETY: The buffer has the length given and outlives the call.
    let found = unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE | ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_PROGID,
            &HSTRING::from(kind),
            None,
            Some(PWSTR(name.as_mut_ptr())),
            &mut length,
        )
    };
    let end = name.iter().position(|it| *it == 0)?;
    (found.is_ok() && end > 0).then(|| String::from_utf16_lossy(&name[..end]))
}

/// Explorer reads the types again only when it is told.
fn changed() {
    // SAFETY: This event has no items.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None) };
}

/// The text of a key's value, or of its unnamed one.
fn read(key: &str, name: &str) -> windows_core::Result<Option<String>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut size = 0;
    // SAFETY: The names and the size outlive the call.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if found == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    found.ok()?;
    let mut text = vec![0_u16; (size as usize).div_ceil(2)];
    // SAFETY: The buffer has the size given and outlives the call.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()?;
    let end = text.iter().position(|it| *it == 0).unwrap_or(text.len());
    Ok(Some(String::from_utf16_lossy(&text[..end])))
}

struct Key(HKEY);

impl Key {
    fn create(name: &str) -> windows_core::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: The name and the key's place outlive the call.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(name),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        }
        .ok()?;
        Ok(Self(key))
    }

    /// A value of the key, or its unnamed one.
    fn set_text(&self, name: &str, text: &str) -> windows_core::Result<()> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        // SAFETY: The key is open, the name outlives the call, and the text
        // ends with a zero.
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) }.ok()
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: The key was opened here and isn't used again.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The turn to change the keys, for as long as this lives. Windows passes it
/// on when a window ends without giving it back.
struct Turn(HANDLE);

impl Turn {
    fn take(name: &str, patience: u32) -> Option<Self> {
        // No other backslash can be in there, and case counts.
        let name = name.replace('\\', ".").to_lowercase();
        let name = HSTRING::from(format!(r"Local\Pinch64.{name}"));
        // SAFETY: The name outlives the call.
        let mutex = unsafe { CreateMutexW(None, false, &name) }.ok()?;
        // SAFETY: The mutex was made just now.
        let waited = unsafe { WaitForSingleObject(mutex, patience) };
        if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
            return Some(Self(mutex));
        }
        // SAFETY: As above, and it isn't used again.
        let _ = unsafe { CloseHandle(mutex) };
        None
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: This thread has the mutex, since a handle can't move to
        // another, and it isn't used again.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests;
