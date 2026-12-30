//! Sets up the Windows version of Learn to Fly 3 to run in Steam on this Mac.
//!
//! Bridgeplay does the actual work of running the game. It adds Wine to Mac
//! Steam, so Steam's own Install and Play buttons work for Windows games. This
//! program sets up Bridgeplay, then has Steam install the game.

mod bridgeplay;
mod steam;

use std::fmt::Display;
use std::fs::File;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

pub use bridgeplay::*;
pub use steam::*;

/// Errors are messages to show the user.
pub type Result<T> = std::result::Result<T, String>;

/// Everything setup uses outside its own code, so tests can replace it.
pub struct Paths {
    /// Whether this Mac has Apple Silicon, instead of an Intel processor.
    pub apple_silicon: bool,
    /// This Mac's macOS version, such as "26.6.2".
    pub macos: String,
    /// Steam's data folder.
    pub steam_dir: PathBuf,
    pub steam_app: PathBuf,
    /// Bridgeplay's data folder. Its location can't be changed.
    pub bridgeplay_data: PathBuf,
    /// Our program folder. Everything we download or save goes in here.
    pub program_dir: PathBuf,
    /// The macOS tools that open apps, check whether they're running, and
    /// check Steam's signature.
    pub open: PathBuf,
    pub pgrep: PathBuf,
    pub codesign: PathBuf,
    /// Exists if Apple's Rosetta is installed.
    pub rosetta: PathBuf,
    /// Shows messages in the app's window, instead of printing them.
    pub window: Option<fn(Message)>,
}

/// What setup tells the user as it runs.
pub enum Message<'a> {
    /// What it's doing now.
    Status(&'a str),
    /// How far along that is. Each one replaces the last.
    Progress(&'a str),
}

impl Paths {
    pub fn for_this_mac() -> Result<Self> {
        let home = env::home_dir().ok_or("Your home folder could not be found.")?;
        let support = home.join("Library/Application Support");
        let program_dir = env::current_exe()
            .and_then(fs::canonicalize)
            .ok()
            .and_then(|exe| program_dir_for(&exe, &home))
            .ok_or("The folder that flyOnMac is in could not be found.")?;
        // This program can't just check which version of itself is running,
        // because Apple Silicon Macs can run the Intel version. Intel Macs
        // don't have this setting, so checking it fails.
        let apple_silicon = run(Command::new("/usr/sbin/sysctl").args(["-n", "hw.optional.arm64"]))
            .is_ok_and(|value| value.trim() == "1");
        let macos = run(Command::new("/usr/bin/sw_vers").arg("-productVersion"))?;
        Ok(Self {
            apple_silicon,
            macos: macos.trim().to_owned(),
            steam_dir: support.join("Steam"),
            steam_app: steam_app(),
            bridgeplay_data: support.join("bridgeplay"),
            program_dir,
            open: "/usr/bin/open".into(),
            pgrep: "/usr/bin/pgrep".into(),
            codesign: "/usr/bin/codesign".into(),
            rosetta: "/Library/Apple/usr/libexec/oah/libRosettaRuntime".into(),
            window: None,
        })
    }

    pub fn bridgeplay_app(&self) -> PathBuf {
        self.program_dir.join("libs/Bridgeplay.app")
    }

    /// Where files are saved before we change them.
    pub fn backups(&self) -> PathBuf {
        self.program_dir.join("backups")
    }

    /// Messages can use more than one line. Spaces at the start of a line are
    /// only for Terminal.
    fn show(&self, message: &str) {
        match self.window {
            Some(show) => {
                let words: Vec<_> = message.split_whitespace().collect();
                show(Message::Status(&words.join(" ")));
            }
            None => println!("{message}"),
        }
    }

    /// Replaces the last progress message. In Terminal, call `end_progress`
    /// before printing anything else.
    fn progress(&self, message: &str) {
        match self.window {
            Some(show) => show(Message::Progress(message)),
            None => {
                print!("\r\x1b[2K      {message}");
                let _ = io::stdout().flush();
            }
        }
    }

    fn end_progress(&self) {
        if self.window.is_none() {
            println!();
        }
    }
}

/// The copy of Steam that Bridgeplay changes. The user can choose another one in
/// Bridgeplay's window.
fn steam_app() -> PathBuf {
    run(Command::new("/usr/bin/defaults").args([
        "read",
        "com.bridgeplay.Bridgeplay",
        "steamAppPath",
    ]))
    .map(|path| PathBuf::from(path.trim_end()))
    .ok()
    .filter(|path| path.is_dir())
    .unwrap_or_else(|| "/Applications/Steam.app".into())
}

/// Chooses where this program saves files. In the project, that's the program
/// folder next to run/. Otherwise, it's a program folder next to this program
/// if it has already used one, so it can be moved. If not, it's in the user's
/// home folder. It can't always be next to this program, because macOS can run
/// a downloaded app from a temporary folder that can't be changed.
pub fn program_dir_for(exe: &Path, home: &Path) -> Option<PathBuf> {
    // If this is the app, use the folder that the whole app is in.
    let app = exe
        .ancestors()
        .find(|path| path.extension().is_some_and(|end| end == "app"));
    let folder = app.unwrap_or(exe).parent()?;
    if folder.ends_with("run") {
        let project = folder.with_file_name("program");
        if project.is_dir() {
            return Some(project);
        }
    }
    let next_to_this = folder.join("program");
    if next_to_this.join(".lock").exists() {
        return Some(next_to_this);
    }
    Some(home.join("flyOnMac/program"))
}

/// Checks that Bridgeplay supports this Mac. Only this check depends on the
/// Mac, because flyOnMac itself also works on Intel Macs and older versions of
/// macOS.
pub fn check_mac(paths: &Paths) -> Result<()> {
    if !paths.apple_silicon {
        return Err("\
This Mac has an Intel processor. Bridgeplay, which runs the game, needs Apple
Silicon, so updating macOS won't help. Nothing was changed.

Many Intel Macs can run the game in Windows instead, with Apple's Boot Camp.
flyOnMac can't set that up. https://support.apple.com/102622"
            .into());
    }
    let version = paths.macos.split('.').next();
    let version: u32 = version
        .and_then(|version| version.parse().ok())
        .ok_or_else(|| format!("Could not understand the macOS version {:?}.", paths.macos))?;
    if version < 26 {
        return Err(format!(
            "\
This Mac has macOS {}. Bridgeplay, which runs the game, needs macOS 26 or
later. Nothing was changed.

Update macOS for free in Software Update, then run this again.
https://support.apple.com/122867",
            paths.macos
        ));
    }
    Ok(())
}

/// What setup still has to do.
struct Needs {
    bridgeplay: bool,
    /// Steam is set to act like it's on Windows, which Bridgeplay doesn't support.
    windows_setting: bool,
    graphics_settings: bool,
    game: bool,
}

/// Sets up anything that's missing. Before downloading or changing anything,
/// gives `approve` a list of the changes.
pub fn install(
    paths: &Paths,
    waits: &Waits,
    approve: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    // Do this first, so nothing is created on a Mac that isn't supported.
    check_mac(paths)?;

    // Keep this until setup finishes, so another copy of this program can't
    // act on old checks or open Steam while it's being changed.
    let _lock = lock(paths)?;

    paths.show("[1/3] Checking Steam...");
    if !paths.steam_app.is_dir() || !paths.steam_dir.is_dir() {
        return Err(
            "Steam isn't ready. Install it in the Applications folder, open it, \
                    sign in, then run this again. https://store.steampowered.com/about/"
                .into(),
        );
    }
    if let Some(tool) = unusable_tool(paths) {
        return Err(tool_error(&tool));
    }

    let windows_setting = forces_windows(paths)?;
    if windows_setting {
        // Find out now if the game can't be backed up, before changing anything.
        games_to_back_up(&paths.steam_dir)?;
    }
    let needs = Needs {
        bridgeplay: !bridgeplay_is_set_up(paths),
        windows_setting,
        graphics_settings: !has_graphics_settings(paths)?,
        game: find_game(&paths.steam_dir).is_err(),
    };
    if !(needs.bridgeplay || needs.windows_setting || needs.graphics_settings || needs.game) {
        paths.show("      Everything is already set up");
        return Ok(());
    }
    approve(&changes(paths, &needs))?;

    if needs.bridgeplay || needs.windows_setting {
        prepare_steam(paths, &needs)?;
    } else {
        paths.show("[2/3] Bridgeplay is already set up");
    }
    if needs.graphics_settings {
        add_graphics_settings(paths)?;
        paths.show("      Added the game's graphics settings");
    }

    // Check again, because closing Steam can change this.
    match find_game(&paths.steam_dir) {
        Ok(game) => paths.show(&format!(
            "[3/3] The game is installed (build {})",
            game.build_id
        )),
        Err(_) => {
            paths.show("[3/3] Installing Learn to Fly 3...");
            let game = install_game(paths, waits)?;
            paths.show(&format!("      Installed build {}", game.build_id));
        }
    }
    Ok(())
}

/// Sets up everything that Steam has to be closed for.
fn prepare_steam(paths: &Paths, needs: &Needs) -> Result<()> {
    paths.show("[2/3] Setting up Bridgeplay...");
    if needs.bridgeplay {
        let app = paths.bridgeplay_app();
        if !app.exists() {
            install_bridgeplay(paths)?;
        }
        check_signature(&app)?;
        install_graphics(paths)?;
        install_rosetta(paths)?;
    }
    quit_steam(paths)?;
    let games = if needs.windows_setting {
        games_to_back_up(&paths.steam_dir)?
    } else {
        Vec::new()
    };
    for game in &games {
        back_up_game(game, paths)?;
    }
    if !games.is_empty() {
        paths.show("      Backed up the game (uses almost no extra space)");
    }
    if needs.bridgeplay {
        set_up_bridgeplay(paths)?;
    }
    if needs.windows_setting {
        // Without this setting or a working Bridgeplay, Steam could remove
        // Windows games. Steam must also be closed, because it only reads the
        // setting when it opens.
        if steam_is_running(paths)? {
            return Err("Steam was opened during setup. Quit it, then run this again.".into());
        }
        if !bridgeplay_is_set_up(paths) {
            return Err("Bridgeplay stopped working during setup. Run this again.".into());
        }
        stop_forcing_windows(paths)?;
        paths.show("      Removed the setting that makes Steam act like it's on Windows");
    }
    Ok(())
}

/// Lists what setup changes. In each item, every line after the first starts
/// with two spaces.
fn changes(paths: &Paths, needs: &Needs) -> String {
    let mut changes = Vec::new();
    if needs.bridgeplay || needs.windows_setting {
        changes.push("- Close Steam. Finish any other Steam downloads and games first.".to_owned());
    }
    if needs.bridgeplay {
        let license = paths.bridgeplay_data.join("gptk/License.rtf");
        changes.push(format!(
            "\
- Add Bridgeplay {BRIDGEPLAY_VERSION} to your Steam app, or repair it, and re-sign
  Steam. This replaces Valve's signature and removes a macOS security
  protection. Valve doesn't support this, and it may break the Steam
  Subscriber Agreement.
- Make Bridgeplay's Wine the default for every Windows game in Steam that
  doesn't have its own compatibility tool.
- Possibly reset Steam's Accessibility and Input Monitoring permissions. If
  you use Steam's overlay or controller settings, macOS may ask again.
- Download up to 610 MB, including Wine and Apple's Game Porting Toolkit.
  Apple's license allows developing, testing or evaluating games. It's
  unclear whether that covers playing them. Bridgeplay explains this here:
  https://github.com/raymondchins/Bridgeplay/blob/v0.7.74/docs/GPTK-LICENSE.md
  Apple's license will be saved here. Only continue if you accept it:
  {license}",
            license = license.display()
        ));
        if !paths.rosetta.exists() {
            changes.push(
                "\
- Install Apple's Rosetta. Only continue if you've read and accept its
  license, which is listed here: https://www.apple.com/legal/sla/"
                    .into(),
            );
        }
    }
    if needs.windows_setting {
        changes.push(
            "\
- Steam is set to act like it's on Windows. Save a copy of that setting,
  then remove it. If you used it to download another Windows game, back
  that game up first."
                .into(),
        );
    }
    if needs.graphics_settings {
        changes.push(
            "\
- Add graphics settings to Bridgeplay, only for Learn to Fly 3. They make it
  sharper on a Retina display, stop it being blank on some Macs, and always
  use Vulkan, because its DirectX modes don't work on Macs. If you've chosen
  any of them yourself, yours are kept."
                .into(),
        );
    }
    if needs.game {
        changes.push(
            "\
- Open Steam and ask it to install Learn to Fly 3, about 200 MB. You choose
  where in Steam's own window."
                .into(),
        );
    }
    changes.join("\n")
}

/// Lists the changes in Terminal, and continues only if the user types "y".
pub fn ask_for_approval(changes: &str, is_terminal: bool, input: &mut impl BufRead) -> Result<()> {
    if !is_terminal {
        return Err("Setup needs your approval. Run flyOnMac in Terminal.".into());
    }
    print!(
        "
Before you continue, setup will:

{changes}

The README explains how to undo this.

Type y and press Return to continue: "
    );
    let _ = io::stdout().flush();
    let mut answer = String::new();
    let _ = input.read_line(&mut answer);
    match answer.trim() {
        "y" | "Y" => Ok(()),
        _ => Err("You didn't approve the setup, so nothing was changed.".into()),
    }
}

/// What to tell the user when everything is ready.
pub fn ready_message(paths: &Paths) -> String {
    let mut message = "To play, open Steam and press Play on Learn to Fly 3. \
                       The first start can take a few minutes, and the game can open \
                       behind Steam's window."
        .to_owned();
    if !fully_loaded(paths) {
        message += "\n\nBridgeplay didn't fully load the last time Steam opened, which can \
                    happen after a Steam update. If the game doesn't start, quit Steam and open \
                    it again. If that doesn't help, open Bridgeplay, choose Check for Updates, \
                    then follow its Status page.";
    }
    message
}

/// Describes what's set up and what isn't, without changing anything or asking
/// Steam to do anything.
pub fn status(paths: &Paths) -> String {
    let yes_or = |ok: bool, problem: &str| if ok { "yes".into() } else { problem.to_owned() };
    let first_line = |error: String| error.replace('\n', " ");
    [
        (
            "Supported Mac",
            check_mac(paths).map_or_else(first_line, |()| format!("yes, macOS {}", paths.macos)),
        ),
        (
            "Steam installed",
            yes_or(paths.steam_app.is_dir() && paths.steam_dir.is_dir(), "no"),
        ),
        (
            "Steam can go online",
            yes_or(!is_offline(&paths.steam_dir), "no, it's in Offline Mode"),
        ),
        (
            "Steam acts like a Mac",
            forces_windows(paths).map_or_else(first_line, |forced| {
                yes_or(!forced, "no, steam_dev.cfg makes it act like Windows")
            }),
        ),
        (
            "Bridgeplay ready",
            bridgeplay_problem(paths).map_or("yes".into(), |problem| format!("no, {problem}")),
        ),
        (
            "Bridgeplay fully loaded",
            if paths.bridgeplay_data.join("health.json").exists() {
                yes_or(
                    fully_loaded(paths),
                    "no, not the last time Steam opened. A Steam update can cause this",
                )
            } else {
                "not known until Steam opens with it".into()
            },
        ),
        (
            "Graphics settings added",
            has_graphics_settings(paths).map_or_else(first_line, |added| yes_or(added, "no")),
        ),
        (
            "Game installed",
            find_game(&paths.steam_dir)
                .map_or_else(first_line, |game| format!("yes, build {}", game.build_id)),
        ),
    ]
    .map(|(name, value)| format!("{name}: {value}"))
    .join("\n")
}

/// Keeps other copies of this program from making changes until it's dropped.
pub struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the file isn't always enough. Another program that's just
        // starting can briefly share it, which would keep it locked.
        let _ = self.0.unlock();
    }
}

/// Stops two copies of this program from making changes at the same time.
pub fn lock(paths: &Paths) -> Result<Lock> {
    let path = paths.program_dir.join(".lock");
    // A downloaded copy doesn't have a program folder until its first run.
    let file = fs::create_dir_all(&paths.program_dir)
        .and_then(|()| File::create(&path))
        .map_err(|error| failed("create", &path, error))?;
    file.try_lock()
        .map_err(|_| "flyOnMac is already running. Let it finish first.")?;
    Ok(Lock(file))
}

// ---- Helpers ----

/// Returns `None` if the file doesn't exist.
fn read_file(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed("read", path, error)),
    }
}

/// Writes a new file, then swaps it into place, so being interrupted can't
/// leave `path` half-written.
fn write_file(path: &Path, text: &str) -> io::Result<()> {
    let partial = path.with_extension("partial");
    fs::write(&partial, text)?;
    fs::rename(&partial, path)
}

/// Runs a command and returns what it prints, or its error message.
fn run(command: &mut Command) -> Result<String> {
    let output = command
        .output()
        .map_err(|error| format!("Could not run {:?}: {error}", command.get_program()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn failed(action: &str, path: &Path, error: impl Display) -> String {
    format!("Could not {action} {}: {error}", path.display())
}

fn bad_file(path: &Path, reason: impl Display) -> String {
    format!("Could not understand {}: {reason}", path.display())
}
