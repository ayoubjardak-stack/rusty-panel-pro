#!/usr/bin/env bash
# Put dist/ in the "downloads" branch, where the installer gets the panel. The branch holds only the
# newest files, so the repo stays small. It asks nothing and pushes to origin.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
(cd dist && sha256sum -c SHA256SUMS)
version="$(python3 -c 'import json; print(json.load(open("dist/version.json"))["version"])')"
url="$(git remote get-url origin)"
name="$(git config user.name)"; mail="$(git config user.email)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git -C "$work" init -q -b downloads
cp "$root"/dist/rusty-panel-pro-linux-*.tar.gz "$root/dist/SHA256SUMS" "$root/dist/version.json" "$work/"
printf '*.tar.gz binary\nSHA256SUMS text eol=lf\n' >"$work/.gitattributes"
printf 'The finished files of Rusty Panel Pro %s, for install.sh. Do not edit them by hand.\n' "$version" >"$work/README.md"
git -C "$work" add -A
git -C "$work" -c user.name="$name" -c user.email="$mail" commit -q -m "Rusty Panel Pro $version"
git -C "$work" push -f "$url" downloads
