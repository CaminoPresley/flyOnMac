#!/bin/bash
# Prints the version to publish from this commit, such as v0.1.0. Needs every
# tag. GitHub Actions runs this before building, so the program knows its version.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Prints the vX.X.X tags it's given. Finding none isn't an error.
versions() {
    grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' || true
}

existing="$(git tag --points-at HEAD | versions | sort -V | tail -n 1)"
if [ "${GITHUB_REF_TYPE:-}" = "tag" ]; then
    echo "$GITHUB_REF_NAME"
elif [ -n "$existing" ]; then
    echo "$existing"
else
    latest="$(git tag --sort=version:refname | versions | tail -n 1)"
    tag="$(sed -n 's/^version = "\(.*\)"$/v\1/p' program/Cargo.toml)"
    if [ -n "$latest" ]; then
        # Add one to the last number, unless Cargo.toml has a higher version.
        next="${latest%.*}.$((${latest##*.} + 1))"
        tag="$(printf '%s\n' "$tag" "$next" | sort -V | tail -n 1)"
    fi
    if [ "$(versions <<< "$tag")" != "$tag" ] || [ -z "$tag" ]; then
        echo "The version in program/Cargo.toml isn't in the form X.X.X." >&2
        exit 1
    fi
    echo "$tag"
fi
