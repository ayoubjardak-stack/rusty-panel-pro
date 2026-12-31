#!/usr/bin/env bash
#
# Rusty Panel Pro (beta): install, update or remove it. For Linux on x64 and ARM64.
#
#   curl -fsSL https://raw.githubusercontent.com/ayoubjardak-stack/rusty-panel-pro/main/install.sh | sudo bash
#
# It installs Docker and Docker Compose when they're missing, puts the panel in /usr/local/bin and
# starts it as a normal system service. Running it again updates the panel. Your servers keep running.
#
#   ... | sudo bash -s -- --port 9000      use another port for the panel
#   ... | sudo bash -s -- --uninstall      take the panel off this computer
#
# Everything is in main(), so a download that breaks off halfway runs nothing.

set -euo pipefail
umask 022

REPO="ayoubjardak-stack/rusty-panel-pro"
FILES="${RPP_FILES_URL:-https://raw.githubusercontent.com/$REPO/downloads}"
DOCKER_SCRIPT="${RPP_DOCKER_SCRIPT_URL:-https://get.docker.com}"
BIN=/usr/local/bin/rusty-panel-pro
SHARE=/usr/local/share/rusty-panel-pro
DATA=/var/lib/rusty-panel-pro
CONF=/etc/rusty-panel-pro.env
UNIT=/etc/systemd/system/rusty-panel-pro.service
NAME=rusty-panel-pro
# Not one of CasaOS (80), Rusty Panel (8000, 8151-8156) or Crafty (8443, 8123). Taken? Then the next free one.
FIRST_PORT=8742
TAKEN=""
WEBSITE="https://rustypanel.vercel.app/"
TMP=""

if [ -t 1 ]; then B=$'\e[1m' O=$'\e[38;5;208m' G=$'\e[32m' Y=$'\e[33m' R=$'\e[31m' N=$'\e[0m'; else B="" O="" G="" Y="" R="" N=""; fi
step() { printf '%s\n' "${O}==>${N} ${B}$*${N}"; }
ok() { printf '%s\n' "  ${G}ok${N} $*"; }
note() { printf '%s\n' "  ${Y}!${N} $*"; }
die() { printf '%s\n' "${R}Stopped:${N} $*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
get() { curl -fsSL --retry 3 --connect-timeout 20 "$@"; }

check_computer() {
  [ "$(uname -s)" = Linux ] || die "Rusty Panel Pro runs on Linux. This is $(uname -s)."
  [ "$(id -u)" = 0 ] || die "This needs admin rights. Put sudo in front of bash: ... | sudo bash"
  case "$(uname -m)" in
    x86_64 | amd64) ARCH=x64 ;;
    aarch64 | arm64) ARCH=arm64 ;;
    *) die "This processor ($(uname -m)) isn't supported. Rusty Panel Pro needs a 64-bit x64 or ARM Linux." ;;
  esac
  # A 32-bit system can run on a 64-bit processor, like some Raspberry Pi OS versions.
  [ "$(getconf LONG_BIT 2>/dev/null || echo 64)" = 64 ] || die "This Linux is 32-bit. Install the 64-bit version of it first."
  [ -d /run/systemd/system ] || die "This Linux doesn't use systemd, and the panel needs it to run as a service."
  have curl || die "This needs curl. Install it first, for example: sudo apt install curl"
  have tar || die "This needs tar. Install it first, for example: sudo apt install tar"
}

# ---------- Docker ----------
install_docker() {
  if have docker; then
    if ! docker info >/dev/null 2>&1; then
      step "Starting Docker"
      systemctl enable --now docker >/dev/null 2>&1 || true
      wait_docker || die "Docker is on this computer, but it doesn't start. See: sudo journalctl -u docker"
    fi
    ok "Docker $(docker version --format '{{.Server.Version}}' 2>/dev/null || true) is here already"
  else
    step "Installing Docker, with Docker's own installer. This takes a few minutes."
    get "$DOCKER_SCRIPT" -o "$TMP/docker.sh" || die "Docker's installer couldn't be downloaded from $DOCKER_SCRIPT. Check the internet connection and try again."
    sh "$TMP/docker.sh" >"$TMP/docker.log" 2>&1 || { tail -n 15 "$TMP/docker.log" >&2; die "Docker's installer didn't finish. The lines above say why. You can also install Docker yourself, then run this again."; }
    systemctl enable --now docker >/dev/null 2>&1 || true
    wait_docker || die "Docker was installed, but it doesn't start. See: sudo journalctl -u docker"
    ok "Docker $(docker version --format '{{.Server.Version}}' 2>/dev/null || true) is installed"
  fi
  case "$(readlink -f "$(command -v docker)")" in
    /snap/* | */snapd/* | /usr/bin/snap) note "This Docker came from the Snap store. It can't use the panel's folders, so servers may not start. Docker's own version works: sudo snap remove docker, then run this again." ;;
  esac
}

wait_docker() {
  local i
  for i in $(seq 1 30); do
    docker info >/dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}

install_compose() {
  if docker compose version >/dev/null 2>&1; then
    ok "Docker Compose is here already"
    return
  fi
  step "Installing Docker Compose"
  if have apt-get; then DEBIAN_FRONTEND=noninteractive apt-get install -y docker-compose-plugin >/dev/null 2>&1 || true
  elif have dnf; then dnf install -y docker-compose-plugin >/dev/null 2>&1 || true
  elif have yum; then yum install -y docker-compose-plugin >/dev/null 2>&1 || true
  elif have pacman; then pacman -S --noconfirm docker-compose >/dev/null 2>&1 || true
  elif have zypper; then zypper --non-interactive install docker-compose >/dev/null 2>&1 || true; fi
  if ! docker compose version >/dev/null 2>&1; then
    # Straight from Docker's own releases, with its checksum.
    local m url
    m="$(uname -m)"
    url="https://github.com/docker/compose/releases/latest/download/docker-compose-linux-$m"
    if get "$url" -o "$TMP/docker-compose-linux-$m" 2>/dev/null && get "$url.sha256" -o "$TMP/compose.sha256" 2>/dev/null && (cd "$TMP" && sha256sum -c compose.sha256 >/dev/null 2>&1); then
      install -D -m 0755 "$TMP/docker-compose-linux-$m" /usr/local/lib/docker/cli-plugins/docker-compose
    fi
  fi
  if docker compose version >/dev/null 2>&1; then ok "Docker Compose is installed"; else note "Docker Compose couldn't be installed. The panel works without it."; fi
}

# Disk limits need these. Nearly every Linux has them already.
install_disk_tools() {
  if have mkfs.ext4 && have resize2fs && have losetup; then return; fi
  if have apt-get; then DEBIAN_FRONTEND=noninteractive apt-get install -y e2fsprogs mount >/dev/null 2>&1 || true
  elif have dnf; then dnf install -y e2fsprogs util-linux >/dev/null 2>&1 || true
  elif have yum; then yum install -y e2fsprogs util-linux >/dev/null 2>&1 || true
  elif have pacman; then pacman -S --noconfirm e2fsprogs util-linux >/dev/null 2>&1 || true
  elif have zypper; then zypper --non-interactive install e2fsprogs util-linux >/dev/null 2>&1 || true; fi
  have mkfs.ext4 || note "The program mkfs.ext4 is missing, so disk limits aren't strict. Install e2fsprogs to fix that."
}

# ---------- the panel ----------
# Where this script is, when it was started from a copy of the repo and not over the internet.
own_folder() {
  local me="${BASH_SOURCE[0]:-}"
  [ -n "$me" ] && [ -f "$me" ] && [ -f "$(dirname "$me")/Cargo.toml" ] && (cd "$(dirname "$me")" && pwd)
}

# Fetch one of the finished files into the temporary folder.
fetch() {
  local here
  here="$(own_folder || true)"
  if [ -n "${RPP_FILES_DIR:-}" ]; then cp "$RPP_FILES_DIR/$1" "$TMP/$1" 2>/dev/null
  elif [ -n "$here" ] && have git && git -C "$here" -c safe.directory='*' cat-file -e "origin/downloads:$1" 2>/dev/null; then
    git -C "$here" -c safe.directory='*' show "origin/downloads:$1" >"$TMP/$1"
  else get "$FILES/$1" -o "$TMP/$1"; fi
}

get_panel() {
  local file="rusty-panel-pro-linux-$ARCH.tar.gz"
  step "Getting Rusty Panel Pro for $ARCH"
  fetch "$file" || die "The download didn't work. Check the internet connection. If the GitHub repo is private, only its owner can download from it."
  fetch SHA256SUMS || die "The list of checksums couldn't be downloaded. Try again."
  (cd "$TMP" && grep " $file\$" SHA256SUMS | sha256sum -c - >/dev/null 2>&1) || die "The download is damaged or isn't the real file. Nothing was changed. Try again."
  mkdir "$TMP/new"
  tar -xzf "$TMP/$file" -C "$TMP/new" --no-same-owner
  "$TMP/new/rusty-panel-pro" version >/dev/null 2>&1 || die "The panel doesn't run on this computer."
  ok "$("$TMP/new/rusty-panel-pro" version)"
}

# Ports that are in use now, and the ones of Docker apps that are off, like CasaOS apps.
taken_ports() {
  if have ss; then ss -ltnH 2>/dev/null | awk '{print $4}' | sed 's/.*://'; fi
  local ids
  ids="$(docker ps -aq 2>/dev/null || true)"
  # shellcheck disable=SC2086
  if [ -n "$ids" ]; then docker inspect --format '{{range $p, $b := .HostConfig.PortBindings}}{{range $b}}{{.HostPort}}{{"\n"}}{{end}}{{end}}' $ids 2>/dev/null || true; fi
}

is_free() {
  ! printf '%s\n' "$TAKEN" | grep -qx "$1" && ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null
}

free_port() {
  local p
  for p in $(seq "$1" "$(($1 + 40))"); do
    if is_free "$p"; then echo "$p"; return; fi
  done
}

setting() { if [ -f "$CONF" ]; then sed -n "s/^$1=//p" "$CONF" | tail -n 1; fi; }

install_panel() {
  local old_port
  old_port="$(setting RPP_PORT)"
  # Checked before anything is stopped or copied.
  TAKEN="$(taken_ports | sort -un)"
  if [ -n "$PORT" ] && [ "$PORT" != "$old_port" ] && ! is_free "$PORT"; then die "Port $PORT is in use by another program. Pick another one."; fi
  step "Setting it up"
  systemctl stop "$NAME" >/dev/null 2>&1 || true
  if [ ! -f "$CONF" ]; then
    if [ -z "$PORT" ]; then
      PORT="$(free_port "$FIRST_PORT")"
      [ -n "$PORT" ] || die "Ports $FIRST_PORT to $((FIRST_PORT + 40)) are all in use. Pick one yourself: ... | sudo bash -s -- --port 9000"
      [ "$PORT" = "$FIRST_PORT" ] || note "Port $FIRST_PORT is in use by another program, so the panel uses $PORT."
    fi
    cat >"$CONF" <<CONF
# Settings of Rusty Panel Pro. After a change: sudo systemctl restart $NAME
RPP_PORT=$PORT
RPP_DATA=$DATA
# 0 turns HTTPS off, for when another program in front of the panel does that.
#RPP_HTTPS=0
CONF
    chmod 600 "$CONF"
  elif [ -n "$PORT" ]; then
    if grep -q '^RPP_PORT=' "$CONF"; then sed -i "s/^RPP_PORT=.*/RPP_PORT=$PORT/" "$CONF"; else echo "RPP_PORT=$PORT" >>"$CONF"; fi
  fi
  PORT="$(setting RPP_PORT)"; PORT="${PORT:-$FIRST_PORT}"
  DATA="$(setting RPP_DATA)"; DATA="${DATA:-/var/lib/rusty-panel-pro}"
  mkdir -p "$DATA"
  install -m 0755 "$TMP/new/rusty-panel-pro" "$BIN.new" && mv -f "$BIN.new" "$BIN"
  rm -rf "$SHARE.new" && mkdir -p "$SHARE.new" && cp -R "$TMP/new/store" "$TMP/new/install.sh" "$TMP/new/LICENSE" "$SHARE.new/"
  rm -rf "$SHARE" && mv "$SHARE.new" "$SHARE"
  if have restorecon; then restorecon -R "$BIN" "$SHARE" "$DATA" 2>/dev/null || true; fi
  cat >"$UNIT" <<UNIT
[Unit]
Description=Rusty Panel Pro, game servers in their own containers
Documentation=$WEBSITE
After=network-online.target docker.service
Wants=network-online.target docker.service

[Service]
EnvironmentFile=$CONF
ExecStart=$BIN
WorkingDirectory=$DATA
Restart=always
RestartSec=3
TimeoutStopSec=20
KillMode=mixed
LimitNOFILE=65536
# The panel only writes in its own data folder.
ProtectSystem=full
ProtectHome=yes
PrivateTmp=yes
ProtectKernelModules=yes
ProtectControlGroups=yes

[Install]
WantedBy=multi-user.target
UNIT
  systemctl daemon-reload
  systemctl enable "$NAME" >/dev/null 2>&1
  systemctl start "$NAME" || die "The panel doesn't start. See: sudo journalctl -u $NAME"
  local i
  for i in $(seq 1 40); do
    if (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then break; fi
    systemctl is-failed --quiet "$NAME" && die "The panel doesn't start. See: sudo journalctl -u $NAME"
    sleep 0.5
  done
  systemctl is-active --quiet "$NAME" || die "The panel doesn't start. See: sudo journalctl -u $NAME"
  ok "It's running, and it starts by itself with the computer"
}

finish() {
  local ip scheme=https
  case "$(setting RPP_HTTPS)" in 0 | off | false | no) scheme=http ;; esac
  ip="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1)"
  [ -n "$ip" ] || ip="$(hostname -I 2>/dev/null | awk '{print $1}')"
  if [ "$(docker info --format '{{.MemoryLimit}}' 2>/dev/null)" = false ]; then
    note "This Linux can't hold servers to a memory limit yet, so only admins' servers can start."
    [ -f /boot/firmware/cmdline.txt ] && note "To fix it, add this to the end of the line in /boot/firmware/cmdline.txt and restart: cgroup_enable=memory cgroup_memory=1"
  fi
  if have ufw && ufw status 2>/dev/null | grep -q '^Status: active'; then note "Your firewall is on. To reach the panel from other computers, type: sudo ufw allow $PORT/tcp"; fi
  if have firewall-cmd && firewall-cmd --state >/dev/null 2>&1; then note "Your firewall is on. To reach the panel from other computers, type: sudo firewall-cmd --permanent --add-port=$PORT/tcp && sudo firewall-cmd --reload"; fi
  printf '\n%s\n\n' "${G}${B}Rusty Panel Pro is ready.${N}"
  printf '  Open     %s\n' "${B}$scheme://${ip:-localhost}:$PORT${N}"
  [ "$scheme" = https ] && printf '  %s\n' "Your browser warns about the certificate the first time. Choose Advanced, then Continue."
  if [ ! -f "$DATA/panel.json" ] || ! grep -q '"username"' "$DATA/panel.json"; then printf '  %s\n' "Then make your admin account. Do it now: the first one to open the page becomes the admin."; fi
  printf '\n  Update   sudo rusty-panel-pro update\n  Help     rusty-panel-pro help\n  Website  %s\n\n' "$WEBSITE"
}

# ---------- removing it ----------
ask() {
  local a=""
  [ -n "$YES" ] && return 1
  { printf '%s [y/N] ' "$1" >/dev/tty && read -r a </dev/tty; } 2>/dev/null || return 1
  case "$a" in y | Y | yes | Yes | YES) return 0 ;; *) return 1 ;; esac
}

uninstall() {
  DATA="$(setting RPP_DATA)"; DATA="${DATA:-/var/lib/rusty-panel-pro}"
  step "Taking Rusty Panel Pro off this computer"
  systemctl disable --now "$NAME" >/dev/null 2>&1 || true
  if have docker && docker info >/dev/null 2>&1; then
    local list
    # Only containers and networks with the panel's own mark. 30 seconds lets a server save its world.
    list="$(docker ps -aq --filter label=rustypanelpro.panel)"
    if [ -n "$list" ]; then
      # shellcheck disable=SC2086
      docker stop -t 30 $list >/dev/null 2>&1 || true
      # shellcheck disable=SC2086
      docker rm -f $list >/dev/null 2>&1 || true
    fi
    list="$(docker network ls -q --filter label=rustypanelpro.panel)"
    # shellcheck disable=SC2086
    [ -z "$list" ] || docker network rm $list >/dev/null 2>&1 || true
  fi
  # Servers with a disk limit have a small disk of their own, which is a file in the data folder.
  local d
  for d in "$DATA"/disks/*/; do
    if [ -d "$d" ] && mountpoint -q "$d"; then umount "$d" 2>/dev/null || umount -l "$d" 2>/dev/null || true; fi
  done
  rm -f "$UNIT" "$BIN"
  rm -rf "$SHARE"
  systemctl daemon-reload
  ok "The panel and its containers are gone. Docker stays."
  if [ -f "$DATA/panel.json" ] && ask "Delete all servers, worlds and backups in $DATA too? This can't be undone."; then
    # --one-file-system: never into something that's still mounted in there.
    rm -rf --one-file-system "${DATA:?}" "$CONF"
    ok "The data is deleted"
  else
    ok "Your servers' files are still in $DATA. Installing the panel again brings them back."
  fi
}

main() {
  PORT="" YES="" local_action=install
  while [ $# -gt 0 ]; do
    case "$1" in
      --port) PORT="${2:-}"; [[ "$PORT" =~ ^[0-9]+$ ]] && [ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "Write a port number behind --port, like --port 9000"; shift ;;
      --uninstall) local_action=uninstall ;;
      --yes) YES=1 ;;
      *) die "I don't know \"$1\". You can use --port NUMBER or --uninstall." ;;
    esac
    shift
  done
  check_computer
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  if [ "$local_action" = uninstall ]; then uninstall; exit 0; fi
  printf '\n%s\n\n' "${O}${B}Rusty Panel Pro${N} beta"
  get_panel
  install_docker
  install_compose
  install_disk_tools
  install_panel
  finish
}

main "$@"
