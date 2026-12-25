// SPDX-License-Identifier: GPL-3.0-or-later

//! A class of files in this account's part of the registry, and its name in
//! each type's `OpenWithProgids`, which Explorer shows under "Open with".
//!
//! Windows would give a type to the newest name there. An entry of the class
//! tells it not to, so another application stays the default. This never
//! writes a default, and takes itself back if another application loses it.

use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
    WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_NONE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_ANY, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteKeyW,
    RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, ASSOCSTR_PROGID, AssocQueryStringW,
    SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST, SHChangeNotify,
};
use windows_core::{HSTRING, PWSTR};

use super::{Done, Failure, Listed};

const CLASSES: &str = r"Software\Classes";
const CLASS: &str = "Pinch64.Game.1";
/// Windows passes over a class with this value when it looks for a default,
/// and still shows it under "Open with".
const MODEST: &str = "AllowSilentDefaultTakeOver";
/// Where Windows keeps what somebody chose for a type.
const CHOICES: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";
/// Longer than any change takes, in milliseconds.
const PATIENCE: u32 = 30_000;
const KINDS: [&str; 3] = [".z64", ".n64", ".v64"];

pub struct Registration {
    /// Below the account's own key.
    classes: String,
    class: String,
    kinds: [String; 3],
    command: String,
}

/// What opens each type, by the name of its class.
type Defaults = [Option<String>; 3];

/// Asks Windows what opens a type.
type Ask<'a> = dyn Fn(&str) -> Option<String> + 'a;

impl Registration {
    /// For this program and the profile it uses now, so that a game opens
    /// with the same progress. None where a command can't name them.
    pub fn new(profile: &Path, portable: bool) -> Option<Self> {
        let program = crate::startup::application()?;
        Self::at(CLASSES, CLASS, KINDS, &program, profile, portable)
    }

    fn at(
        classes: &str,
        class: &str,
        kinds: [&str; 3],
        program: &Path,
        profile: &Path,
        portable: bool,
    ) -> Option<Self> {
        Some(Self {
            classes: classes.to_owned(),
            class: class.to_owned(),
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
            Ok(Some(command)) if command == self.command && self.names() == [true; 3] => {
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
        let turn = Turn::take(&self.class, PATIENCE);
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
        let names = self.names();
        let defaults = self.defaults(ask);
        let done = self
            .write(&self.command, [true; 3])
            .map_err(|_| Failure::Storage)
            .and_then(|()| self.judge(&defaults, &self.defaults(ask), self.chosen()));
        // As it was before, unless somebody else has changed it since.
        if done.is_err()
            && let Ok(now) = self.present()
            && (now == before || now.as_ref() == Some(&self.command))
        {
            let _ = self.remove();
            if let Some(command) = &before {
                let _ = self.write(command, names);
            }
        }
        done
    }

    fn defaults(&self, ask: &Ask) -> Defaults {
        self.kinds.each_ref().map(|kind| ask(kind))
    }

    /// The types for which somebody chose this class. Windows keeps that while
    /// the class is gone, and goes by it again when it is back.
    fn chosen(&self) -> [bool; 3] {
        self.kinds.each_ref().map(|kind| {
            let choice = read(&format!(r"{CHOICES}\{kind}\UserChoice"), "ProgId");
            matches!(choice, Ok(Some(it)) if it.eq_ignore_ascii_case(&self.class))
        })
    }

    fn judge(&self, before: &Defaults, now: &Defaults, chosen: [bool; 3]) -> Result<Done, Failure> {
        // Windows' own name for a program that somebody picked by its file.
        let picked = Path::new(program(&self.command)).file_name();
        let picked = picked.map(|it| format!(r"Applications\{}", it.display()));
        let ours = |it: &Option<String>| {
            it.as_deref().is_some_and(|it| {
                let is = |name: &str| it.eq_ignore_ascii_case(name);
                is(&self.class) || picked.as_deref().is_some_and(is)
            })
        };
        let lost = |((before, now), chosen): ((&Option<String>, &Option<String>), bool)| {
            before.is_some() && !ours(before) && before != now && !chosen
        };
        if before.iter().zip(now).zip(chosen).any(lost) {
            Err(Failure::Default)
        } else if now.iter().all(ours) {
            Ok(Done::Opens)
        } else if now.iter().any(|it| it.is_some() && !ours(it)) {
            Ok(Done::Offered)
        } else {
            Ok(Done::Unchosen)
        }
    }

    /// The class, and its name in these types.
    fn write(&self, command: &str, names: [bool; 3]) -> windows_core::Result<()> {
        let class = format!(r"{}\{}", self.classes, self.class);
        let text = |key: &str, text: &str| Key::create(key)?.set_text(text);
        text(&class, "Nintendo 64 game")?;
        Key::create(&class)?.set_name(MODEST)?;
        text(
            &format!(r"{class}\DefaultIcon"),
            &format!("\"{}\",0", program(command)),
        )?;
        text(&format!(r"{class}\shell\open\command"), command)?;
        // Only now, so that Explorer never finds a name without a command.
        let mut named = self.kinds.iter().zip(names).filter(|it| it.1);
        let done =
            named.try_for_each(|(kind, _)| Key::create(&self.offers(kind))?.set_name(&self.class));
        changed();
        done
    }

    /// As much as can be. The first failure is the answer.
    fn remove(&self) -> windows_core::Result<()> {
        let mut done = Ok(());
        for kind in &self.kinds {
            let offers = self.offers(kind);
            // SAFETY: Both names outlive the call.
            let gone = gone(unsafe {
                RegDeleteKeyValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(&offers),
                    &HSTRING::from(&self.class),
                )
            });
            done = done.and(gone);
            // Leave no key behind that nobody uses.
            if delete_empty(&offers) {
                delete_empty(&format!(r"{}\{kind}", self.classes));
            }
        }
        let class = HSTRING::from(format!(r"{}\{}", self.classes, self.class));
        // SAFETY: The name outlives the call.
        done = done.and(gone(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &class) }));
        changed();
        done
    }

    fn offers(&self, kind: &str) -> String {
        format!(r"{}\{kind}\OpenWithProgids", self.classes)
    }

    /// Which types name the class.
    fn names(&self) -> [bool; 3] {
        self.kinds.each_ref().map(|kind| {
            // SAFETY: The names outlive the call, which writes nothing.
            let found = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(self.offers(kind)),
                    &HSTRING::from(&self.class),
                    RRF_RT_ANY,
                    None,
                    None,
                    None,
                )
            };
            found == ERROR_SUCCESS
        })
    }

    /// The command that is there now.
    fn present(&self) -> windows_core::Result<Option<String>> {
        let class = format!(r"{}\{}", self.classes, self.class);
        read(&format!(r"{class}\shell\open\command"), "")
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

fn gone(removed: WIN32_ERROR) -> windows_core::Result<()> {
    match removed {
        ERROR_FILE_NOT_FOUND => Ok(()),
        other => other.ok(),
    }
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

/// Whether this key was empty and is gone now.
fn delete_empty(name: &str) -> bool {
    let (mut keys, mut values) = (0, 0);
    let Ok(key) = Key::open(name) else {
        return false;
    };
    // SAFETY: The key is open, and both counts outlive the call.
    let found = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut keys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    drop(key);
    // SAFETY: The name outlives the call, which refuses a key with others
    // below it.
    found == ERROR_SUCCESS
        && keys == 0
        && values == 0
        && unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(name)) } == ERROR_SUCCESS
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

    fn open(name: &str) -> windows_core::Result<Self> {
        let mut key = HKEY::default();
        // SAFETY: As above.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(name),
                None,
                KEY_READ,
                &mut key,
            )
        }
        .ok()?;
        Ok(Self(key))
    }

    /// The key's unnamed value.
    fn set_text(&self, text: &str) -> windows_core::Result<()> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        // SAFETY: The key is open, and the text ends with a zero.
        unsafe { RegSetValueExW(self.0, None, None, REG_SZ, Some(&bytes)) }.ok()
    }

    /// A value that is only a name.
    fn set_name(&self, name: &str) -> windows_core::Result<()> {
        // SAFETY: The key is open, and the name outlives the call.
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_NONE, None) }.ok()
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
        let name = HSTRING::from(format!(r"Local\{name}.OpenWith"));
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
