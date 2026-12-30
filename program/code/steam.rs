//! Finds and installs the game in Steam, and reads Steam's files.

use std::ffi::{CString, c_char, c_int};
use std::iter::Peekable;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::Chars;
use std::time::Duration;
use std::{fs, io, thread};

use crate::{Paths, Result, bad_file, failed, read_file, run, write_file};

/// Learn to Fly 3's app ID on Steam.
pub const GAME_ID: &str = "589870";
const GAME_EXE: &str = "Learn to Fly 3.exe";

// Flags in the manifest's "StateFlags". Valve doesn't document these.
const FULLY_INSTALLED: u32 = 4;
const UPDATE_OPTIONAL: u32 = 16;
const APP_RUNNING: u32 = 64;

// ---- Finding the game ----

#[derive(Debug, PartialEq)]
pub struct Game {
    pub install_dir: PathBuf,
    /// Steam's build number, which identifies the installed version.
    pub build_id: String,
    /// Steam's record of this install.
    pub manifest: PathBuf,
}

/// Looks for a ready-to-play copy of the game in every Steam library.
/// If no copy is ready, reports the first problem found. Only reads files.
pub fn find_game(steam_dir: &Path) -> Result<Game> {
    let mut problem = None;
    for library in libraries(steam_dir)? {
        match find_game_in(&library) {
            Ok(Some(game)) => return Ok(game),
            Ok(None) => {}
            Err(error) => {
                problem.get_or_insert(error);
            }
        }
    }
    Err(problem.unwrap_or_else(|| "Learn to Fly 3 isn't installed in Steam.".into()))
}

/// Every folder that Steam installs games in.
fn libraries(steam_dir: &Path) -> Result<Vec<PathBuf>> {
    if !steam_dir.is_dir() {
        return Err(
            "Steam's folder was not found. Install Steam and open it once, \
                    then run this again."
                .into(),
        );
    }
    let mut libraries = vec![steam_dir.to_path_buf()];
    let path = steam_dir.join("steamapps/libraryfolders.vdf");
    if let Some(file) = read_vdf(&path)? {
        let Some(Vdf::Block(folders)) = file.get("libraryfolders") else {
            return Err(bad_file(&path, "\"libraryfolders\" is missing"));
        };
        let folders = folders.iter().filter_map(|(_, folder)| folder.text("path"));
        libraries.extend(folders.map(PathBuf::from));
    }
    Ok(libraries)
}

fn manifest_in(library: &Path) -> PathBuf {
    library.join(format!("steamapps/appmanifest_{GAME_ID}.acf"))
}

/// Returns `None` if Steam doesn't list the game in this library.
fn find_game_in(library: &Path) -> Result<Option<Game>> {
    let path = manifest_in(library);
    let Some(file) = read_vdf(&path)? else {
        return Ok(None);
    };
    let field = |key: &str| {
        file.get("AppState")
            .and_then(|manifest| manifest.text(key))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| bad_file(&path, format!("{key:?} is missing")))
    };

    // Check Steam's status, not folder size or download progress. Steam
    // reserves the full disk space up front, and its saved progress can be out
    // of date. Any flag we don't know to be harmless means it isn't ready.
    let flags: u32 = field("StateFlags")?
        .parse()
        .map_err(|_| bad_file(&path, "\"StateFlags\" is not a valid number"))?;
    let harmless = FULLY_INSTALLED | UPDATE_OPTIONAL | APP_RUNNING;
    let build_id = field("buildid")?;
    if flags & FULLY_INSTALLED == 0 || flags & !harmless != 0 || build_id == "0" {
        return Err("Steam hasn't finished downloading or updating Learn to Fly 3.".into());
    }

    // These become part of file paths, so make sure they can't lead elsewhere.
    if !build_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad_file(&path, "\"buildid\" is not a valid number"));
    }
    let folder = Path::new(field("installdir")?);
    let parts: Vec<_> = folder.components().collect();
    if !matches!(parts[..], [Component::Normal(_)]) {
        return Err(bad_file(&path, "\"installdir\" is not a folder name"));
    }

    let install_dir = library.join("steamapps/common").join(folder);
    if !install_dir.join(GAME_EXE).is_file() {
        return Err(format!(
            "Steam says Learn to Fly 3 is installed, but \"{GAME_EXE}\" is missing from {}. \
             In Steam, use \"Verify integrity of game files\", then run this again.",
            install_dir.display()
        ));
    }
    Ok(Some(Game {
        install_dir,
        build_id: build_id.to_owned(),
        manifest: path.clone(),
    }))
}

/// Finds the copy to back up before a change that could make Steam remove it.
/// Returns `None` if Steam doesn't have the game. Fails if there's a copy that
/// isn't ready, such as an unfinished update, because a backup of it might not
/// work.
pub fn game_to_back_up(steam_dir: &Path) -> Result<Option<Game>> {
    let problem = match find_game(steam_dir) {
        Ok(game) => return Ok(Some(game)),
        Err(problem) => problem,
    };
    for library in libraries(steam_dir)? {
        let manifest = manifest_in(&library);
        let listed = manifest
            .try_exists()
            .map_err(|error| failed("check", &manifest, error))?;
        if listed {
            return Err(format!(
                "Steam's copy of Learn to Fly 3 can't be backed up yet. {problem} Let Steam \
                 finish, or uninstall the game, then run this again."
            ));
        }
    }
    Ok(None)
}

/// How much of the game Steam has downloaded, from 0 to 100. Returns `None` if
/// the download hasn't started, or Steam is still writing the file.
fn download_progress(steam_dir: &Path) -> Option<u64> {
    libraries(steam_dir).ok()?.iter().find_map(|library| {
        let file = read_vdf(&manifest_in(library)).ok()??;
        let number = |key: &str| -> Option<u64> { file.get("AppState")?.text(key)?.parse().ok() };
        let total = number("BytesToDownload").filter(|total| *total > 0);
        Some(match (number("BytesDownloaded"), total) {
            (Some(done), Some(total)) => done.min(total).saturating_mul(100) / total,
            _ => 0,
        })
    })
}

// ---- Installing the game ----

/// How long to wait for Steam. Tests make this shorter.
pub struct Waits {
    pub between_checks: Duration,
    /// Checks without a download starting, before giving up.
    pub to_start: u32,
    /// Checks without any progress after that. Steam doesn't save its progress
    /// often, so this needs to be long.
    pub to_finish: u32,
    /// Checks with Steam closed. It can close for a moment to update itself.
    pub closed: u32,
}

pub const WAITS: Waits = Waits {
    between_checks: Duration::from_secs(1),
    to_start: 10 * 60,
    to_finish: 60 * 60,
    closed: 2 * 60,
};

/// Asks Steam to install the game, then waits until it's ready. Steam shows its
/// own window, where the user chooses a drive and agrees.
pub fn install_game(paths: &Paths, waits: &Waits) -> Result<Game> {
    paths.show(
        "      Steam will ask where to install the game. Press Install there.
      If you see a sign-in window first, sign in. If no install window
      opens, find Learn to Fly 3 in your Steam library and press Install.",
    );
    open_in_steam(paths, "install")?;
    let mut percent = None;
    let result = wait_for_game(paths, waits, &mut percent);
    if percent.is_some() {
        paths.end_progress();
    }
    result
}

/// `percent` is how much has been downloaded, once that's been shown.
fn wait_for_game(paths: &Paths, waits: &Waits, percent: &mut Option<u64>) -> Result<Game> {
    let mut was_offline = false;
    let (mut idle, mut closed) = (0, 0);
    loop {
        thread::sleep(waits.between_checks);
        let problem = match find_game(&paths.steam_dir) {
            Ok(game) => return Ok(game),
            Err(problem) => problem,
        };

        closed = if steam_is_running(paths)? {
            0
        } else {
            closed + 1
        };
        if closed >= waits.closed {
            return Err("Steam was closed before the game was installed. Run this again.".into());
        }

        let offline = is_offline(&paths.steam_dir);
        if offline != was_offline {
            if percent.take().is_some() {
                paths.end_progress();
            }
            if offline {
                paths.show(OFFLINE);
            } else {
                // Steam ignored the last request, because it was offline.
                paths.show("      Steam is online. Press Install in its window.");
                open_in_steam(paths, "install")?;
            }
            was_offline = offline;
            idle = 0;
        }

        let now = download_progress(&paths.steam_dir);
        match now {
            Some(done) if now != *percent => {
                paths.progress(&format!("Downloading the game: {done}%"));
                *percent = now;
                idle = 0;
            }
            _ => idle += 1,
        }
        let limit = match percent {
            None => waits.to_start,
            Some(_) => waits.to_finish,
        };
        if idle < limit {
            continue;
        }
        return Err(if offline {
            "Steam is still in Offline Mode, so it can't download the game. In Steam's \
             menu, choose Steam > Go Online, then run this again."
                .into()
        } else {
            format!(
                "{problem} Check Steam, then run this again. If the game isn't in your \
                 library, sign in on its store page and add it: \
                 https://store.steampowered.com/app/{GAME_ID}/"
            )
        });
    }
}

/// Without a connection, Steam's Install and Play buttons fail and don't say why.
const OFFLINE: &str = "      Steam is in Offline Mode, so it can't download the game. In
      Steam's menu, choose Steam > Go Online. Setup will then continue
      by itself.";

/// Whether the account that last signed in to Steam has it in Offline Mode.
/// Steam saves this as soon as the user goes online. The file has account
/// details, so nothing else in it is used or shown.
pub fn is_offline(steam_dir: &Path) -> bool {
    let Ok(Some(file)) = read_vdf(&steam_dir.join("config/loginusers.vdf")) else {
        return false;
    };
    let Some(Vdf::Block(users)) = file.get("users") else {
        return false;
    };
    let signed_in = |user: &Vdf| -> u64 {
        let time = user.text("timestamp").and_then(|time| time.parse().ok());
        time.unwrap_or_default()
    };
    users
        .iter()
        .max_by_key(|(_, user)| signed_in(user))
        .is_some_and(|(_, user)| user.text("WantsOfflineMode") == Some("1"))
}

/// Starts the game the same way as Steam's Play button.
pub fn start_game(paths: &Paths) -> Result<()> {
    // Don't open Steam while another copy of this program is changing it.
    let _lock = crate::lock(paths)?;
    open_in_steam(paths, "run")
}

fn open_in_steam(paths: &Paths, action: &str) -> Result<()> {
    // Naming the app makes sure this opens the Steam that Bridgeplay changed.
    run(Command::new(&paths.open)
        .arg("-a")
        .arg(&paths.steam_app)
        .arg(format!("steam://{action}/{GAME_ID}")))
    .map(|_| ())
    .map_err(|error| format!("Steam could not be opened. {error}"))
}

// ---- Closing Steam ----

/// Closes Steam and waits for it to finish. Steam saves its settings as it
/// closes, which would undo changes made while it's open.
pub fn quit_steam(paths: &Paths) -> Result<()> {
    if !steam_is_running(paths)? {
        return Ok(());
    }
    paths.show("      Closing Steam...");
    run(Command::new(&paths.open).args(["-g", "steam://exit"]))?;
    for _ in 0..60 {
        thread::sleep(Duration::from_secs(1));
        if !steam_is_running(paths)? {
            return Ok(());
        }
    }
    Err("Steam did not close. Choose Steam > Quit Steam, then run this again.".into())
}

/// Checks only this account's Steam. We can't close anyone else's.
pub fn steam_is_running(paths: &Paths) -> Result<bool> {
    let user = fs::metadata(&paths.steam_dir)
        .map_err(|error| failed("check", &paths.steam_dir, error))?
        .uid();
    let status = Command::new(&paths.pgrep)
        .args(["-x", "-U", &user.to_string(), "steam_osx"])
        .stdout(Stdio::null())
        .status();
    match status.map(|status| status.code()) {
        Ok(Some(0)) => Ok(true),
        Ok(Some(1)) => Ok(false),
        _ => Err("Could not check whether Steam is open.".into()),
    }
}

// ---- The setting that makes Steam act like it's on Windows ----

fn steam_dev_cfg(paths: &Paths) -> PathBuf {
    let client = "Steam.AppBundle/Steam/Contents/MacOS";
    paths.steam_dir.join(client).join("steam_dev.cfg")
}

/// Whether Steam is set to act like it's on Windows. Some guides use this to
/// download Windows games, but Bridgeplay needs Steam to know it's on a Mac.
pub fn forces_windows(paths: &Paths) -> Result<bool> {
    Ok(without_windows_setting(paths)?.is_some())
}

/// Returns steam_dev.cfg's original text, and its text without the line that
/// makes Steam act like it's on Windows. Returns `None` if that line isn't there.
fn without_windows_setting(paths: &Paths) -> Result<Option<(String, String)>> {
    let Some(original) = read_file(&steam_dev_cfg(paths))? else {
        return Ok(None);
    };
    let kept: String = original
        .split_inclusive('\n')
        .filter(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            words != ["@sSteamCmdForcePlatformType", "windows"]
        })
        .collect();
    Ok((kept != original).then_some((original, kept)))
}

/// Removes that line. Saves the original first.
pub fn stop_forcing_windows(paths: &Paths) -> Result<()> {
    let Some((original, kept)) = without_windows_setting(paths)? else {
        return Ok(());
    };
    let path = steam_dev_cfg(paths);
    let backup = paths.backups().join("steam_dev.cfg");
    if !backup.exists() {
        fs::create_dir_all(paths.backups())
            .and_then(|()| write_file(&backup, &original))
            .map_err(|error| failed("save", &backup, error))?;
    }
    if kept.trim().is_empty() {
        fs::remove_file(&path)
    } else {
        write_file(&path, &kept)
    }
    .map_err(|error| failed("change", &path, error))
}

/// Copies the game into our backups, in case Steam removes it. This uses an
/// APFS clone, which is instant and shares its disk space with the original.
pub fn back_up_game(game: &Game, paths: &Paths) -> Result<()> {
    let backup = paths.backups().join(format!("game-{}", game.build_id));
    if backup.exists() {
        return Ok(());
    }
    // Use a temporary name until it's finished, so a partial backup is never
    // mistaken for a complete one.
    let partial = paths.backups().join("game-partial");
    let _ = fs::remove_dir_all(&partial);
    let copy = |from: &Path| match from.file_name() {
        Some(name) => clone(from, &partial.join(name)),
        None => Err(io::ErrorKind::InvalidInput.into()),
    };
    let result = fs::create_dir_all(&partial)
        .and_then(|()| copy(&game.install_dir))
        .and_then(|()| copy(&game.manifest))
        .and_then(|()| fs::rename(&partial, &backup));
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result.map_err(|error| {
        let mut message = failed("back up", &game.install_dir, &error);
        if error.kind() == io::ErrorKind::CrossesDevices {
            message += ". The README explains what to do when the game is on another drive.";
        }
        message
    })
}

fn clone(from: &Path, to: &Path) -> io::Result<()> {
    unsafe extern "C" {
        fn clonefile(from: *const c_char, to: *const c_char, flags: u32) -> c_int;
    }
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings end in NUL and live until the call returns.
    match unsafe { clonefile(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

// ---- Steam's file format ----

/// The tool Steam uses to run a game, if one is set. "0" is the default for
/// games without their own.
pub fn chosen_tool(paths: &Paths, game_id: &str) -> Option<String> {
    let config = read_vdf(&paths.steam_dir.join("config/config.vdf")).ok()??;
    let keys = [
        "InstallConfigStore",
        "Software",
        "Valve",
        "Steam",
        "CompatToolMapping",
        game_id,
    ];
    keys.iter()
        .try_fold(&config, |block, key| block.get(key))?
        .text("name")
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// VDF, the text format Steam uses for its files. This supports only what
/// Steam writes: quoted keys, each with a quoted value or a `{ ... }` block.
#[derive(Debug, PartialEq)]
pub enum Vdf {
    Text(String),
    Block(Vec<(String, Vdf)>),
}

impl Vdf {
    /// Ignores case, because Steam is not consistent about it.
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        let Vdf::Block(entries) = self else {
            return None;
        };
        let entry = entries
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key));
        entry.map(|(_, value)| value)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Vdf::Text(text) => Some(text),
            Vdf::Block(_) => None,
        }
    }
}

pub fn parse_vdf(input: &str) -> Result<Vdf> {
    parse_block(&mut input.chars().peekable(), false)
}

fn parse_block(chars: &mut Peekable<Chars>, nested: bool) -> Result<Vdf> {
    let mut entries = Vec::new();
    loop {
        let key = match next_char(chars) {
            Some('"') => parse_text(chars)?,
            Some('}') if nested => return Ok(Vdf::Block(entries)),
            None if !nested => return Ok(Vdf::Block(entries)),
            None => return Err("the file ends too early".into()),
            Some(other) => return Err(format!("unexpected character {other:?}")),
        };
        let value = match next_char(chars) {
            Some('"') => Vdf::Text(parse_text(chars)?),
            Some('{') => parse_block(chars, true)?,
            _ => return Err(format!("{key:?} has no value")),
        };
        entries.push((key, value));
    }
}

/// Reads the rest of a quoted string, after its opening quote.
fn parse_text(chars: &mut Peekable<Chars>) -> Result<String> {
    let mut text = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Ok(text),
            '\\' => match chars.next() {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some(escaped @ ('"' | '\\')) => text.push(escaped),
                Some(other) => text.extend(['\\', other]),
                None => break,
            },
            _ => text.push(c),
        }
    }
    Err("a quoted value is not closed".into())
}

fn next_char(chars: &mut Peekable<Chars>) -> Option<char> {
    while chars.next_if(|c| c.is_whitespace()).is_some() {}
    chars.next()
}

/// Returns `None` if the file doesn't exist.
fn read_vdf(path: &Path) -> Result<Option<Vdf>> {
    read_file(path)?
        .map(|text| parse_vdf(&text).map_err(|reason| bad_file(path, reason)))
        .transpose()
}
