// SPDX-License-Identifier: GPL-3.0-or-later

//! A desktop entry in this account's data folder. The system's shared types
//! already know .z64, .n64 and .v64 as `application/x-n64-rom`.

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
    applications: PathBuf,
    icons: PathBuf,
    entry: String,
}

impl Registration {
    /// For this program and the profile it uses now, so that a game opens
    /// with the same progress. None where a desktop entry can't name them.
    pub fn new(profile: &Path, portable: bool) -> Option<Self> {
        let data = dirs::data_dir()?;
        let usual = dirs::data_local_dir()?.join("Pinch64");
        let program = crate::startup::application()?;
        Self::at(&data, &program, profile, portable, &usual)
    }

    fn at(
        data: &Path,
        program: &Path,
        profile: &Path,
        portable: bool,
        usual: &Path,
    ) -> Option<Self> {
        Some(Self {
            applications: data.join("applications"),
            icons: data.join("icons/hicolor/scalable/apps"),
            entry: entry(program, profile, portable, usual)?,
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

    /// Add this player, or take any copy of it back.
    pub fn change(&self, add: bool) -> Result<Done, Failure> {
        self.change_with(add, &tool)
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
        let query = || tool("xdg-mime", &["query", "default", TYPE]);
        let default = match query() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Failure::Tools),
            // Some desktops' answer to there being none.
            answer => answer.unwrap_or_default(),
        };
        // An entry of this account comes before those of the system, so it
        // would take the double-click from an application that has it only
        // because nobody chose.
        if !default.is_empty() && default != ENTRY {
            tool("xdg-mime", &["default", &default, TYPE]).map_err(|_| Failure::Default)?;
        }
        let made = write(&self.icons, ICON, DRAWING)
            .and_then(|()| write(&self.applications, ENTRY, &self.entry))
            .map_err(|_| Failure::Storage)
            .and_then(|()| {
                self.index(tool).map_err(|error| match error.kind() {
                    io::ErrorKind::NotFound => Failure::Tools,
                    _ => Failure::Storage,
                })
            });
        if let Err(failure) = made {
            // As it was before.
            let _ = match &before {
                Some(text) => write(&self.applications, ENTRY, text),
                None => self.delete(),
            };
            let _ = self.index(tool);
            return Err(failure);
        }
        Ok(match query() {
            Ok(default) if default == ENTRY => Done::Opens,
            _ => Done::Offered,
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

/// Runs one of the desktop's own tools and gives back what it printed.
type Tool<'a> = dyn Fn(&str, &[&str]) -> io::Result<String> + 'a;

fn tool(name: &str, arguments: &[&str]) -> io::Result<String> {
    let output = Command::new(name)
        .args(arguments)
        // Not the folder of the player, which may be on a drive to remove.
        .current_dir(env::temp_dir())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(name.to_owned()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().next().unwrap_or_default().trim().to_owned())
}

fn entry(program: &Path, profile: &Path, portable: bool, usual: &Path) -> Option<String> {
    let mut command = argument(program)?;
    // GLib looks for the program before it makes one percent sign of two,
    // and drops an entry whose program it can't find.
    if command.contains('%') {
        command.insert_str(0, "env ");
    }
    if portable {
        // Beside the program, also if the marker file is taken away.
        command += " --portable";
    } else if profile != usual {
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
