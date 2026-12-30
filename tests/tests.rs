//! These tests use temporary folders, never the real Steam or program folder.
//! They replace `open` and `pgrep` with scripts, so they can't open, close or
//! change any real apps. They never run the real program. The installer's
//! tests replace its download, so they never use the internet.

use std::cell::RefCell;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use std::{env, fs, thread};

use fly_on_mac::*;

const TOOL: &str = "bridgeplay-proton-winecx-11.17";
const FORCE_WINDOWS: &str = "@sSteamCmdForcePlatformType windows\n";

/// Records what it's asked to open. Closes the fake Steam, and acts like
/// Bridgeplay's setup commands. Their arguments are:
/// -W -n -g --stdout <5> --stderr <7> <app> --args <10>
const FAKE_OPEN: &str = r#"
cd "$(dirname "$0")"
echo "$*" >> opened
case "$*" in
*steam://exit) rm -f steam-is-open ;;
*steam://install/589870)
    touch steam-is-open
    if [ -e on-install ]; then sh ./on-install; fi ;;
*"--install-into-steam --unattended -AppleLanguages (en)")
    if [ -e needs-permission ]; then
        rm needs-permission
        echo "Allow your terminal app in Settings > App Management." >> "$7"
    elif [ -e cannot-open ]; then
        echo "The application cannot be opened." >&2
        exit 1
    elif [ -e only-in-its-window ]; then
        echo "Open Bridgeplay and install from the Status page." >> "$7"
    elif [ -e newer-in-steam ]; then
        echo "Installation is blocked. Use the Bridgeplay app that installed this build." >> "$7"
    elif [ -e install-fails ]; then
        echo "The disk is full." >> "$7"
    else
        # The last character of the first line is cut off.
        printf 'Downloading \302\nBridgeplay 0.7.71 (88) installed into Steam.\n' >> "$5"
    fi ;;
*"--setup-winecx -AppleLanguages (en)")
    [ -e no-graphics ] || echo "Game Porting Toolkit linked from here." >> "$5"
    [ ! -e new-config ] || mv new-config "Library/Application Support/Steam/config/config.vdf"
    touch Steam.app/Contents/MacOS/notproton.dylib
    echo "WineCX is set up." >> "$5" ;;
esac
"#;

/// A temporary home folder that also holds a fake project. Deleted when dropped.
struct FakeMac {
    home: PathBuf,
    paths: Paths,
}

impl FakeMac {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let home = env::temp_dir().join(format!("fly-on-mac-test-{}-{id}", process::id()));
        let paths = Paths {
            apple_silicon: true,
            macos: "26.0".into(),
            steam_dir: home.join("Library/Application Support/Steam"),
            steam_app: home.join("Steam.app"),
            bridgeplay_data: home.join("Library/Application Support/bridgeplay"),
            program_dir: home.join("program"),
            open: home.join("open"),
            pgrep: home.join("pgrep"),
            codesign: home.join("codesign"),
            rosetta: home.join("rosetta"),
            window: None,
        };
        fs::create_dir_all(&paths.steam_dir).unwrap();
        fs::create_dir_all(&paths.program_dir).unwrap();
        write(&paths.rosetta, "");
        write_script(&paths.open, FAKE_OPEN);
        write_script(
            &paths.pgrep,
            r#"cd "$(dirname "$0")"; echo >> checks; [ -e steam-is-open ]"#,
        );
        write_script(
            &paths.codesign,
            r#"[ ! -e "$(dirname "$0")/broken-signature" ]"#,
        );
        Self { home, paths }
    }

    /// Everything the program has opened, one per line.
    fn opened(&self) -> String {
        fs::read_to_string(self.home.join("opened")).unwrap_or_default()
    }

    /// Turns on one of the situations that `FAKE_OPEN` and `pgrep` look for.
    fn turn_on(&self, name: &str) {
        write(&self.home.join(name), "");
    }

    fn steam(&self) -> &Path {
        &self.paths.steam_dir
    }

    fn dev_cfg(&self) -> PathBuf {
        let client = "Steam.AppBundle/Steam/Contents/MacOS";
        self.steam().join(client).join("steam_dev.cfg")
    }

    fn list_libraries(&self, libraries: &[&Path]) {
        let folders: String = libraries
            .iter()
            .map(|path| format!("\"0\" {{ \"path\" \"{}\" }}\n", path.display()))
            .collect();
        write(
            &self.steam().join("steamapps/libraryfolders.vdf"),
            &format!("\"libraryfolders\" {{ {folders} }}"),
        );
    }

    fn set_up_bridgeplay(&self) {
        let contents = self.paths.steam_app.join("Contents");
        write(&self.dylib(), "");
        self.load_into_steam(&self.dylib());
        write(&contents.join("MacOS/steam_osx"), "");
        self.install_tool(TOOL);
        self.set_tools(&[("0", TOOL)]);
        write(
            &self.game_settings(),
            "MVK_CONFIG_USE_MTLHEAP=0\nRETINA=1\nARGS=--vulkan\n",
        );
    }

    /// Sets the library that Steam loads when it opens.
    fn load_into_steam(&self, library: &Path) {
        let plist = format!(
            r#"<?xml version="1.0"?><plist version="1.0"><dict><key>LSEnvironment</key><dict>
            <key>DYLD_INSERT_LIBRARIES</key><string>{}</string></dict></dict></plist>"#,
            library.display()
        );
        write(&self.paths.steam_app.join("Contents/Info.plist"), &plist);
    }

    fn install_tool(&self, tool: &str) {
        for file in self.tool_files(tool) {
            write_script(&file, "");
        }
        let list = fs::read_to_string(self.tool_list()).unwrap_or_default();
        let line = format!("{tool}\t{}\trosetta\tWineCX (D3DMetal)\n", build_of(tool));
        write(&self.tool_list(), &(list + &line));
    }

    /// Bridgeplay's settings for this game.
    fn game_settings(&self) -> PathBuf {
        self.paths.bridgeplay_data.join("gamefixes/589870.conf")
    }

    /// Bridgeplay's list of its tools.
    fn tool_list(&self) -> PathBuf {
        self.paths.bridgeplay_data.join("tools")
    }

    /// Every file a tool needs.
    fn tool_files(&self, tool: &str) -> [PathBuf; 6] {
        let build = build_of(tool);
        let folder = format!("runners/crossover-{build}/CrossOver");
        let folder = self.paths.bridgeplay_data.join(folder);
        let wine = folder.join("lib");
        [
            wine.join("wine/x86_64-unix/wine"),
            wine.join("notproton-backends/d3dmetal.enabled"),
            wine.join("external/D3DMetal.framework/D3DMetal"),
            wine.join("external/libd3dshared.dylib"),
            wine.join("wine/x86_64-windows/d3d11.dll"),
            folder.join("bin/wineserver"),
        ]
    }

    /// Sets Steam's tools, as pairs of game IDs and tool names.
    fn set_tools(&self, tools: &[(&str, &str)]) {
        let tools: String = tools
            .iter()
            .map(|(id, tool)| format!(r#""{id}" {{ "name" "{tool}" "priority" "75" }} "#))
            .collect();
        write(
            &self.steam().join("config/config.vdf"),
            &format!(
                r#""InstallConfigStore" {{ "Software" {{ "Valve" {{ "Steam" {{
                "CompatToolMapping" {{ {tools} }} }} }} }} }}"#
            ),
        );
    }

    /// Everything saved in the program folder, except the lock file.
    fn saved(&self) -> Vec<String> {
        let files = fs::read_dir(&self.paths.program_dir).unwrap();
        files
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != ".lock")
            .collect()
    }

    /// Where Bridgeplay looks for Apple's graphics.
    fn graphics(&self) -> PathBuf {
        let data = &self.paths.bridgeplay_data;
        data.join("gptk/external/D3DMetal.framework")
    }

    fn dylib(&self) -> PathBuf {
        self.paths.steam_app.join("Contents/MacOS/notproton.dylib")
    }
}

impl Drop for FakeMac {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The copy of Wine that a tool uses. As in Bridgeplay, the name of the older
/// tool doesn't include all of it.
fn build_of(tool: &str) -> &str {
    match tool.strip_prefix("bridgeplay-proton-").unwrap() {
        "winecx" => "winecx-11.15",
        build => build,
    }
}

fn write_script(path: &Path, script: &str) {
    write(path, &format!("#!/bin/sh\n{script}\n"));
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn approval_is_not_needed(_: &str) -> Result<()> {
    panic!("asked for approval")
}

fn manifest(library: &Path) -> PathBuf {
    library.join("steamapps/appmanifest_589870.acf")
}

fn game_dir(library: &Path) -> PathBuf {
    library.join("steamapps/common/Learn to Fly 3")
}

fn write_manifest(library: &Path, flags: u32, build_id: &str) {
    write(
        &manifest(library),
        &format!(
            r#""AppState" {{ "appid" "589870" "StateFlags" "{flags}"
            "installdir" "Learn to Fly 3" "buildid" "{build_id}" }}"#
        ),
    );
}

fn add_game(library: &Path) {
    write_manifest(library, 4, "27766527");
    write(&game_dir(library).join("Learn to Fly 3.exe"), "");
}

#[track_caller]
fn assert_error<T: std::fmt::Debug>(result: Result<T>, expected: &str) {
    let error = result.unwrap_err();
    assert!(error.contains(expected), "{error}");
}

// ---- Checking the Mac ----

#[test]
fn supports_only_macs_that_bridgeplay_supports() {
    let mut mac = FakeMac::new();
    for (apple_silicon, macos, expected) in [
        (true, "26", None),
        (true, "26.6.2", None),
        (true, "27.1", None),
        (true, "100.0", None),
        (true, "25.9", Some("This Mac has macOS 25.9.")),
        (true, "15.7.1", Some("This Mac has macOS 15.7.1.")),
        (true, "12.0", Some("This Mac has macOS 12.0.")),
        (false, "15.7.1", Some("This Mac has an Intel processor.")),
        (false, "26.6.2", Some("This Mac has an Intel processor.")),
        (true, "", Some("Could not understand the macOS version")),
        (true, "new", Some("Could not understand the macOS version")),
    ] {
        mac.paths.apple_silicon = apple_silicon;
        mac.paths.macos = macos.into();
        match expected {
            None => check_mac(&mac.paths).unwrap(),
            Some(expected) => assert_error(check_mac(&mac.paths), expected),
        }
    }
}

#[test]
fn changes_nothing_on_an_unsupported_mac() {
    for (apple_silicon, macos) in [(false, "26.6.2"), (true, "15.7.1")] {
        let mut mac = FakeMac::new();
        add_game(mac.steam());
        fs::create_dir_all(&mac.paths.steam_app).unwrap();
        write(&mac.dev_cfg(), FORCE_WINDOWS);
        mac.turn_on("steam-is-open");
        fs::remove_dir(&mac.paths.program_dir).unwrap();
        mac.paths.apple_silicon = apple_silicon;
        mac.paths.macos = macos.into();

        let result = install(&mac.paths, &WAITS, approval_is_not_needed);
        assert_error(result, "Nothing was changed.");
        assert_eq!(mac.opened(), "");
        assert!(mac.dev_cfg().exists());
        // It doesn't even create its own folder.
        assert!(!mac.paths.program_dir.exists());
    }
}

// ---- Finding the game ----

#[test]
fn finds_the_game_and_its_version() {
    let mac = FakeMac::new();
    add_game(mac.steam());

    let game = find_game(mac.steam()).unwrap();
    assert_eq!(game.install_dir, game_dir(mac.steam()));
    assert_eq!(game.build_id, "27766527");
}

#[test]
fn finds_a_ready_copy_despite_problems_in_other_libraries() {
    let mac = FakeMac::new();
    let other = mac.home.join("Other Drive");
    let unplugged = mac.home.join("Unplugged Drive");
    mac.list_libraries(&[mac.steam(), &unplugged, &other]);
    write_manifest(mac.steam(), 1042, "0");
    add_game(&other);

    let game = find_game(mac.steam()).unwrap();
    assert_eq!(game.install_dir, game_dir(&other));
}

#[test]
fn accepts_only_finished_installs() {
    let mac = FakeMac::new();
    add_game(mac.steam());

    // Installed, alone or with an optional update or the game running.
    for flags in [4, 4 | 16, 4 | 64] {
        write_manifest(mac.steam(), flags, "27766527");
        assert!(find_game(mac.steam()).is_ok(), "flags {flags}");
    }

    // 1042 is what Steam saved during a real first download. The rest are not
    // installed, need an update, have a problem, or include an unknown flag.
    for flags in [
        0,
        2,
        16,
        1042,
        4 | 2,
        4 | 32,
        4 | 128,
        4 | 1024,
        4 | 1 << 30,
    ] {
        write_manifest(mac.steam(), flags, "27766527");
        assert_error(find_game(mac.steam()), "hasn't finished");
    }

    write_manifest(mac.steam(), 4, "0");
    assert_error(find_game(mac.steam()), "hasn't finished");
}

#[test]
fn explains_what_is_missing() {
    let mac = FakeMac::new();
    assert_error(find_game(&mac.home.join("None")), "Steam's folder");
    assert_error(find_game(mac.steam()), "isn't installed in Steam");

    write_manifest(mac.steam(), 4, "27766527");
    assert_error(find_game(mac.steam()), "\"Learn to Fly 3.exe\" is missing");
}

#[test]
fn says_which_steam_file_is_damaged() {
    let mac = FakeMac::new();
    for text in [
        "",
        r#""AppState" {"#,
        r#""AppState" { }"#,
        r#""AppState" { "StateFlags" "abc" "buildid" "1" }"#,
    ] {
        write(&manifest(mac.steam()), text);
        assert_error(find_game(mac.steam()), "appmanifest_589870.acf");
    }
}

#[test]
fn reads_steam_files() {
    let file = parse_vdf(r#""Root" { "Path" "/My \"Games\" {1}\\é" "Empty" { } }"#).unwrap();
    let root = file.get("root").unwrap();
    assert_eq!(root.text("path"), Some(r#"/My "Games" {1}\é"#));
    assert_eq!(root.text("empty"), None);
    assert_eq!(root.text("missing"), None);

    for text in [
        r#""a" {"#,
        r#""a" { "b" }"#,
        r#""a""#,
        r#""a" "b"#,
        r#""a" "b\"#,
        "}",
        "abc",
    ] {
        assert!(parse_vdf(text).is_err(), "{text:?}");
    }
}

#[test]
fn rejects_unsafe_names_from_steam() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    for (folder, build) in [
        ("../Other", "1"),
        ("/Other", "1"),
        ("a/b", "1"),
        ("..", "1"),
        ("Learn to Fly 3", "1/../2"),
    ] {
        let text = format!(
            r#""AppState" {{ "StateFlags" "4" "installdir" "{folder}" "buildid" "{build}" }}"#
        );
        write(&manifest(mac.steam()), &text);
        assert_error(find_game(mac.steam()), "appmanifest_589870.acf");
    }
}

#[test]
fn backs_up_the_game_once_and_replaces_partial_backups() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    let game = find_game(mac.steam()).unwrap();
    write(&mac.paths.backups().join("game-partial/old"), "");
    back_up_game(&game, &mac.paths).unwrap();

    let backup = mac.paths.backups().join("game-27766527");
    let exe = backup.join("Learn to Fly 3/Learn to Fly 3.exe");
    assert!(exe.is_file());
    assert!(backup.join("appmanifest_589870.acf").is_file());
    assert!(!backup.join("old").exists());
    assert!(!mac.paths.backups().join("game-partial").exists());

    // Later changes to the game don't affect the backup.
    write(&game.install_dir.join("Learn to Fly 3.exe"), "changed");
    back_up_game(&game, &mac.paths).unwrap();
    assert_eq!(fs::read_to_string(exe).unwrap(), "");
}

// ---- Installing the game ----

/// Quick enough for tests, but long enough for the fake Steam to do something.
const QUICK: Waits = Waits {
    between_checks: Duration::from_millis(10),
    to_start: 30,
    to_finish: 60,
    closed: 10,
};

/// What the fake Steam does when it's asked to install the game. It runs in
/// the fake home folder.
fn on_install(mac: &FakeMac, script: &str) {
    write(&mac.home.join("on-install"), script);
}

/// Waits until the program has seen what the fake Steam did. It checks whether
/// Steam is open each time it looks, and the second check starts after the first
/// look is finished. A fixed time isn't enough on some Macs.
const UNTIL_SEEN: &str = r#"
checks() { cat checks 2> /dev/null | wc -l; }
enough=$(($(checks) + 2))
while [ "$(checks)" -lt "$enough" ]; do sleep 0.01; done
"#;

/// A script that saves the game's manifest, as Steam does while it downloads. The
/// program never sees it half-written.
fn save_manifest(flags: u32, build_id: &str, done: u32) -> String {
    format!(
        r#"
cd "$PWD/Library/Application Support/Steam/steamapps"
cat > unfinished <<END
"AppState" {{ "StateFlags" "{flags}" "installdir" "Learn to Fly 3" "buildid" "{build_id}"
"BytesToDownload" "200" "BytesDownloaded" "{done}" }}
END
mv unfinished appmanifest_589870.acf
cd ../../../..
"#
    )
}

/// Steam's accounts, as pairs of sign-in times and whether they're offline.
fn set_accounts(mac: &FakeMac, accounts: &[(u32, bool)]) {
    let accounts: String = accounts
        .iter()
        .map(|(time, offline)| {
            format!(
                r#""{time}" {{ "WantsOfflineMode" "{}" "timestamp" "{time}" }} "#,
                u8::from(*offline)
            )
        })
        .collect();
    write(
        &mac.steam().join("config/loginusers.vdf"),
        &format!(r#""users" {{ {accounts} }}"#),
    );
}

#[test]
fn asks_steam_to_install_the_game_and_waits() {
    thread_local! {
        static SHOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    let mut mac = FakeMac::new();
    mac.paths.window = Some(|message| {
        if let Message::Progress(text) = message {
            SHOWN.with_borrow_mut(|shown| shown.push(text.to_owned()));
        }
    });
    write(&game_dir(mac.steam()).join("Learn to Fly 3.exe"), "");
    on_install(
        &mac,
        &format!(
            "({}{UNTIL_SEEN}{}{UNTIL_SEEN}{}) > /dev/null 2>&1 &",
            save_manifest(1026, "0", 0),
            save_manifest(1026, "0", 90),
            save_manifest(4, "27766527", 200)
        ),
    );

    let game = install_game(&mac.paths, &QUICK).unwrap();
    assert_eq!(game.build_id, "27766527");
    let steam = mac.paths.steam_app.display();
    assert_eq!(mac.opened(), format!("-a {steam} steam://install/589870\n"));
    let shown = SHOWN.take();
    assert_eq!(
        shown[..2],
        ["Downloading the game: 0%", "Downloading the game: 45%"]
    );
    // It can also notice the end of the download just before it notices that
    // the game is ready.
    assert!(
        shown[2..].iter().all(|text| text.ends_with(" 100%")),
        "{shown:?}"
    );
}

#[test]
fn asks_again_once_steam_goes_online() {
    let mac = FakeMac::new();
    set_accounts(&mac, &[(1, true)]);
    write(&game_dir(mac.steam()).join("Learn to Fly 3.exe"), "");
    // The first request does nothing, like the real Steam. The user then goes
    // online, and the second request installs the game.
    let online = r#"echo '"users" { "1" { "WantsOfflineMode" "0" "timestamp" "1" } }'"#;
    on_install(
        &mac,
        &format!(
            r#"if [ ! -e asked ]; then
    touch asked
    ({UNTIL_SEEN}
    {online} > "Library/Application Support/Steam/config/loginusers.vdf") > /dev/null 2>&1 &
    exit
fi
mkdir -p "Library/Application Support/Steam/steamapps"
{}"#,
            save_manifest(4, "27766527", 200)
        ),
    );

    install_game(&mac.paths, &QUICK).unwrap();
    let asked = mac.opened().matches("steam://install/589870").count();
    assert_eq!(asked, 2);
}

#[test]
fn explains_why_the_game_was_not_installed() {
    // The user never presses Install.
    let mac = FakeMac::new();
    let result = install_game(&mac.paths, &QUICK);
    assert_error(result, "https://store.steampowered.com/app/589870/");

    // Steam stays offline.
    set_accounts(&mac, &[(1, true)]);
    assert_error(install_game(&mac.paths, &QUICK), "Steam > Go Online");

    // The download gets stuck.
    let mac = FakeMac::new();
    write_manifest(mac.steam(), 1026, "0");
    assert_error(install_game(&mac.paths, &QUICK), "hasn't finished");

    // Steam closes, or never opens.
    let mac = FakeMac::new();
    on_install(&mac, "rm steam-is-open");
    assert_error(install_game(&mac.paths, &QUICK), "Steam was closed");
    write_script(&mac.paths.open, "echo 'No Steam' >&2; exit 1");
    assert_error(install_game(&mac.paths, &QUICK), "No Steam");
}

#[test]
fn only_the_newest_account_decides_whether_steam_is_offline() {
    let mac = FakeMac::new();
    assert!(!is_offline(mac.steam()));
    for (accounts, offline) in [
        (&[(5, true)][..], true),
        (&[(5, false)], false),
        (&[(5, true), (9, false)], false),
        (&[(9, true), (5, false)], true),
        (&[], false),
    ] {
        set_accounts(&mac, accounts);
        assert_eq!(is_offline(mac.steam()), offline, "{accounts:?}");
    }
    for text in [
        "",
        "\"users\" {",
        "\"users\" \"1\"",
        "\"users\" { \"1\" { } }",
    ] {
        write(&mac.steam().join("config/loginusers.vdf"), text);
        assert!(!is_offline(mac.steam()), "{text:?}");
    }
}

// ---- Bridgeplay ----

#[test]
fn bridgeplay_needs_every_part_to_be_set_up() {
    let mac = FakeMac::new();
    assert!(!bridgeplay_is_set_up(&mac.paths));
    mac.set_up_bridgeplay();
    assert!(bridgeplay_is_set_up(&mac.paths));

    let others = [mac.dylib(), mac.tool_list()];
    for file in mac.tool_files(TOOL).iter().chain(&others) {
        // The framework is a folder, so remove all of it.
        if file.ends_with("D3DMetal") {
            fs::remove_dir_all(file.parent().unwrap()).unwrap();
        } else {
            fs::remove_file(file).unwrap();
        }
        assert!(!bridgeplay_is_set_up(&mac.paths), "{}", file.display());
        mac.set_up_bridgeplay();
        assert!(bridgeplay_is_set_up(&mac.paths));
    }

    // A Steam update can put back Valve's Info.plist.
    let plist = mac.paths.steam_app.join("Contents/Info.plist");
    write(&plist, "<plist version=\"1.0\"><dict></dict></plist>");
    assert!(!bridgeplay_is_set_up(&mac.paths));
    mac.load_into_steam(Path::new("/elsewhere/notproton.dylib"));
    assert!(!bridgeplay_is_set_up(&mac.paths));

    // An interrupted repair can leave only Steam's signature broken.
    mac.set_up_bridgeplay();
    mac.turn_on("broken-signature");
    assert!(!bridgeplay_is_set_up(&mac.paths));
    fs::remove_file(mac.home.join("broken-signature")).unwrap();

    // A macOS update can remove Rosetta.
    fs::remove_file(&mac.paths.rosetta).unwrap();
    assert!(!bridgeplay_is_set_up(&mac.paths));
    write(&mac.paths.rosetta, "");
    assert!(bridgeplay_is_set_up(&mac.paths));

    // The config file may still be being written.
    write(
        &mac.steam().join("config/config.vdf"),
        "\"InstallConfigStore\" {",
    );
    assert!(!bridgeplay_is_set_up(&mac.paths));
}

#[test]
fn bridgeplay_checks_the_tool_this_game_uses() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    for tool in ["another-tool", "bridgeplay-proton-missing"] {
        mac.set_tools(&[("0", tool)]);
        assert!(!bridgeplay_is_set_up(&mac.paths));
        mac.set_tools(&[("0", TOOL), ("589870", tool)]);
        assert!(!bridgeplay_is_set_up(&mac.paths));
    }

    // Other games' tools don't matter, and neither does an empty one.
    mac.set_tools(&[("0", TOOL), ("1", "another-tool"), ("589870", "")]);
    assert!(bridgeplay_is_set_up(&mac.paths));

    // A different tool is fine if it's ready.
    let other = "bridgeplay-proton-winecx";
    mac.install_tool(other);
    mac.set_tools(&[("0", TOOL), ("589870", other)]);
    assert!(bridgeplay_is_set_up(&mac.paths));

    // Newer versions of Bridgeplay mark some of their tools.
    let line = format!("{other}\twinecx-11.15\trosetta\tWineCX");
    write(&mac.tool_list(), &format!("{line}\topt-in\n"));
    assert!(bridgeplay_is_set_up(&mac.paths));

    // Bridgeplay has to list it with a copy of Wine that's there.
    for line in [
        String::new(),
        other.into(),
        format!("{other}\t"),
        // Bridgeplay skips lines without all four parts.
        format!("{other}\twinecx-11.15"),
        format!("{other}\twinecx-11.15\trosetta\t"),
        format!("{line}\tother"),
        format!("{other}\twinecx-11.15\tother\tWineCX"),
        format!("{other}\twinecx-1\trosetta\tWineCX"),
        format!("{other}\t../crossover-winecx-11.15\trosetta\tWineCX"),
    ] {
        write(&mac.tool_list(), &line);
        assert!(!bridgeplay_is_set_up(&mac.paths), "{line:?}");
    }
}

#[test]
fn says_when_the_games_own_tool_is_the_old_default() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    let old = "bridgeplay-proton-old";
    // Setup only changes the default.
    mac.set_tools(&[("0", TOOL), ("589870", old)]);
    let config = mac.steam().join("config/config.vdf");
    fs::rename(config, mac.home.join("new-config")).unwrap();
    mac.set_tools(&[("0", old), ("589870", old)]);
    assert_eq!(unusable_tool(&mac.paths), None);
    assert_error(set_up_bridgeplay(&mac.paths), "Turn that off");
}

#[test]
fn says_which_tool_to_choose_instead_of_arm64() {
    let mac = FakeMac::new();
    let tool = "bridgeplay-proton-silicon";
    mac.set_up_bridgeplay();
    mac.install_tool(tool);
    mac.set_tools(&[("0", tool)]);
    write(
        &mac.tool_list(),
        &format!("{tool}\tsilicon\tfex\tBridgeplay ARM64 (FEX)\topt-in\n"),
    );
    fs::remove_file(&mac.tool_files(tool)[1]).unwrap();
    mac.turn_on("newer-in-steam");
    assert_error(set_up_bridgeplay(&mac.paths), "choose WineCX");
}

#[test]
fn bridgeplay_needs_wine_programs_that_can_run() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    for index in [0, 5] {
        let program = &mac.tool_files(TOOL)[index];
        fs::set_permissions(program, fs::Permissions::from_mode(0o644)).unwrap();
        assert_error(set_up_bridgeplay(&mac.paths), "Wine is missing");
        mac.install_tool(TOOL);
        assert!(bridgeplay_is_set_up(&mac.paths));
    }
}

#[test]
fn bridgeplay_needs_working_links_to_the_graphics() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    let library = &mac.tool_files(TOOL)[3];
    fs::remove_file(library).unwrap();
    let target = mac.home.join("graphics.dylib");
    symlink(&target, library).unwrap();
    assert!(!bridgeplay_is_set_up(&mac.paths));
    write(&target, "");
    assert!(bridgeplay_is_set_up(&mac.paths));
}

#[test]
fn refuses_apps_not_signed_by_bridgeplay() {
    let mac = FakeMac::new();
    let fake = mac.paths.bridgeplay_app();
    write(&fake.join("Contents/MacOS/Bridgeplay"), "");
    assert_error(check_signature(&fake), "security check");

    // Validly signed, but by Apple.
    let calculator = Path::new("/System/Applications/Calculator.app");
    assert!(calculator.exists());
    assert_error(check_signature(calculator), "security check");
}

/// Downloads the real Bridgeplay to a temporary folder. Never opens it.
#[test]
#[ignore = "downloads 31 MB; run with: tools/check.sh --ignored"]
fn downloads_and_checks_the_real_bridgeplay() {
    let mac = FakeMac::new();
    let app = mac.paths.bridgeplay_app();
    install_bridgeplay(&mac.paths).unwrap();
    check_signature(&app).unwrap();

    // Only the app is left behind, and everything stayed in program/libs.
    let libs = fs::read_dir(mac.paths.program_dir.join("libs")).unwrap();
    let names: Vec<_> = libs.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["Bridgeplay.app"]);

    // Any change to the app must fail the check.
    write(&app.join("Contents/Resources/extra"), "");
    assert_error(check_signature(&app), "security check");
}

#[test]
fn rejects_graphics_without_a_valid_signature() {
    let signature =
        "c1KzWSGuEeCXxar08KbnjbxfFkDx9WlQQujQdOllMxXSDi23VqWdaFnmfA/O8AcQcAuU/KznKxK9pG0H94Z7DQ==";
    for text in [
        "".into(),
        "x".into(),
        signature.to_owned(),
        "not-base64! 4".into(),
        "AAAA 4".into(),
        format!("{signature} 5"),
        format!("{signature} 4"),
    ] {
        assert_error(check_download(b"fake", &text), "damaged");
    }
}

#[test]
fn leaves_an_existing_graphics_folder_alone() {
    let mac = FakeMac::new();
    write(&mac.paths.bridgeplay_data.join("gptk/file"), "");
    install_graphics(&mac.paths).unwrap();
    assert!(mac.saved().is_empty());
    assert!(mac.paths.bridgeplay_data.join("gptk/file").exists());
}

#[test]
fn refuses_unsigned_graphics() {
    let mac = FakeMac::new();
    let graphics = mac.paths.program_dir.join("libs/gptk");
    write(&graphics.join("License.rtf"), "");
    write(&graphics.join("external/D3DMetal.framework/D3DMetal"), "");
    assert_error(install_graphics(&mac.paths), "security check");
    assert!(!mac.paths.bridgeplay_data.exists());
}

/// Downloads the real graphics to a temporary folder. Never uses them.
#[test]
#[ignore = "downloads 47 MB; run with: tools/check.sh --ignored"]
fn downloads_checks_and_links_the_real_graphics() {
    let mac = FakeMac::new();
    let graphics = mac.paths.program_dir.join("libs/gptk");
    let link = mac.paths.bridgeplay_data.join("gptk");
    install_graphics(&mac.paths).unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), graphics);
    assert!(mac.graphics().is_dir());

    // A link to the project's old location is fixed without downloading again.
    fs::remove_file(&link).unwrap();
    symlink(mac.home.join("old location"), &link).unwrap();
    install_graphics(&mac.paths).unwrap();
    assert!(mac.graphics().is_dir());

    // Any change to Apple's files must fail the check.
    write(&mac.graphics().join("Versions/A/Resources/LICENSE"), "");
    assert_error(install_graphics(&mac.paths), "security check");
}

#[test]
fn sets_up_bridgeplay_after_waiting_for_permission() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    fs::remove_file(mac.dylib()).unwrap();
    mac.turn_on("needs-permission");

    set_up_bridgeplay(&mac.paths).unwrap();

    let opened = mac.opened();
    let opened: Vec<_> = opened.lines().collect();
    assert_eq!(opened.len(), 4, "{opened:?}");
    let install = "Bridgeplay.app --args --install-into-steam --unattended -AppleLanguages (en)";
    assert!(opened[0].ends_with(install));
    assert!(opened[1].ends_with("?Privacy_AppBundles"));
    assert!(opened[2].ends_with(install));
    assert!(opened[3].contains(" --args --setup-winecx "));
}

#[test]
fn reports_bridgeplay_errors_and_stops() {
    for (problem, message) in [
        ("install-fails", "The disk is full."),
        ("cannot-open", "The application cannot be opened."),
    ] {
        let mac = FakeMac::new();
        mac.turn_on(problem);
        assert_error(set_up_bridgeplay(&mac.paths), message);
        assert!(!mac.opened().contains("--setup-winecx"));
    }
}

#[test]
fn explains_what_to_do_if_bridgeplay_needs_its_own_window() {
    for (problem, message) in [
        (
            "only-in-its-window",
            "libs/Bridgeplay.app. Follow its Status",
        ),
        ("newer-in-steam", "Open the newest copy of Bridgeplay"),
    ] {
        let mac = FakeMac::new();
        mac.turn_on(problem);
        assert_error(set_up_bridgeplay(&mac.paths), message);
        assert_eq!(mac.opened().lines().count(), 1);
    }
}

#[test]
fn checks_that_bridgeplay_really_finished() {
    // It says it worked, but the rest of its setup is missing.
    let mac = FakeMac::new();
    fs::create_dir_all(mac.dylib().parent().unwrap()).unwrap();
    assert_error(
        set_up_bridgeplay(&mac.paths),
        "isn't set to load Bridgeplay",
    );

    // It isn't using Apple's graphics.
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    mac.turn_on("no-graphics");
    assert_error(set_up_bridgeplay(&mac.paths), "Apple's graphics");
}

// ---- Steam's settings ----

#[test]
fn closes_steam_only_if_it_is_open() {
    let mac = FakeMac::new();
    quit_steam(&mac.paths).unwrap();
    assert_eq!(mac.opened(), "");

    mac.turn_on("steam-is-open");
    quit_steam(&mac.paths).unwrap();
    assert_eq!(mac.opened(), "-g steam://exit\n");

    // It must only look for this account's Steam.
    write_script(
        &mac.paths.pgrep,
        r#"[ "$1 $2 $4" = "-x -U steam_osx" ] && exit 1; exit 2"#,
    );
    quit_steam(&mac.paths).unwrap();
    write_script(&mac.paths.pgrep, "exit 2");
    assert_error(quit_steam(&mac.paths), "Could not check");
}

#[test]
fn removes_only_the_windows_setting_and_keeps_the_first_backup() {
    let mac = FakeMac::new();
    let backup = mac.paths.program_dir.join("backups/steam_dev.cfg");
    stop_forcing_windows(&mac.paths).unwrap();
    assert!(mac.saved().is_empty());

    let original = format!("@first 1\n{FORCE_WINDOWS}@last 2");
    write(&mac.dev_cfg(), &original);
    stop_forcing_windows(&mac.paths).unwrap();
    let changed = fs::read_to_string(mac.dev_cfg()).unwrap();
    assert_eq!(changed, "@first 1\n@last 2");
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);

    // With nothing else in it, the file is removed.
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    stop_forcing_windows(&mac.paths).unwrap();
    assert!(!mac.dev_cfg().exists());
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);

    // No temporary files are left behind.
    let saved = fs::read_dir(mac.paths.backups()).unwrap().count();
    let steam = fs::read_dir(mac.dev_cfg().parent().unwrap());
    assert_eq!((saved, steam.unwrap().count()), (1, 0));
}

#[test]
fn leaves_the_windows_setting_alone_if_it_cannot_be_backed_up() {
    let mac = FakeMac::new();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    write(&mac.paths.backups(), "a file where the folder should go");

    assert_error(stop_forcing_windows(&mac.paths), "Could not save");
    assert_eq!(fs::read_to_string(mac.dev_cfg()).unwrap(), FORCE_WINDOWS);
}

// ---- Whole setup ----

#[test]
fn starts_the_game_in_the_steam_bridgeplay_changed() {
    let mac = FakeMac::new();
    start_game(&mac.paths).unwrap();
    let steam = mac.paths.steam_app.display();
    assert_eq!(mac.opened(), format!("-a {steam} steam://run/589870\n"));

    write_script(&mac.paths.open, "echo 'No Steam' >&2; exit 1");
    assert_error(start_game(&mac.paths), "No Steam");

    // Steam must stay closed while another copy changes it.
    let _other = lock(&mac.paths).unwrap();
    assert_error(start_game(&mac.paths), "already running");
}

#[test]
fn opens_and_changes_nothing_when_everything_is_set_up() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    mac.turn_on("steam-is-open");

    install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
    assert_eq!(mac.opened(), "");
    assert!(mac.saved().is_empty());
}

#[test]
fn changes_nothing_if_the_game_uses_a_tool_that_is_not_ready() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    mac.set_tools(&[("0", TOOL), ("589870", "another-tool")]);

    let result = install(&mac.paths, &WAITS, approval_is_not_needed);
    assert_error(result, "with \"another-tool\"");
    assert_eq!(mac.opened(), "");
    assert!(mac.dev_cfg().exists());
}

#[test]
fn changes_nothing_without_approval() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    fs::create_dir_all(&mac.paths.steam_app).unwrap();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    mac.turn_on("steam-is-open");

    assert_error(install(&mac.paths, &WAITS, |_| Err("No".into())), "No");
    assert_eq!(mac.opened(), "");
    assert!(mac.dev_cfg().exists());
    assert!(mac.saved().is_empty());
}

#[test]
fn only_y_counts_as_approval() {
    for answer in ["y\n", "Y\n", " y \n"] {
        ask_for_approval("", true, &mut answer.as_bytes()).unwrap();
    }
    for answer in ["", "\n", "n\n", "yes please\n", "no\ny\n"] {
        let result = ask_for_approval("", true, &mut answer.as_bytes());
        assert_error(result, "nothing was changed");
    }
    // Nothing can approve it automatically.
    let result = ask_for_approval("", false, &mut "y\n".as_bytes());
    assert_error(result, "needs your approval");
}

#[test]
fn closes_steam_and_backs_up_the_game_before_changing_the_setting() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    mac.turn_on("steam-is-open");

    install(&mac.paths, &WAITS, |_| Ok(())).unwrap();
    // It leaves starting Steam and the game to the user.
    assert_eq!(mac.opened(), "-g steam://exit\n");
    assert!(mac.paths.backups().join("game-27766527").is_dir());
    assert!(!mac.dev_cfg().exists());

    install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
}

#[test]
fn keeps_the_windows_setting_if_the_game_cannot_be_backed_up() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    write(&mac.paths.backups(), "a file where the folder should go");

    assert_error(install(&mac.paths, &WAITS, |_| Ok(())), "Could not back up");
    assert!(mac.dev_cfg().exists());
    assert_eq!(mac.opened(), "");
}

#[test]
fn keeps_the_windows_setting_if_the_game_is_not_ready_to_back_up() {
    // One is waiting for an update. The other has a damaged manifest.
    for damage in [
        |mac: &FakeMac| write_manifest(mac.steam(), 6, "27766527"),
        |mac: &FakeMac| write(&manifest(mac.steam()), "\"AppState\" {"),
    ] {
        let mac = FakeMac::new();
        add_game(mac.steam());
        damage(&mac);
        mac.set_up_bridgeplay();
        write(&mac.dev_cfg(), FORCE_WINDOWS);
        mac.turn_on("steam-is-open");

        let result = install(&mac.paths, &WAITS, approval_is_not_needed);
        assert_error(result, "can't be backed up yet");
        assert!(mac.dev_cfg().exists());
        assert_eq!(mac.opened(), "");
    }

    // This also counts if it's in another library.
    let mac = FakeMac::new();
    let other = mac.home.join("Other Drive");
    mac.list_libraries(&[mac.steam(), &other]);
    assert_eq!(games_to_back_up(mac.steam()), Ok(Vec::new()));
    write_manifest(&other, 1026, "0");
    assert_error(games_to_back_up(mac.steam()), "hasn't finished");
    // A ready copy doesn't make up for that one.
    add_game(mac.steam());
    assert_error(games_to_back_up(mac.steam()), "hasn't finished");
    add_game(&other);
    let games = games_to_back_up(mac.steam()).unwrap();
    assert!(games.iter().any(|game| game.manifest == manifest(&other)));
}

#[test]
fn keeps_the_windows_setting_if_steam_opens_again() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    // Steam is closed when first checked, then open when checked again.
    write_script(
        &mac.paths.pgrep,
        r#"cd "$(dirname "$0")"; [ -e checked ] || { touch checked; exit 1; }"#,
    );

    assert_error(
        install(&mac.paths, &WAITS, |_| Ok(())),
        "opened during setup",
    );
    assert!(mac.dev_cfg().exists());
    assert_eq!(mac.opened(), "");
}

#[test]
fn only_one_copy_can_run_at_a_time() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();

    // This applies even when there's nothing to set up.
    let other = lock(&mac.paths).unwrap();
    assert_error(
        install(&mac.paths, &WAITS, approval_is_not_needed),
        "already running",
    );
    assert_eq!(mac.opened(), "");
    drop(other);

    // The first copy keeps its lock while it waits for approval.
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    let result = install(&mac.paths, &WAITS, |_| lock(&mac.paths).map(|_| ()));
    assert_error(result, "already running");
    assert!(mac.dev_cfg().exists());
}

#[test]
fn releases_the_lock_even_while_other_programs_are_starting() {
    // A program that's starting can briefly share the open lock file.
    let mac = FakeMac::new();
    let stop = AtomicBool::new(false);
    let still_locked = thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let _ = Command::new("/usr/bin/true").output();
                }
            });
        }
        let failures = (0..5000).filter(|_| lock(&mac.paths).is_err()).count();
        stop.store(true, Ordering::Relaxed);
        failures
    });
    assert_eq!(still_locked, 0);
}

#[test]
fn refuses_to_open_a_fake_bridgeplay_or_change_steam() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    fs::create_dir_all(&mac.paths.steam_app).unwrap();
    let fake = mac.paths.bridgeplay_app();
    write(&fake.join("Contents/MacOS/Bridgeplay"), "");
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    mac.turn_on("steam-is-open");

    assert_error(install(&mac.paths, &WAITS, |_| Ok(())), "security check");
    assert_eq!(mac.opened(), "");
    assert!(mac.dev_cfg().exists());
}

#[test]
fn needs_steam_first() {
    let mac = FakeMac::new();
    let result = install(&mac.paths, &WAITS, approval_is_not_needed);
    assert_error(result, "Steam isn't ready");
    assert!(mac.saved().is_empty());
}

#[test]
fn installs_the_game_without_closing_steam_if_bridgeplay_works() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    mac.turn_on("steam-is-open");
    write(&game_dir(mac.steam()).join("Learn to Fly 3.exe"), "");
    fs::create_dir_all(mac.steam().join("steamapps")).unwrap();
    on_install(&mac, &save_manifest(4, "27766527", 200));

    let mut asked = String::new();
    install(&mac.paths, &QUICK, |changes| {
        asked = changes.into();
        Ok(())
    })
    .unwrap();
    assert!(
        asked.starts_with("- Open Steam and ask it to install"),
        "{asked}"
    );
    assert!(!mac.opened().contains("steam://exit"));
    assert!(mac.saved().is_empty());

    install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
}

#[test]
fn adds_the_graphics_settings_without_closing_steam() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    mac.turn_on("steam-is-open");
    let heap = "# Added by flyOnMac. Without this, the game can be blank on some Macs.\n\
                MVK_CONFIG_USE_MTLHEAP=0\n";
    let retina = "# Added by flyOnMac. Sharper on a Retina display. 0 turns it off.\n\
                  RETINA=1\n";
    let vulkan = "# Added by flyOnMac. The game's DirectX modes don't work on Macs. \
                  --opengl does.\n\
                  ARGS=--vulkan\n";
    for (before, after) in [
        (None, format!("{heap}{retina}{vulkan}")),
        (Some(""), format!("{heap}{retina}{vulkan}")),
        (Some("VSYNC=1"), format!("VSYNC=1\n{heap}{retina}{vulkan}")),
        // An older version of flyOnMac only added the first one.
        (Some(heap), format!("{heap}{retina}{vulkan}")),
        // The user's own choices are kept.
        (Some("RETINA=0\n"), format!("RETINA=0\n{heap}{vulkan}")),
        (
            Some("ARGS=--opengl\n"),
            format!("ARGS=--opengl\n{heap}{retina}"),
        ),
        (
            Some("BRIDGEPLAY_RETINA=0\n"),
            format!("BRIDGEPLAY_RETINA=0\n{heap}{vulkan}"),
        ),
        // Bridgeplay doesn't accept these.
        (
            Some("MVK_CONFIG_USE_MTLHEAP=\"0\"\n"),
            format!("MVK_CONFIG_USE_MTLHEAP=\"0\"\n{heap}{retina}{vulkan}"),
        ),
        (
            Some("RETINA=true\nBRIDGEPLAY_MVK_CONFIG_USE_MTLHEAP=0\n"),
            format!("RETINA=true\nBRIDGEPLAY_MVK_CONFIG_USE_MTLHEAP=0\n{heap}{retina}{vulkan}"),
        ),
        (
            Some("RETINA =0\n# MVK_CONFIG_USE_MTLHEAP=0\n"),
            format!("RETINA =0\n# MVK_CONFIG_USE_MTLHEAP=0\n{heap}{retina}{vulkan}"),
        ),
    ] {
        fs::remove_file(mac.game_settings()).unwrap();
        if let Some(before) = before {
            write(&mac.game_settings(), before);
        }
        let mut asked = String::new();
        install(&mac.paths, &WAITS, |changes| {
            asked = changes.into();
            Ok(())
        })
        .unwrap();
        assert!(asked.starts_with("- Add graphics settings"), "{asked}");
        assert_eq!(fs::read_to_string(mac.game_settings()).unwrap(), after);
        install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
    }

    // The user can also have chosen all of them, for this game or for every game.
    write(
        &mac.game_settings(),
        " MVK_CONFIG_USE_MTLHEAP=1\nARGS=--opengl\n",
    );
    let every_game = mac.game_settings().with_file_name("default.conf");
    write(&every_game, "RETINA=0\n");
    install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
    assert_eq!(mac.opened(), "");
}

#[test]
fn can_repair_bridgeplay_after_a_steam_update() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    fs::remove_file(mac.dylib()).unwrap();
    let list = install(&mac.paths, &WAITS, |changes| Err(changes.into())).unwrap_err();
    assert!(list.contains("re-sign"), "{list}");
    assert!(!list.contains("install Learn to Fly 3"), "{list}");
}

#[test]
fn removes_the_windows_setting_even_without_the_game() {
    let mac = FakeMac::new();
    mac.set_up_bridgeplay();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    let result = install(&mac.paths, &QUICK, |_| Ok(()));
    // The fake Steam doesn't install it.
    assert_error(result, "isn't installed in Steam");
    assert!(!mac.dev_cfg().exists());
}

#[test]
fn lists_every_change_and_mentions_rosetta_only_if_needed() {
    let mac = FakeMac::new();
    fs::create_dir_all(&mac.paths.steam_app).unwrap();
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    let list = || install(&mac.paths, &WAITS, |changes| Err(changes.into())).unwrap_err();

    let license = mac.paths.bridgeplay_data.join("gptk/License.rtf");
    for expected in [
        license.to_str().unwrap(),
        "- Close Steam.",
        "Bridgeplay 0.7.74",
        "the default for every Windows game",
        "reset Steam's Accessibility",
        "act like it's on Windows",
        "install Learn to Fly 3",
    ] {
        assert!(list().contains(expected), "{expected}");
    }
    assert!(!list().contains("Rosetta"));
    fs::remove_file(&mac.paths.rosetta).unwrap();
    assert!(list().contains("- Install Apple's Rosetta."));

    // The window relies on this to put each item on one line.
    for line in list().lines() {
        assert!(line.starts_with("- ") || line.starts_with("  "), "{line}");
    }
}

#[test]
fn shows_the_status_without_changing_anything() {
    let mac = FakeMac::new();
    set_accounts(&mac, &[(1, true)]);
    write(&mac.dev_cfg(), FORCE_WINDOWS);
    let before = status(&mac.paths);
    for expected in [
        "Supported Mac: yes, macOS 26.0",
        "Steam installed: no",
        "Steam can go online: no, it's in Offline Mode",
        "Steam acts like a Mac: no",
        "Bridgeplay ready: no, Bridgeplay isn't in the Steam app",
        "Bridgeplay fully loaded: not known",
        "Graphics settings added: no",
        "Game installed: Learn to Fly 3 isn't installed",
    ] {
        assert!(before.contains(expected), "{before}");
    }

    set_accounts(&mac, &[(1, false)]);
    fs::remove_file(mac.dev_cfg()).unwrap();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    let after = status(&mac.paths);
    assert_eq!(after.matches(": yes").count(), 7, "{after}");
    assert!(after.ends_with("Game installed: yes, build 27766527"));
    assert_eq!(mac.opened(), "");
    assert!(!mac.paths.program_dir.join(".lock").exists());
}

#[test]
fn mentions_when_bridgeplay_did_not_fully_load() {
    let mac = FakeMac::new();
    let problem = "didn't fully load";
    assert!(!ready_message(&mac.paths).contains(problem));
    for (mode, signatures, hooks, is_fine) in [
        ("active", 20, 31, true),
        ("active", 19, 31, false),
        ("active", 20, 30, false),
        ("passive", 20, 31, false),
    ] {
        write(
            &mac.paths.bridgeplay_data.join("health.json"),
            &format!(
                r#"{{"mode":"{mode}","signatures_resolved":{signatures},"signatures_required":20,
                "hooks_installed":{hooks},"hooks_total":31}}"#
            ),
        );
        assert_eq!(!ready_message(&mac.paths).contains(problem), is_fine);
        let loaded = status(&mac.paths).contains("Bridgeplay fully loaded: yes");
        assert_eq!(loaded, is_fine);
    }
}

#[test]
fn shows_messages_in_the_window() {
    thread_local! {
        static SHOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    let mut mac = FakeMac::new();
    mac.set_up_bridgeplay();
    mac.turn_on("needs-permission");
    mac.paths.window = Some(|message| {
        let message = match message {
            Message::Status(text) => format!("Status: {text}"),
            Message::Progress(text) => format!("Progress: {text}"),
        };
        SHOWN.with_borrow_mut(|shown| shown.push(message));
    });

    set_up_bridgeplay(&mac.paths).unwrap();
    let shown = SHOWN.take();
    assert_eq!(shown[0], "Status: Adding Bridgeplay to Steam...");
    // The instructions are one message without Terminal's line breaks, and
    // nothing replaces them while it waits.
    assert!(shown[1].starts_with("Status: macOS needs your permission. In the"));
    assert!(shown[1].ends_with("turn it off and on again. Setup will then continue by itself."));
    assert!(shown[2].starts_with("Progress: ") && shown[2].ends_with("installed into Steam."));
    assert_eq!(shown[3], "Status: Installing Wine (about 530 MB)...");
}

#[test]
fn chooses_where_to_save_files() {
    let mac = FakeMac::new();
    let folder_for = |exe: &str| program_dir_for(&mac.home.join(exe), &mac.home).unwrap();
    let app = "flyOnMac.app/Contents/MacOS/flyOnMac";

    // The project uses its own program folder.
    assert_eq!(folder_for("run/flyOnMac"), mac.paths.program_dir);
    assert_eq!(folder_for(&format!("run/{app}")), mac.paths.program_dir);

    // Everything else uses one folder, wherever it runs from. A folder called
    // "run" isn't always part of the project, and a program folder next door
    // doesn't always belong to this program.
    let usual = mac.home.join("flyOnMac/program");
    fs::create_dir_all(mac.home.join("Downloads/program")).unwrap();
    for folder in ["flyOnMac", "Downloads", "other/run", "AppTranslocation/1/d"] {
        assert_eq!(folder_for(&format!("{folder}/flyOnMac")), usual);
        assert_eq!(folder_for(&format!("{folder}/{app}")), usual);
    }

    // A folder that has been used before can be moved, such as to the game's
    // drive.
    let moved = mac.home.join("Drive/flyOnMac/program");
    write(&moved.join(".lock"), "");
    assert_eq!(folder_for("Drive/flyOnMac/flyOnMac"), moved);
    assert_eq!(folder_for(&format!("Drive/flyOnMac/{app}")), moved);
}

#[test]
fn creates_its_program_folder() {
    let mac = FakeMac::new();
    add_game(mac.steam());
    mac.set_up_bridgeplay();
    fs::remove_dir(&mac.paths.program_dir).unwrap();

    install(&mac.paths, &WAITS, approval_is_not_needed).unwrap();
    assert!(mac.paths.program_dir.is_dir());
}

// ---- Installer ----

/// Runs the installer with a fake home folder and a fake download.
fn run_installer(mac: &FakeMac, curl: &str) -> process::Output {
    write_script(&mac.home.join("bin/curl"), curl);
    let path = env::var("PATH").unwrap();
    Command::new("/bin/bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
        .env("HOME", &mac.home)
        .env("PATH", format!("{}/bin:{path}", mac.home.display()))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Saves a program that prints its version and uses its own exit code. Like
/// the real curl, it saves to the file named after --output.
const FAKE_CURL: &str = r#"
while [ "$1" != "--output" ]; do shift; done
printf '#!/bin/sh\necho "new version"\nexit 3\n' > "$2"
"#;

#[test]
fn installer_installs_updates_and_runs_in_the_same_window() {
    let mac = FakeMac::new();
    let program = mac.home.join("flyOnMac/flyOnMac");
    let saved = mac.home.join("flyOnMac/program/backups/steam_dev.cfg");
    write_script(&program, "echo old version");
    write(&saved, FORCE_WINDOWS);

    // The second time is an update. Both run the new version, return its
    // exit code, and leave everything else alone.
    for _ in 0..2 {
        let output = run_installer(&mac, FAKE_CURL);
        let printed = String::from_utf8(output.stdout).unwrap();
        assert!(printed.ends_with("new version\n"), "{printed}");
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(fs::read_to_string(&saved).unwrap(), FORCE_WINDOWS);
        assert!(!program.with_extension("new").exists());
    }

    // It also works the first time, with no folder.
    fs::remove_dir_all(program.parent().unwrap()).unwrap();
    assert_eq!(run_installer(&mac, FAKE_CURL).status.code(), Some(3));
}

#[test]
fn installer_keeps_the_old_copy_if_the_download_fails() {
    let mac = FakeMac::new();
    let program = mac.home.join("flyOnMac/flyOnMac");
    write_script(&program, "echo old version");

    let output = run_installer(&mac, &format!("{FAKE_CURL}\nexit 22"));
    assert_eq!(output.status.code(), Some(22));
    let printed = String::from_utf8(output.stdout).unwrap();
    assert!(!printed.contains("version"), "{printed}");
    assert!(
        fs::read_to_string(&program)
            .unwrap()
            .contains("old version")
    );
}

#[test]
fn installer_changes_nothing_if_macos_is_too_old() {
    let mac = FakeMac::new();
    for (version, works) in [("10.15.7", false), ("11.7", false), ("12.0", true)] {
        write_script(&mac.home.join("bin/sw_vers"), &format!("echo {version}"));
        let output = run_installer(&mac, FAKE_CURL);
        assert_eq!(output.status.code(), Some(if works { 3 } else { 1 }));
        assert_eq!(mac.home.join("flyOnMac").exists(), works, "{version}");
    }
}
