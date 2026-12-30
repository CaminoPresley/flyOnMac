#!/bin/bash
# Installs or updates flyOnMac, then runs it in the same Terminal window. The
# README has the command that runs this.
set -euo pipefail

url="https://github.com/CaminoPresley/flyOnMac/releases/latest/download/flyOnMac"
folder="$HOME/flyOnMac"

# flyOnMac explains whether this Mac can run the game, but it can't open on
# anything older than this.
version="$(sw_vers -productVersion)"
if [ "${version%%.*}" -lt 12 ]; then
    echo "flyOnMac needs macOS 12 or later. This Mac has macOS $version." >&2
    exit 1
fi

# Keep the old copy until the new one has finished downloading.
echo "Downloading flyOnMac..."
mkdir -p "$folder"
curl --fail --location --proto "=https" --progress-bar \
    --output "$folder/flyOnMac.new" "$url"
chmod +x "$folder/flyOnMac.new"
mv -f "$folder/flyOnMac.new" "$folder/flyOnMac"

exec "$folder/flyOnMac"
