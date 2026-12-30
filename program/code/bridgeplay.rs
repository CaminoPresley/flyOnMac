//! Downloads Bridgeplay, checks it, and has it add itself and Wine to Steam.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use ct_codecs::{Base64, Decoder};
use ed25519_compact::{PublicKey, Signature};

use crate::steam::{GAME_ID, chosen_tool};
use crate::{Paths, Result, failed, read_file, run, write_file};

// To change the Bridgeplay version, update all three. Check that the new
// version still sets up a Mac that has never opened Bridgeplay's window:
// 0.7.82 refuses to, which is why this isn't the newest version.
const BRIDGEPLAY_URL: &str =
    "https://github.com/raymondchins/Bridgeplay/releases/download/v0.7.74/Bridgeplay.zip";
const BRIDGEPLAY_SHA256: &str = "066a1966b709e1b9c91742a073e7ffbd752d2be72e1ae24fee88a4e5fc189988";
pub const BRIDGEPLAY_VERSION: &str = "0.7.74";

/// Matches only apps signed with the Bridgeplay developer's Apple certificate.
const BRIDGEPLAY_SIGNATURE: &str = "=identifier \"com.bridgeplay.Bridgeplay\" \
    and anchor apple generic \
    and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
    and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
    and certificate leaf[subject.OU] = \"AF38EA29BA\"";

// Apple's graphics (the Game Porting Toolkit), packaged by Bridgeplay. This
// file changes with Bridgeplay's releases, so it has a signature instead of a
// fixed checksum.
const GRAPHICS_URL: &str = "https://github.com/raymondchins/Bridgeplay/releases/download/installer/Bridgeplay-Installer.zip";
const BRIDGEPLAY_PUBLIC_KEY: &str = "KrO6vVqAJozBSnfrLuyhBU/Kfhg8klI8ftl7CQ2sV98=";
const D3DMETAL: &str = "external/D3DMetal.framework";
/// The Windows half of Apple's graphics.
const FORWARDERS: [&str; 4] = ["d3d10.dll", "d3d11.dll", "d3d12.dll", "dxgi.dll"];

// ---- Checking what's set up ----

pub fn bridgeplay_is_set_up(paths: &Paths) -> bool {
    bridgeplay_problem(paths).is_none()
}

/// Checks that Steam loads Bridgeplay, that Steam's signature is valid, and
/// that the tool this game will use is ready. Returns the first problem.
pub fn bridgeplay_problem(paths: &Paths) -> Option<String> {
    steam_problem(paths)
        .or_else(|| rosetta_problem(paths))
        .or_else(
            || match chosen_tool(paths, GAME_ID).or_else(|| chosen_tool(paths, "0")) {
                Some(tool) => tool_problem(paths, &tool),
                None => Some("Steam has no default compatibility tool".into()),
            },
        )
}

/// Whether Bridgeplay fully loaded the last time Steam opened. After a Steam
/// update, everything can be in place, but Bridgeplay may not know that version of
/// Steam yet. Bridgeplay writes this file each time. Without it, we can't tell.
pub fn fully_loaded(paths: &Paths) -> bool {
    let file = paths.bridgeplay_data.join("health.json");
    let read = |name: &str| {
        run(Command::new("/usr/bin/plutil")
            .args(["-extract", name, "raw"])
            .arg(&file))
        .ok()
    };
    let number = |name: &str| read(name)?.trim().parse::<u32>().ok();
    let some_missing = |loaded: &str, all: &str| matches!((number(loaded), number(all)), (Some(loaded), Some(all)) if loaded < all);
    read("mode").is_none_or(|mode| mode.trim() == "active")
        && !some_missing("signatures_resolved", "signatures_required")
        && !some_missing("hooks_installed", "hooks_total")
}

/// A macOS update can remove Rosetta, which Bridgeplay's Wine needs.
fn rosetta_problem(paths: &Paths) -> Option<String> {
    (!paths.rosetta.exists()).then(|| "Apple's Rosetta isn't installed".into())
}

fn steam_problem(paths: &Paths) -> Option<String> {
    let contents = paths.steam_app.join("Contents");
    let dylib = contents.join("MacOS/notproton.dylib");
    if !dylib.is_file() {
        return Some("Bridgeplay isn't in the Steam app".into());
    }
    let loaded = run(Command::new("/usr/bin/plutil")
        .args(["-extract", "LSEnvironment.DYLD_INSERT_LIBRARIES", "raw"])
        .arg(contents.join("Info.plist")));
    if !loaded.is_ok_and(|loaded| Path::new(loaded.trim_end()) == dylib) {
        return Some("Steam isn't set to load Bridgeplay".into());
    }
    // Bridgeplay signs Steam last. If that was interrupted, everything else
    // can look right, but Steam may not open.
    run(Command::new(&paths.codesign)
        .arg("--verify")
        .arg(&paths.steam_app))
    .err()
    .map(|error| format!("Steam's signature isn't valid: {error}"))
}

/// The tool chosen for this game, if it isn't the default and can't be used.
/// Steam uses a game's own tool first, so setting up the default wouldn't help.
pub fn unusable_tool(paths: &Paths) -> Option<String> {
    let tool = chosen_tool(paths, GAME_ID)?;
    let is_default = chosen_tool(paths, "0").as_ref() == Some(&tool);
    (!is_default && tool_problem(paths, &tool).is_some()).then_some(tool)
}

pub fn tool_error(tool: &str) -> String {
    format!(
        "Steam is set to run Learn to Fly 3 with \"{tool}\", which isn't ready to use. \
         Turn that off in the game's Properties in Steam, quit Steam, then run \
         this again."
    )
}

/// Checks that Bridgeplay has the tool, and that its copy of Wine is there and
/// can reach Apple's graphics. These checks follow links, so they fail if the
/// graphics have moved.
fn tool_problem(paths: &Paths, tool: &str) -> Option<String> {
    let Some((build, flavor)) = listed_tool(paths, tool) else {
        return Some(format!("Bridgeplay doesn't have the tool \"{tool}\""));
    };
    let wine = paths
        .bridgeplay_data
        .join(format!("runners/crossover-{build}/CrossOver"));
    let can_run = |program: &str| is_program(&wine.join(program));
    // Bridgeplay chooses between these in the same way.
    let intel = can_run("lib/wine/x86_64-unix/wine")
        && (can_run("bin/wineserver") || can_run("bin/wineserver-x86"));
    let arm = flavor == "fex"
        && can_run("lib/wine/aarch64-unix/wine.app/Contents/MacOS/wine")
        && can_run("bin/wineserver-arm64");
    if !intel && !arm {
        return Some(format!("Wine is missing from {}", wine.display()));
    }
    let missing = [
        "notproton-backends/d3dmetal.enabled",
        "external/D3DMetal.framework",
        "external/libd3dshared.dylib",
        "wine/x86_64-windows/d3d11.dll",
    ]
    .map(|file| wine.join("lib").join(file))
    .into_iter()
    .find(|path| !path.exists());
    missing.map(|path| {
        // Bridgeplay's ARM64 tools never have these.
        if flavor == "fex" {
            return format!(
                "\"{tool}\" doesn't have Apple's graphics, so choose WineCX in Bridgeplay instead"
            );
        }
        format!("{} is missing", path.display())
    })
}

fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.mode() & 0o111 != 0)
}

/// Which copy of Wine a tool uses, and its kind, from Bridgeplay's list of its
/// tools. The copy doesn't always match the tool's name. This doesn't check Steam's
/// own folder, because Bridgeplay adds the listed tools there, or repairs them,
/// each time Steam opens. Like Bridgeplay, this skips lines that aren't complete.
fn listed_tool(paths: &Paths, tool: &str) -> Option<(String, String)> {
    let list = fs::read_to_string(paths.bridgeplay_data.join("tools")).ok()?;
    let is_name = |text: &str| {
        let allowed = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
        !text.is_empty() && text.chars().all(allowed)
    };
    list.lines().find_map(|line| {
        // Newer versions mark tools that they never choose by themselves.
        let line = line.strip_suffix("\topt-in").unwrap_or(line);
        let parts: Vec<_> = line.split('\t').collect();
        let [name, build, flavor @ ("fex" | "rosetta"), title] = parts[..] else {
            return None;
        };
        (name == tool && is_name(build) && !title.is_empty())
            .then(|| (build.to_owned(), flavor.to_owned()))
    })
}

// ---- This game's graphics settings ----

/// Bridgeplay's settings for this game: each name and value, and why it's there.
const GRAPHICS_SETTINGS: [(&str, &str, &str); 3] = [
    // This stops MoltenVK, which runs the game's Vulkan graphics on Macs, from
    // placing images in shared blocks of memory. On virtual Macs, the player
    // that the game is built on draws its background but none of its shapes
    // without this. An M5 Pro draws correctly either way, at the same speed.
    (
        "MVK_CONFIG_USE_MTLHEAP",
        "0",
        "Without this, the game can be blank on some Macs.",
    ),
    // The player draws shapes and text at whatever size the window is, so more
    // pixels make them sharper. Without this, each pixel is shown as a block of
    // four on a Retina display. On an M5 Pro, the frame rate stayed the same.
    (
        "RETINA",
        "1",
        "Sharper on a Retina display. 0 turns it off.",
    ),
    // If the first start doesn't end normally, such as with Steam's Stop button,
    // the game switches itself to DirectX 12, which crashes here. DirectX 11 only
    // shows a blue screen. With this option, it never switches. Bridgeplay adds it
    // after Steam's launch options, so it wins over a renderer chosen there.
    (
        "ARGS",
        "--vulkan",
        "The game's DirectX modes don't work on Macs. --opengl does.",
    ),
];

/// The user's own Bridgeplay settings for this game. Bridgeplay reads this each
/// time the game starts, and never changes it by itself.
fn game_settings(paths: &Paths) -> PathBuf {
    let folder = paths.bridgeplay_data.join("gamefixes");
    folder.join(format!("{GAME_ID}.conf"))
}

/// The settings that the user doesn't have, for this game or for every game.
/// Any value that Bridgeplay accepts counts, in case the user chose it.
fn missing_settings(paths: &Paths) -> Result<Vec<(&'static str, &'static str, &'static str)>> {
    let every_game = paths.bridgeplay_data.join("gamefixes/default.conf");
    let mut missing = GRAPHICS_SETTINGS.to_vec();
    for path in [game_settings(paths), every_game] {
        let text = read_file(&path)?.unwrap_or_default();
        for (name, value) in text.lines().filter_map(|line| line.trim().split_once('=')) {
            // Bridgeplay ignores a value with quotes.
            if value.contains(['"', '\'']) {
                continue;
            }
            let name = match (name, value) {
                ("RETINA" | "BRIDGEPLAY_RETINA", "0" | "1") => "RETINA",
                ("RETINA", _) => continue,
                _ => name,
            };
            missing.retain(|(setting, ..)| *setting != name);
        }
    }
    Ok(missing)
}

pub fn has_graphics_settings(paths: &Paths) -> Result<bool> {
    missing_settings(paths).map(|missing| missing.is_empty())
}

/// Adds the settings, and keeps everything else in the file. Steam can be open.
pub fn add_graphics_settings(paths: &Paths) -> Result<()> {
    let missing = missing_settings(paths)?;
    if missing.is_empty() {
        return Ok(());
    }
    let path = game_settings(paths);
    let mut text = read_file(&path)?.unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for (name, value, reason) in missing {
        text += &format!("# Added by flyOnMac. {reason}\n{name}={value}\n");
    }
    fs::create_dir_all(paths.bridgeplay_data.join("gamefixes"))
        .and_then(|()| write_file(&path, &text))
        .map_err(|error| failed("save", &path, error))
}

// ---- Downloading ----

/// Downloads Bridgeplay, checks it, then moves it into our libs folder.
pub fn install_bridgeplay(paths: &Paths) -> Result<()> {
    paths.show("      Downloading Bridgeplay (31 MB)...");
    install_download(&paths.bridgeplay_app(), |work| {
        let zip = work.join("Bridgeplay.zip");
        download(paths, BRIDGEPLAY_URL, &zip)?;
        let checksum = run(Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(&zip))?;
        if checksum.split_whitespace().next() != Some(BRIDGEPLAY_SHA256) {
            return Err(
                "The Bridgeplay download is damaged or has been changed, so it \
                        was not installed. Run this again to retry."
                    .into(),
            );
        }
        unzip(&zip, work)?;
        let app = work.join("Bridgeplay.app");
        check_signature(&app)?;
        Ok(app)
    })
}

/// Makes sure Apple's graphics are where Bridgeplay looks for them. Downloads
/// them into our libs folder and adds a link, unless there's already a folder
/// there, or a link to a good copy. justOnMac adds one like that.
pub fn install_graphics(paths: &Paths) -> Result<()> {
    let link = paths.bridgeplay_data.join("gptk");
    if link.exists() && (!link.is_symlink() || check_graphics(&link).is_ok()) {
        return Ok(());
    }

    let graphics = paths.program_dir.join("libs/gptk");
    if !graphics.exists() {
        paths.show("      Downloading Apple's graphics (47 MB)...");
        install_download(&graphics, |work| download_graphics(paths, work))?;
    }
    check_graphics(&graphics)?;

    // Replace any old link, because the folder it leads to may have moved.
    if link.is_symlink() {
        fs::remove_file(&link).map_err(|error| failed("replace", &link, error))?;
    }
    fs::create_dir_all(&paths.bridgeplay_data)
        .and_then(|()| symlink(&graphics, &link))
        .map_err(|error| failed("create", &link, error))
}

fn download_graphics(paths: &Paths, work: &Path) -> Result<PathBuf> {
    let zip = work.join("graphics.zip");
    let signature = work.join("graphics.zip.sig");
    for attempt in 1.. {
        download(paths, &format!("{GRAPHICS_URL}.sig"), &signature)?;
        download(paths, GRAPHICS_URL, &zip)?;
        let data = fs::read(&zip).map_err(|error| failed("read", &zip, error))?;
        let text = read_file(&signature)?.unwrap_or_default();
        match check_download(&data, &text) {
            Ok(()) => break,
            Err(error) if attempt == 3 => return Err(error),
            // Bridgeplay replaces these two files a few seconds apart, so they
            // may not match. Download both again.
            Err(_) => {
                paths.show("      The download didn't pass its check. Trying again...");
                let _ = fs::remove_file(&zip);
                let _ = fs::remove_file(&signature);
                thread::sleep(Duration::from_secs(10));
            }
        }
    }
    unzip(&zip, work)?;
    let graphics = work.join("Bridgeplay/gptk");
    check_graphics(&graphics)?;
    Ok(graphics)
}

/// Checks Bridgeplay's signature. This covers the whole download, including
/// Windows files that macOS can't check. `signature` is the text of its .sig
/// file: a base64 signature, then the download's size.
pub fn check_download(data: &[u8], signature: &str) -> Result<()> {
    let check = || {
        let mut parts = signature.split_whitespace();
        let (signature, size) = (parts.next()?, parts.next()?);
        if parts.next().is_some() || size.parse() != Ok(data.len()) {
            return None;
        }
        let key = Base64::decode_to_vec(BRIDGEPLAY_PUBLIC_KEY, None).ok()?;
        let key = PublicKey::from_slice(&key).ok()?;
        let signature = Base64::decode_to_vec(signature, None).ok()?;
        let signature = Signature::from_slice(&signature).ok()?;
        key.verify(data, &signature).ok()
    };
    check().ok_or_else(|| {
        "The download of Apple's graphics is damaged or has been changed, so it was \
         not installed. Run this again to retry."
            .into()
    })
}

/// Checks that Apple's license is included, Apple's Mac files are unmodified, and
/// the Windows files that Bridgeplay needs are there.
fn check_graphics(graphics: &Path) -> Result<()> {
    let signed_by_apple = |file: &str| {
        run(Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "-R=anchor apple"])
            .arg(graphics.join(file)))
        .is_ok()
    };
    if graphics.join("License.rtf").is_file()
        && signed_by_apple(D3DMETAL)
        && signed_by_apple("external/libd3dshared.dylib")
        && FORWARDERS
            .iter()
            .all(|file| graphics.join("wine/x86_64-windows").join(file).is_file())
    {
        return Ok(());
    }
    Err(format!(
        "Apple's graphics in {} did not pass their security check, so they were not \
         used. Delete that folder, then run this again.",
        graphics.display()
    ))
}

/// Gives `get` a temporary folder next to `target`, then moves what it returns
/// to `target`. A move is all or nothing, so it can't leave half an install.
fn install_download(target: &Path, get: impl FnOnce(&Path) -> Result<PathBuf>) -> Result<()> {
    let work = target.with_file_name("download");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|error| failed("create", &work, error))?;
    let result = get(&work).and_then(|downloaded| {
        fs::rename(&downloaded, target).map_err(|error| failed("install", target, error))
    });
    let _ = fs::remove_dir_all(&work);
    result
}

fn unzip(zip: &Path, folder: &Path) -> Result<()> {
    let mut ditto = Command::new("/usr/bin/ditto");
    run(ditto.args(["-x", "-k"]).arg(zip).arg(folder)).map(|_| ())
}

fn download(paths: &Paths, url: &str, file: &Path) -> Result<()> {
    for attempt in 1..=5 {
        if attempt > 1 {
            paths.show("      The download was interrupted. Trying again...");
            thread::sleep(Duration::from_secs(2));
        }
        // "--continue-at -" resumes from what the last attempt downloaded.
        let status = Command::new("/usr/bin/curl")
            .args(["--disable", "--fail", "--location", "--progress-bar"])
            .args(["--proto", "=https", "--proto-redir", "=https", "--http1.1"])
            .args(["--connect-timeout", "20"])
            .args(["--speed-limit", "1024", "--speed-time", "60"])
            .args(["--continue-at", "-", "--output"])
            .arg(file)
            .arg(url)
            .status()
            .map_err(|error| format!("Could not start the download: {error}"))?;
        if status.success() {
            return Ok(());
        }
        // 22, 33 and 36 can mean the server won't resume, so start again.
        if matches!(status.code(), Some(22 | 33 | 36)) {
            let _ = fs::remove_file(file);
        }
    }
    Err(
        "The download could not be finished. Check your internet connection, \
         then run this again."
            .into(),
    )
}

/// Checks that the app is unmodified, comes from Bridgeplay's developer and is
/// allowed by macOS. macOS won't do this itself, because files downloaded with
/// curl aren't marked as coming from the internet.
pub fn check_signature(app: &Path) -> Result<()> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "-R", BRIDGEPLAY_SIGNATURE])
        .arg(app))
    .and_then(|_| {
        run(Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute"])
            .arg(app))
    })
    .map(|_| ())
    .map_err(|error| {
        format!(
            "{} did not pass its security check, so it was not opened. \
             Delete it, then run this again. {error}",
            app.display()
        )
    })
}

/// The user accepts Rosetta's license when they approve the setup.
pub fn install_rosetta(paths: &Paths) -> Result<()> {
    if paths.rosetta.exists() {
        return Ok(());
    }
    paths.show("      Installing Apple's Rosetta...");
    run(Command::new("/usr/sbin/softwareupdate").args(["--install-rosetta", "--agree-to-license"]))
        .map(|_| ())
        .map_err(|error| {
            format!("Rosetta could not be installed. Run this again to retry. {error}")
        })
}

// ---- Setting up ----

/// Adds Bridgeplay to Steam, then installs Wine and makes it the default way to
/// run Windows games. Steam must be closed.
pub fn set_up_bridgeplay(paths: &Paths) -> Result<()> {
    paths.show("      Adding Bridgeplay to Steam...");
    add_to_steam(paths)?;

    paths.show("      Installing Wine (about 530 MB)...");
    let output = run_bridgeplay(paths, &["--setup-winecx"], "WineCX is set up.")?;
    if !output.contains("Game Porting Toolkit linked") {
        return Err(format!(
            "Bridgeplay couldn't use Apple's graphics. Delete {}, then run this again.",
            paths.bridgeplay_data.join("gptk").display()
        ));
    }
    // Setup can change the default tool, but not one chosen for this game.
    if let Some(tool) = unusable_tool(paths) {
        return Err(tool_error(&tool));
    }
    if let Some(problem) = bridgeplay_problem(paths) {
        return Err(format!(
            "Bridgeplay finished, but it still isn't ready: {problem}. Run this again to retry."
        ));
    }
    Ok(())
}

fn add_to_steam(paths: &Paths) -> Result<()> {
    // With "--unattended", Bridgeplay stops if Steam has been opened again,
    // instead of closing it.
    let install = ["--install-into-steam", "--unattended"];
    // Wait up to about ten minutes for permission.
    for attempt in 1..=200 {
        let error = match run_bridgeplay(paths, &install, "installed into Steam.") {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        // Bridgeplay can update itself, and newer versions sometimes need their
        // own window for this. An older one won't replace what a newer one added.
        let copy = if error.contains("Status page") {
            paths.bridgeplay_app().display().to_string()
        } else if error.contains("Installation is blocked") {
            "the newest copy of Bridgeplay on this Mac, which may be in your Applications folder"
                .into()
        } else {
            String::new()
        };
        if !copy.is_empty() {
            let problem = bridgeplay_problem(paths)
                .map(|problem| format!(" What isn't ready: {problem}."))
                .unwrap_or_default();
            return Err(format!(
                "Bridgeplay can't change Steam from here. Open {copy}. Follow its Status \
                 page until Steam is ready, quit Steam, then run this again.{problem} \
                 Bridgeplay said: {error}"
            ));
        }
        if !error.contains("App Management") {
            return Err(error);
        }
        if attempt == 1 {
            paths.show(
                "      macOS needs your permission. In the settings window, turn on
      Bridgeplay under App Management. If it's already on, turn it
      off and on again. Setup will then continue by itself.",
            );
            run(Command::new(&paths.open).arg(
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension\
                 ?Privacy_AppBundles",
            ))?;
        }
        thread::sleep(Duration::from_secs(3));
    }
    Err("Bridgeplay still doesn't have permission to change Steam. \
         Run this again when you're ready."
        .into())
}

/// Runs one of Bridgeplay's setup commands and returns what it prints.
/// `finished` is what it prints when it succeeds.
fn run_bridgeplay(paths: &Paths, command: &[&str], finished: &str) -> Result<String> {
    let logs = paths.program_dir.join("logs");
    let (output, errors) = (logs.join("output.txt"), logs.join("errors.txt"));
    fs::create_dir_all(&logs)
        .and_then(|()| fs::write(&output, ""))
        .and_then(|()| fs::write(&errors, ""))
        .map_err(|error| failed("write to", &logs, error))?;
    // Bridgeplay may be partway through writing a character, so don't require
    // valid text.
    let read = |path| String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned();

    // Using "open" means macOS asks for permission for Bridgeplay, not for
    // Terminal. "open" doesn't report whether the command worked, so check
    // what it printed instead.
    let mut open = Command::new(&paths.open)
        .args(["-W", "-n", "-g", "--stdout"])
        .arg(&output)
        .arg("--stderr")
        .arg(&errors)
        .arg(paths.bridgeplay_app())
        .arg("--args")
        .args(command)
        // Newer versions translate one of the messages that we look for.
        .args(["-AppleLanguages", "(en)"])
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not open Bridgeplay: {error}"))?;
    let mut shown = String::new();
    loop {
        let closed = open
            .try_wait()
            .map_err(|error| format!("Could not wait for Bridgeplay: {error}"))?
            .is_some();
        let text = read(&output);
        // Keep updating one line, because downloads print a lot of progress.
        let latest = text.lines().last().unwrap_or_default();
        if latest != shown {
            paths.progress(latest);
            shown = latest.to_owned();
        }
        if closed {
            if !shown.is_empty() {
                paths.end_progress();
            }
            if text.lines().any(|line| line.ends_with(finished)) {
                return Ok(text);
            }
            // If Bridgeplay didn't open at all, only "open" knows why.
            let mut open_error = String::new();
            if let Some(mut stderr) = open.stderr.take() {
                let _ = stderr.read_to_string(&mut open_error);
            }
            let error = read(&errors) + &open_error;
            return Err(format!("Bridgeplay could not finish. {}", error.trim()));
        }
        thread::sleep(Duration::from_millis(500));
    }
}
