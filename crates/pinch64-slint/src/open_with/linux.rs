// SPDX-License-Identifier: GPL-3.0-or-later

//! A desktop entry in this account's data folder. The system's shared types
//! already know .z64, .n64 and .v64 as `application/x-n64-rom`.
//!
//! What opens them is asked and set with GLib's `gio`, because most file
//! managers use GLib. `xdg-mime` reads the same files in its own way: it
//! still names an entry whose program is gone, skips one whose program is
//! in quotes, and reports success when it could not write.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use super::{Done, Failure, Listed};

const TYPE: &str = "application/x-n64-rom";
/// The window has the same name, so a desktop can match them.
const ENTRY: &str = "io.github.boburning.pinch64.desktop";
const ICON: &str = "io.github.boburning.pinch64.svg";
const DRAWING: &str = include_str!("../../../../tools/package/appimage/pinch64.svg");
/// Only an entry with this line was made here.
const MARK: &str = "X-Pinch64-OpenWith=true";

pub struct Registration {
    data: PathBuf,
    applications: PathBuf,
    icons: PathBuf,
    /// Where this account's choices are.
    choices: PathBuf,
    entry: String,
}

/// What the desktop does with N64 files.
struct Handlers {
    default: Option<String>,
    /// This player is one of them.
    listed: bool,
}

impl Registration {
    /// For this program and the profile it uses now, so that a game opens
    /// with the same progress. None where a desktop entry can't name them.
    pub fn new(profile: &Path, portable: bool) -> Option<Self> {
        let program = crate::startup::application()?;
        Self::at(
            &dirs::data_dir()?,
            &dirs::config_dir()?,
            &program,
            profile,
            portable,
        )
    }

    fn at(
        data: &Path,
        config: &Path,
        program: &Path,
        profile: &Path,
        portable: bool,
    ) -> Option<Self> {
        Some(Self {
            data: data.to_owned(),
            applications: data.join("applications"),
            icons: data.join("icons/hicolor/scalable/apps"),
            choices: config.join("mimeapps.list"),
            entry: entry(program, profile, portable)?,
        })
    }

    /// Where the entry is.
    pub fn folder(&self) -> &Path {
        &self.applications
    }

    pub fn listed(&self) -> Listed {
        match self.present() {
            Ok(None) => Listed::Nowhere,
            Ok(Some(text)) if text == self.entry => Listed::This,
            Ok(Some(_)) | Err(_) => Listed::Other,
        }
    }

    /// Do what a window offers that last saw this: take this player back,
    /// or add it. Also say what is there afterwards.
    pub fn change(&self, seen: Listed) -> (Result<Done, Failure>, Listed) {
        self.change_seen(seen, &tool)
    }

    /// Every window of this account changes the same entry, so they take
    /// turns, and none acts on what another one has changed since.
    fn change_seen(&self, seen: Listed, tool: &Tool) -> (Result<Done, Failure>, Listed) {
        // Until it is dropped. A folder on a network may not have locks.
        // Then the checks here and after a failure still hold.
        let _turn = fs::create_dir_all(&self.data)
            .and_then(|()| fs::File::open(&self.data))
            .and_then(|folder| folder.lock().map(|()| folder));
        let done = if self.listed() == seen {
            self.change_with(seen != Listed::This, tool)
        } else {
            Err(Failure::Changed)
        };
        (done, self.listed())
    }

    fn change_with(&self, add: bool, tool: &Tool) -> Result<Done, Failure> {
        let before = self.present().map_err(|_| Failure::Storage)?;
        if add {
            self.add(before, tool)
        } else {
            self.remove(before.is_some(), tool)
                .map_err(|_| Failure::Storage)
        }
    }

    fn add(&self, before: Option<String>, tool: &Tool) -> Result<Done, Failure> {
        let missing = |error: io::Error| match error.kind() {
            io::ErrorKind::NotFound => Failure::Tools,
            _ => Failure::Storage,
        };
        // Ask first: the index can also bring in an entry that somebody else
        // left here, and with it another default.
        let default = handlers(tool).map_err(missing)?.default;
        fs::create_dir_all(&self.applications).map_err(|_| Failure::Storage)?;
        self.index(tool).map_err(missing)?;
        // Whoever chose the copy that this one replaces keeps that choice.
        let chosen = before.is_some() && self.chosen();
        let keep = default.filter(|it| it != ENTRY && !chosen);
        let done = self.place(keep.as_deref(), tool);
        // As it was before, unless somebody else has changed it since.
        if done.is_err()
            && let Ok(now) = self.present()
            && (now == before || now.as_ref() == Some(&self.entry))
        {
            let _ = match &before {
                Some(text) => write(&self.applications, ENTRY, text),
                None => self.delete(),
            };
            let _ = self.index(tool);
        }
        done
    }

    fn place(&self, keep: Option<&str>, tool: &Tool) -> Result<Done, Failure> {
        write(&self.icons, ICON, DRAWING)
            .and_then(|()| write(&self.applications, ENTRY, &self.entry))
            .and_then(|()| self.index(tool))
            .map_err(|_| Failure::Storage)?;
        let ask = || handlers(tool).map_err(|_| Failure::Storage);
        let mut now = ask()?;
        // An entry of this account comes before those of the system, so it
        // takes the double-click from an application that had it only
        // because nobody chose. Then that has to be written down.
        if let Some(keep) = keep
            && now.default.as_deref() != Some(keep)
        {
            tool("gio", &["mime", TYPE, keep]).map_err(|_| Failure::Default)?;
            now = ask()?;
            if now.default.as_deref() != Some(keep) {
                return Err(Failure::Default);
            }
        }
        if !now.listed {
            return Err(Failure::Refused);
        }
        Ok(if now.default.as_deref() == Some(ENTRY) {
            Done::Opens
        } else {
            Done::Offered
        })
    }

    /// This player is the default because somebody chose it.
    fn chosen(&self) -> bool {
        let text = fs::read_to_string(&self.choices).unwrap_or_default();
        text.lines()
            .skip_while(|line| line.trim() != "[Default Applications]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .any(|(kind, entries)| {
                kind.trim() == TYPE && entries.split(';').next().map(str::trim) == Some(ENTRY)
            })
    }

    fn remove(&self, present: bool, tool: &Tool) -> io::Result<Done> {
        if present {
            self.delete()?;
            // A file manager skips an entry that is gone, also without this.
            let _ = self.index(tool);
        }
        Ok(Done::Removed)
    }

    fn delete(&self) -> io::Result<()> {
        gone(fs::remove_file(self.applications.join(ENTRY)))?;
        let icon = self.icons.join(ICON);
        if fs::read(&icon).is_ok_and(|it| it == DRAWING.as_bytes()) {
            gone(fs::remove_file(icon))?;
        }
        Ok(())
    }

    /// File managers find entries by type only in this index.
    fn index(&self, tool: &Tool) -> io::Result<()> {
        let folder = self
            .applications
            .to_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        tool("update-desktop-database", &[folder]).map(drop)
    }

    /// The entry made here, if there is one. Anything else in its place
    /// belongs to somebody else and is an error.
    fn present(&self) -> io::Result<Option<String>> {
        let path = self.applications.join(ENTRY);
        match fs::symlink_metadata(&path) {
            Ok(it) if it.is_file() => {}
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let text = fs::read_to_string(path)?;
        if text.lines().any(|line| line == MARK) {
            Ok(Some(text))
        } else {
            Err(io::ErrorKind::AlreadyExists.into())
        }
    }
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Never leave half a file for the desktop to read.
fn write(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(folder.join(name))?;
    Ok(())
}

fn handlers(tool: &Tool) -> io::Result<Handlers> {
    let text = tool("gio", &["mime", TYPE])?;
    // "Default application for “…”: other.desktop", then the lists.
    let default = text
        .lines()
        .next()
        .filter(|it| it.starts_with("Default application"))
        .and_then(|it| it.rsplit_once(": "))
        .map(|(_, name)| name.trim().to_owned());
    let listed = text
        .lines()
        .any(|it| it.starts_with(char::is_whitespace) && it.trim() == ENTRY);
    Ok(Handlers { default, listed })
}

/// Runs one of the desktop's own tools and gives back what it printed.
type Tool<'a> = dyn Fn(&str, &[&str]) -> io::Result<String> + 'a;

fn tool(name: &str, arguments: &[&str]) -> io::Result<String> {
    let output = Command::new(name)
        .args(arguments)
        // To read the answer.
        .env("LC_ALL", "C.UTF-8")
        .env_remove("LANGUAGE")
        // Not the folder of the player, which may be on a drive to remove.
        .current_dir(env::temp_dir())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(name.to_owned()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn entry(program: &Path, profile: &Path, portable: bool) -> Option<String> {
    let mut command = argument(program)?;
    // GLib looks for the program before it makes one percent sign of two,
    // and drops an entry whose program it can't find.
    if command.contains('%') {
        if command.contains('=') {
            // A variable to `env`.
            return None;
        }
        command.insert_str(0, "env ");
    }
    // Always said, so that nothing beside the program changes it later.
    if portable {
        command += " --portable";
    } else {
        command += " --profile ";
        command += &argument(profile)?;
    }
    let program = value(plain(program)?);
    // Not in the menu of applications, which nobody asked for. A desktop
    // ignores the entry while the program is not there.
    Some(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Pinch64\n\
         Comment=Play Nintendo 64 games\n\
         TryExec={program}\n\
         Exec={command} %f\n\
         Icon=io.github.boburning.pinch64\n\
         StartupWMClass=io.github.boburning.pinch64\n\
         Terminal=false\n\
         NoDisplay=true\n\
         Categories=Game;Emulator;\n\
         MimeType={TYPE};\n\
         {MARK}\n"
    ))
}

/// A path that an entry can hold.
fn plain(path: &Path) -> Option<&str> {
    path.to_str().filter(|it| !it.chars().any(char::is_control))
}

/// The escape of every value in a desktop entry.
fn value(text: &str) -> String {
    text.replace('\\', r"\\")
}

/// One argument of `Exec`, which has quotes and field codes of its own
/// below the escape of the value.
fn argument(path: &Path) -> Option<String> {
    let text = plain(path)?.replace('%', "%%");
    let safe = |it: char| !it.is_ascii() || it.is_ascii_alphanumeric() || "/._-+,:@%".contains(it);
    if text.chars().all(safe) {
        return Some(text);
    }
    let mut quoted = String::from('"');
    for it in text.chars() {
        if matches!(it, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(it);
    }
    quoted.push('"');
    Some(value(&quoted))
}

#[cfg(test)]
mod tests;
