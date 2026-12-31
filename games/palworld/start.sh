#!/bin/sh
# Writes the settings from the panel into PalWorldSettings.ini and starts the server. Settings that
# the panel doesn't have can be changed in that file and stay as they are.
cd /data
ini=Pal/Saved/Config/LinuxServer/PalWorldSettings.ini
mkdir -p "$(dirname "$ini")"
if ! grep -q OptionSettings "$ini" 2>/dev/null; then
  cp DefaultPalWorldSettings.ini "$ini" || exit 1
fi

# set NAME VALUE: put it in OptionSettings=(...), in place of the old value.
set_option() {
  NAME="$1" VALUE="$2" awk '
    BEGIN { name = ENVIRON["NAME"]; value = ENVIRON["VALUE"] }
    /^[ \t\r]*OptionSettings=\(/ && !done {
      line = $0; sub(/[ \t\r]+$/, "", line)
      # Find ,NAME= or (NAME= outside of quotes.
      quoted = 0; at = 0
      for (i = 1; i <= length(line); i++) {
        c = substr(line, i, 1)
        if (c == "\"") quoted = !quoted
        if (!quoted && (c == "(" || c == ",") && substr(line, i + 1, length(name) + 1) == name "=") { at = i + 1; break }
      }
      if (at) {
        start = at + length(name) + 1; quoted = 0; depth = 0
        for (i = start; i <= length(line); i++) {
          c = substr(line, i, 1)
          if (c == "\"") quoted = !quoted
          if (!quoted && c == "(") depth++
          if (!quoted && c == ")" && depth-- == 0) break
          if (!quoted && c == "," && depth == 0) break
        }
        line = substr(line, 1, start - 1) value substr(line, i)
      } else {
        line = substr(line, 1, length(line) - 1) "," name "=" value ")"
      }
      print line; done = 1; next
    }
    { print }' "$ini" > "$ini.new" && mv "$ini.new" "$ini"
}
# Quotes and backslashes would end the text early.
text() { printf '"%s"' "$(printf '%s' "$1" | tr -d '"\\')"; }
bool() { [ "$1" = "true" ] && echo True || echo False; }
rate() { case "$1" in ''|*[!0-9.]*|*.*.*) echo 1.000000 ;; *) echo "$1" ;; esac; }

set_option ServerName "$(text "$SERVER_NAME")"
set_option ServerDescription "$(text "$SERVER_DESCRIPTION")"
set_option ServerPassword "$(text "$SERVER_PASSWORD")"
set_option AdminPassword "$(text "$ADMIN_PASSWORD")"
set_option ServerPlayerMaxNum "$MAX_PLAYERS"
set_option PublicPort "$PORT_GAME"
set_option bIsPvP "$(bool "$PVP")"
set_option bEnablePlayerToPlayerDamage "$(bool "$PVP")"
set_option DeathPenalty "$DEATH_PENALTY"
set_option ExpRate "$(rate "$EXP_RATE")"
set_option PalCaptureRate "$(rate "$CATCH_RATE")"
set_option RCONEnabled False
set_option RESTAPIEnabled True
set_option RESTAPIPort "$PORT_API"

[ "$PUBLIC" = "true" ] && set -- -publiclobby || set --
exec ./PalServer.sh -port="$PORT_GAME" -queryport="$PORT_QUERY" -players="$MAX_PLAYERS" \
  -useperfthreads -NoAsyncLoadingThread -UseMultithreadForDS -logformat=text "$@"
