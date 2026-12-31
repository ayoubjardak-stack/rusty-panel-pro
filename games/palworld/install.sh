#!/bin/sh
# Gets or updates the Palworld server with Valve's SteamCMD. Runs in the server's own container.
set -e
cd /data
export HOME=/data
if [ ! -x .steamcmd/steamcmd.sh ]; then
  echo "Getting SteamCMD..."
  mkdir -p .steamcmd
  curl -fsSL --retry 3 "${STEAMCMD_URL:-https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz}" | tar -xz -C .steamcmd
fi
echo "Getting the Palworld server. This takes a while."
.steamcmd/steamcmd.sh +force_install_dir /data +login anonymous +app_update 2394010 validate +quit
[ -f PalServer.sh ] || { echo "Steam didn't deliver the server. Press Update to try again."; exit 1; }
# The game looks for Steam's library here.
mkdir -p .steam/sdk64
cp -f .steamcmd/linux64/steamclient.so .steam/sdk64/steamclient.so
