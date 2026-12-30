# flyOnMac

Sets up the Windows version of [Learn to Fly 3](https://store.steampowered.com/app/589870/Learn_to_Fly_3/)
to run on Apple Silicon Macs with macOS 26 or later. Then just press **Play** in
Steam.

Steam only offers this free game for Windows, so on a Mac its **Play Game**
button does nothing. flyOnMac adds
[Bridgeplay](https://github.com/raymondchins/Bridgeplay), which runs Windows
games inside Mac Steam, and then has Steam install the game. It also makes the game
sharper on a Retina display, and stops it switching to a graphics mode that
crashes on Macs.

**This is experimental.** The game works on an M5 Pro, but that's the only real Mac
we've tried. See [what's been tested](#whats-been-tested).

## Install

First, install [Steam](https://store.steampowered.com/about/) in your
Applications folder, open it and sign in. Steam can't be in Offline Mode: if its
menu has **Steam > Go Online**, choose that.

Then finish any Steam downloads, quit your games and read the [risks](#risks).
Choose one:

**Click:** [download flyOnMac](https://github.com/CaminoPresley/flyOnMac/releases/latest/download/flyOnMac.zip),
unzip it if needed, and open it. If macOS blocks it and you trust it, click
**Open Anyway** in **System Settings > Privacy & Security**.

**Terminal:**

```bash
/bin/bash -c "$(curl -fsSL https://github.com/CaminoPresley/flyOnMac/releases/latest/download/install.sh)"
```

Both ask before setting anything up. If the settings page opens, turn on
**Bridgeplay** under **App Management**. When Steam asks where to install the
game, press **Install**. flyOnMac waits for the download, then says when the game
is ready.

If a Steam update breaks the game, use either option again. Keep the
`~/flyOnMac` folder, because the game needs it. If you set up justOnMac first, keep
`~/justOnMac` too, because both games use the graphics files in it.

### If you already use justOnMac

flyOnMac uses the Bridgeplay that [justOnMac](https://github.com/CaminoPresley/justOnMac)
set up. If that still works, flyOnMac doesn't close or change Steam. It only adds
graphics settings for Learn to Fly 3 and asks Steam to install the game. Just Cause
3 keeps its own settings.

## If something goes wrong

Run this to see what's set up. It doesn't change anything:

```bash
~/flyOnMac/flyOnMac --check
```

If you installed by clicking, run the program inside the app instead, such as
`~/Downloads/flyOnMac.app/Contents/MacOS/flyOnMac --check`.

- **Install or Play does nothing:** Steam is probably in Offline Mode. Choose
  **Steam > Go Online**.
- **The game isn't in your library:** press **Play Game** on its
  [store page](https://store.steampowered.com/app/589870/Learn_to_Fly_3/) while
  you're signed in.
- **`--check` says Bridgeplay didn't fully load:** quit Steam and open it again. If it
  still says so after a Steam update, open Bridgeplay, choose **Check for
  Updates**, then follow its Status page.
- **Nothing seems to open:** the game can open behind Steam's window, so look there
  before you press **Stop**. The first start takes the longest.
- **The game opens but is blank, looks wrong or crashes:** first run setup again if
  `--check` says the graphics settings aren't added. If that doesn't help, change
  `ARGS=--vulkan` to `ARGS=--opengl` as explained in
  [Files and backups](#files-and-backups). If the picture only fills a corner of the
  window, turn off `RETINA` there too.
- **The game says its launch options don't match its Options:** press OK. flyOnMac's
  setting wins, so it starts with Vulkan.

If that doesn't help, [open an issue](https://github.com/CaminoPresley/flyOnMac/issues)
with what `--check` shows.

## Risks

- [Bridgeplay](https://github.com/raymondchins/Bridgeplay#what-bridgeplay-changes-in-steam)
  modifies and re-signs Steam, which removes a macOS security protection
  (hardened runtime). Valve doesn't support this, and it may break the Steam
  Subscriber Agreement.
- It's [unclear](https://github.com/raymondchins/Bridgeplay/blob/v0.7.74/docs/GPTK-LICENSE.md)
  whether Apple's Game Porting Toolkit license covers playing games.
- Bridgeplay's Wine becomes the default for every Windows game in Steam without its
  own compatibility tool.
- macOS may ask you to allow Steam's Accessibility and Input Monitoring
  permissions again.

## What's been tested

| | |
|---|---|
| Setup with the real Steam and Bridgeplay | Yes, on a virtual Mac before each release |
| Ruffle, the player the game is built on, drawing a test movie with Vulkan | Yes, on the same virtual Mac |
| The game itself, started from Steam with these settings | Yes, on an M5 Pro: starting, several flights, full screen, and progress after restarting |
| Sound | Partly: the game sent sound, but that Mac was muted |
| Downloading the game with flyOnMac, Steam Cloud saves, and achievements | Not yet |

Intel Macs [aren't supported by Bridgeplay](https://github.com/raymondchins/Bridgeplay/issues/1852).
Many of them can run the game in Windows with
[Boot Camp](https://support.apple.com/102622) instead. Macs with macOS 12 to 15
need a [free macOS update](https://support.apple.com/122867).

## Files and backups

Downloads, logs and backups are in `~/flyOnMac/program` (or `program/` if you
built it yourself). Bridgeplay also uses
`~/Library/Application Support/bridgeplay` and a few other fixed places.

Setup also adds three graphics settings, only for this game, to
`~/Library/Application Support/bridgeplay/gamefixes/589870.conf`. If you've already
chosen a value for one, it's kept.

- `RETINA=1` makes the game sharper. Flying in full screen on an M5 Pro, it ran at 119
  FPS with it and 118 without. It used more power for graphics, 0.8 watts instead of
  0.2, and slightly more CPU. To turn it off, change it to `RETINA=0`.
- `ARGS=--vulkan` always uses Vulkan. Without it, pressing **Stop** during the first
  start makes the game switch to DirectX 12, which crashes. DirectX 11 only shows a
  blue screen. This wins over Steam's launch options and the game's own Options. To
  use OpenGL, which also reached the menu, change it to `ARGS=--opengl`.
- `MVK_CONFIG_USE_MTLHEAP=0` fixes shapes that aren't drawn on virtual Macs. The M5
  Pro doesn't need it, and it made no difference there.

None of these make the game faster. It already runs at the display's 120 FPS most of
the time.

Some guides set Steam to act like it's on Windows, to download Windows games.
Bridgeplay doesn't work with that setting. If it's on, setup copies the game, if
it's installed, and `steam_dev.cfg` to `program/backups`, then removes the
setting. If the game is on another drive and that copy fails, move `~/flyOnMac`
to that drive, put flyOnMac inside it if it isn't there, and always use that copy.

## Undo it

To remove only the game, uninstall it in Steam. To remove everything:

1. If you use justOnMac too, stop here: Just Cause 3 needs Bridgeplay.
2. Quit Steam. Open `Bridgeplay.app` in `~/flyOnMac/program/libs` and choose
   **Remove Everything**.
3. **Before opening Steam**, look for `program/backups/steam_dev.cfg` in your
   flyOnMac folder, which is `~/flyOnMac` unless you moved it. If it's there, Steam
   was set to act like it's on Windows, and may now delete Windows games you
   downloaded that way. To keep them, add the line
   `@sSteamCmdForcePlatformType windows` to `steam_dev.cfg` in
   `~/Library/Application Support/Steam/Steam.AppBundle/Steam/Contents/MacOS`.
   Create that file if it isn't there.
4. If Steam's signature wasn't restored, reinstall the Steam app. Don't delete
   `~/Library/Application Support/Steam`, because it contains your games.
5. Delete your flyOnMac folder, including its backups.

## Development

You need an Apple Silicon Mac with Xcode or its Command Line Tools.

```sh
tools/setup.sh      # install Rust in tools/rust
tools/check.sh      # run checks and tests (--ignored runs the download tests)
tools/build.sh      # build the program and app in run/
tools/licenses.sh   # run after changing LICENSE, Rust or a library
```

`tools/setup-test.sh` tries a real setup. It changes Steam and macOS's settings,
so only GitHub Actions runs it.

Merging program changes into `main` tests and publishes the next version. To
choose the version, change it in `program/Cargo.toml` and `program/Cargo.lock`,
or push a `vX.X.X` tag.

## License

[MIT](LICENSE). Notices for included code are in
[licenses.html](program/licenses.html) and shown by `flyOnMac --licenses`.
Bridgeplay, Wine, Apple's software, Steam and the game have their own licenses
and aren't included.

This unofficial project isn't affiliated with the owners of any software named
here.
