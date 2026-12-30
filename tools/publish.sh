#!/bin/bash
# Publishes the program, the app and the installer as a GitHub release. Only GitHub Actions runs this.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [ "${GITHUB_ACTIONS:-}" != "true" ]; then
    echo "Only GitHub Actions can publish releases. See the README." >&2
    exit 1
fi

# The build job chose this version and built it into the program.
tag="$VERSION"
if [ "$GITHUB_REF_TYPE" != "tag" ] && git rev-parse -q --verify "refs/tags/$tag" > /dev/null; then
    echo "$tag is already published, so there's nothing to do."
    exit 0
fi

# Put this version's notes above GitHub's list of changes, if there are any.
notes=()
if head -n 1 program/release-notes.md 2>/dev/null | grep -qF " $tag:"; then
    notes=(--notes-file program/release-notes.md)
fi

echo "Publishing $tag"
gh release create "$tag" run/flyOnMac.zip run/flyOnMac program/install.sh \
    --target "$GITHUB_SHA" --title "flyOnMac $tag" --generate-notes ${notes[@]+"${notes[@]}"}
