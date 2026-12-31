#!/usr/bin/env bash
# Build the files that the installer downloads, into dist/: one for x64, one for arm64, their
# checksums and version.json. They run on every Linux, old or new, because nothing is linked from it.
#
#   scripts/build-release.sh            both processors
#   scripts/build-release.sh x64        only one
#
# It needs Docker. scripts/publish-downloads.sh then puts dist/ in the "downloads" branch.
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
python3 scripts/pack-store.py >/dev/null
mkdir -p dist
build() {
  local arch="$1" target="$2" image="$3" extra=()
  # Behind a proxy with its own certificate, name the certificate file in BUILD_CA.
  [ -n "${BUILD_CA:-}" ] && extra+=(-v "$BUILD_CA:/ca.crt:ro" -e CARGO_HTTP_CAINFO=/ca.crt -e "HTTPS_PROXY=${HTTPS_PROXY:-}" --network host)
  docker run --rm "${extra[@]}" -v "$PWD:/src:ro" -v "rusty-panel-pro-build-$arch:/build" -v "rusty-panel-pro-crates:/root/.cargo/registry" -v "$PWD/dist:/dist" -w /src -e CARGO_TARGET_DIR=/build/target "$image" \
    sh -c "cargo build --release --locked --target $target && cp /build/target/$target/release/rusty-panel-pro /dist/rusty-panel-pro-$arch"
  local d; d="$(mktemp -d)"
  install -m 0755 "dist/rusty-panel-pro-$arch" "$d/rusty-panel-pro"
  cp -R store install.sh LICENSE README.md "$d/"
  tar -C "$d" --sort=name --owner=0 --group=0 --numeric-owner --mtime='2026-01-01' -cf - . | gzip -9n >"dist/rusty-panel-pro-linux-$arch.tar.gz"
  rm -rf "$d" "dist/rusty-panel-pro-$arch"
}
case "${1:-all}" in
  x64) build x64 x86_64-unknown-linux-musl messense/rust-musl-cross:x86_64-musl ;;
  arm64) build arm64 aarch64-unknown-linux-musl messense/rust-musl-cross:aarch64-musl ;;
  all) "$0" x64; "$0" arm64 ;;
esac
(cd dist && sha256sum rusty-panel-pro-linux-*.tar.gz >SHA256SUMS)
NOTES="$(sed -n "/^## $VERSION/,/^## /p" CHANGELOG.md | sed '1d;/^## /d;/^$/d' | head -n 1 | sed 's/^- //')"
python3 - "$VERSION" "$NOTES" <<'PY'
import datetime, json, sys
json.dump({"version": sys.argv[1], "date": datetime.date.today().isoformat(), "notes": sys.argv[2], "crossplay_max": "26.3"}, open("dist/version.json", "w"), indent=2)
PY
cat dist/version.json; ls -l dist
