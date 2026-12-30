#!/bin/bash
# Tries a real setup on a new Mac: installs Steam, runs flyOnMac with the real
# Bridgeplay, then starts a stand-in for the game with Bridgeplay's own script.
# Only GitHub Actions runs this, because it changes Steam and macOS's settings.
#
# There's no Steam account here, so Steam can't download the game. The stand-in
# is Ruffle, the open-source Flash player that the game is built on, using the
# same graphics (Vulkan). These Macs are virtual, and Apple's DirectX doesn't
# run on them, so this can't test the game's other graphics modes.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [ "${GITHUB_ACTIONS:-}" != "true" ]; then
    echo "This changes Steam and macOS's settings, so only GitHub Actions can run it." >&2
    exit 1
fi

RUFFLE="https://github.com/ruffle-rs/ruffle/releases/download/nightly-2026-12-29/ruffle-nightly-2026_12_29-windows-x86_64.zip"
# One of Ruffle's own tests, which comes with a picture of how it should look.
MOVIE="https://raw.githubusercontent.com/ruffle-rs/ruffle/nightly-2026-12-29/tests/tests/swfs/visual/blend_modes/add"
project="$PWD"
support="$HOME/Library/Application Support"
steam="$support/Steam"
results="$PWD/tools/results"
work="$(mktemp -d)"
mkdir -p "$results"

picture() { screencapture -x "$results/$1.png" || true; }

# Waits up to $1 seconds for the rest of the arguments to succeed.
wait_for() {
    local seconds="$1"
    shift
    for ((i = 0; i < seconds; i++)); do
        if "$@"; then return 0; fi
        sleep 1
    done
    echo "Gave up after $seconds seconds: $*" >&2
    picture "gave-up"
    return 1
}

echo "== Installing Steam"
curl -fsSL -o "$work/steam.dmg" "https://cdn.akamai.steamstatic.com/client/installer/steam.dmg" &
curl -fsSL -o "$work/ruffle.zip" "$RUFFLE" &
curl -fsSL -o "$work/test.swf" "$MOVIE/test.swf" &
curl -fsSL -o "$work/expected.png" "$MOVIE/output.expected.png" &
wait
hdiutil attach -nobrowse -readonly -mountpoint "$work/steam" "$work/steam.dmg" \
    < <(yes 2> /dev/null) > /dev/null
ditto "$work/steam/Steam.app" /Applications/Steam.app
hdiutil detach -quiet "$work/steam"
ditto -x -k "$work/ruffle.zip" "$work/ruffle"

# Steam downloads the rest of itself the first time.
open /Applications/Steam.app
wait_for 300 test -d "$steam/Steam.AppBundle/Steam/Contents/MacOS"
wait_for 300 test -f "$steam/config/config.vdf"
sleep 10
picture "1-steam"
# Until someone signs in, Steam ignores every request to close, so flyOnMac can't
# close it here. Forcing it is fine on a Mac that is only used for this test.
pkill -KILL -x steam_osx
steam_closed() { ! pgrep -x steam_osx > /dev/null; }
wait_for 60 steam_closed

echo "== Giving Bridgeplay permission to change apps, as a user would in Settings"
for database in "/Library/Application Support/com.apple.TCC/TCC.db" "$support/com.apple.TCC/TCC.db"; do
    sudo sqlite3 "$database" "INSERT OR REPLACE INTO access
        (service, client, client_type, auth_value, auth_reason, auth_version,
         indirect_object_identifier, flags)
        VALUES ('kTCCServiceSystemPolicyAppBundles', 'com.bridgeplay.Bridgeplay',
                0, 2, 4, 1, 'UNUSED', 0);"
done
# These Macs allow the changes even without that permission, so lock a folder until
# setup asks for it. Bridgeplay gives the same message for both.
locked="/Applications/Steam.app/Contents/MacOS"
chflags uchg "$locked"
# Setup asks Bridgeplay for English messages, whatever language it's set to.
defaults write com.bridgeplay.Bridgeplay AppleLanguages -array it
allow_when_asked() {
    if [ -e "$work/asked" ] && [ ! -e "$work/allowed" ]; then
        picture "permission"
        chflags nouchg "$locked"
        touch "$work/allowed"
    fi
}

echo "== Before setup"
mkdir -p "$HOME/flyOnMac"
cp run/flyOnMac "$HOME/flyOnMac/"
fly="$HOME/flyOnMac/flyOnMac"
chmod +x "$fly"
"$fly" --check | tee "$results/before.txt"
grep -q "^Bridgeplay ready: no, " "$results/before.txt"

echo "== Running setup"
# Setup only accepts approval from a real terminal, so expect provides one.
cat > "$work/setup.exp" <<'EXPECT'
set timeout 1200
spawn [lindex $argv 0]
expect {
    "Type y and press Return to continue: " { send "y\r" }
    eof { exit 2 }
}
expect {
    "macOS needs your permission" { exec touch [lindex $argv 2]; exp_continue }
    "Installing Learn to Fly 3..." { exec touch [lindex $argv 1]; exp_continue }
    eof {}
    timeout { exit 3 }
}
exit [lindex [wait] 3]
EXPECT
expect "$work/setup.exp" "$fly" "$work/wants-game" "$work/asked" > "$results/setup.txt" 2>&1 &
setup=$!
until [ -e "$work/wants-game" ]; do
    allow_when_asked
    if ! kill -0 "$setup" 2> /dev/null; then
        echo "Setup stopped early." >&2
        cat "$results/setup.txt"
        "$fly" --check || true
        grep -A 12 CompatToolMapping "$steam/config/config.vdf" || true
        codesign --verify --verbose=2 /Applications/Steam.app || true
        cat "$support/bridgeplay/tools" || true
        picture "gave-up"
        exit 1
    fi
    sleep 1
done
if [ ! -e "$work/allowed" ]; then
    echo "Setup never asked for permission to change Steam." >&2
    exit 1
fi
if grep -q "Controllo di Steam" "$results/setup.txt"; then
    echo "Bridgeplay's messages weren't in English." >&2
    exit 1
fi
wait_for 120 pgrep -x steam_osx
sleep 45
picture "2-steam-with-bridgeplay"
# After a Steam update that Bridgeplay doesn't support yet, its files can all be
# there, but Steam's Install and Play buttons won't work.
if ! grep -rhqsE "install_thread: ready, ([0-9]+)/\\1 hooks installed" "$support/bridgeplay" --include=*.log; then
    echo "Bridgeplay didn't fully load into this version of Steam." >&2
    grep -rhsE "hooks|signatures" "$support/bridgeplay" --include=*.log | tail -n 20
    exit 1
fi
cp "$support/bridgeplay/logs/"*.log "$results/" 2>/dev/null || true
cp "$support/bridgeplay/"*.log "$results/" 2>/dev/null || true

echo "== Adding the stand-in, as if Steam had installed the game"
game="$steam/steamapps/common/Learn to Fly 3"
mkdir -p "$game"
cp "$work/ruffle/ruffle.exe" "$game/Learn to Fly 3.exe"
cp "$work/test.swf" "$game/test.swf"
cat > "$steam/steamapps/appmanifest_589870.acf" <<'ACF'
"AppState"
{
	"appid"		"589870"
	"StateFlags"		"4"
	"installdir"		"Learn to Fly 3"
	"buildid"		"1"
}
ACF
status=0
wait "$setup" || status=$?
cat "$results/setup.txt"
[ "$status" = 0 ]

echo "== After setup"
"$fly" --check | tee "$results/after.txt"
grep -qx "Bridgeplay ready: yes" "$results/after.txt"
grep -qx "Bridgeplay fully loaded: yes" "$results/after.txt"
grep -qx "Graphics settings added: yes" "$results/after.txt"
grep -qx "Game installed: yes, build 1" "$results/after.txt"
settings="$support/bridgeplay/gamefixes/589870.conf"
grep -qx "RETINA=1" "$settings"
# This option belongs to the game's own launcher, so the stand-in can't use it.
grep -qx "ARGS=--vulkan" "$settings"
sed -i "" "/^ARGS=/d" "$settings"

echo "== Starting the stand-in with Bridgeplay's script"
tool="$(ls -d "$steam/compatibilitytools.d/bridgeplay-proton-"* | head -n 1)"
data="$steam/steamapps/compatdata/589870"
mkdir -p "$data"
cd "$game"
# Steam sets these when it starts a game. The client's folder is the one that has
# steamclient.dylib in it.
client="$steam/Steam.AppBundle/Steam/Contents/MacOS"
test -f "$client/steamclient.dylib"
env STEAM_COMPAT_DATA_PATH="$data" STEAM_COMPAT_CLIENT_INSTALL_PATH="$client" \
    STEAM_COMPAT_INSTALL_PATH="$game" STEAM_COMPAT_APP_ID=589870 \
    SteamAppId=589870 SteamGameId=589870 \
    "$tool/run" waitforexitandrun "$game/Learn to Fly 3.exe" --graphics vulkan --no-gui test.swf \
    > "$results/game.txt" 2>&1 &
# Ruffle logs these when it has set up its graphics, then opened the movie.
logged() {
    grep -rqs "$1" "$results/game.txt" "$data" "$support/bridgeplay" --include=*.log --include=*.txt
}
status=0
wait_for 180 logged "Using graphics API vulkan" || status=1
[ "$status" = 1 ] || wait_for 60 logged "Loaded SWF version" || status=1
# It has to keep running, not crash as soon as it draws.
sleep 15
picture "3-game"
# The logs look the same when the window is blank, so check what it shows. Wine
# opens it in the top left corner. A correct picture is about 5, because RETINA
# changes its edges a little, and a blank window is about 50.
difference="$(swift "$project/tools/compare.swift" "$results/3-game.png" "$work/expected.png" 4 63)"
echo "Difference from the expected picture: $difference"
if [ "$difference" -gt 15 ]; then
    echo "The stand-in isn't drawn correctly." >&2
    status=1
fi
if ! pgrep -f "Learn to Fly 3.exe --graphics" > /dev/null; then
    echo "The stand-in closed by itself." >&2
    status=1
fi
cp "$HOME/Library/Logs/"*ridgeplay*/*.log "$results/" 2>/dev/null || true
find "$support/bridgeplay" "$data" -name "*.log" -size -2M -exec cp {} "$results/" \; 2>/dev/null || true
tail -n 40 "$results/game.txt"
exit "$status"
