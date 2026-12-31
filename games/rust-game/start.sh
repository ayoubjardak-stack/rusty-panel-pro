#!/bin/sh
cd /data
export LD_LIBRARY_PATH="/data/RustDedicated_Data/Plugins/x86_64:/data:${LD_LIBRARY_PATH}"
[ "$PVE" = "true" ] && PVE=1 || PVE=0
# "eval" splits EXTRA_ARGS like a terminal would. It's the server owner's own text, in their own container.
eval "set -- $EXTRA_ARGS"
exec ./RustDedicated -batchmode -nographics -logfile - \
  +server.ip 0.0.0.0 +server.port "$PORT_GAME" +server.queryport "$PORT_QUERY" +app.port "$PORT_APP" \
  +rcon.ip 0.0.0.0 +rcon.port "$PORT_RCON" +rcon.password "$RCON_PASSWORD" +rcon.web 1 \
  +server.identity main +server.hostname "$SERVER_NAME" +server.description "$SERVER_DESCRIPTION" \
  +server.maxplayers "$MAX_PLAYERS" +server.worldsize "$WORLD_SIZE" +server.seed "$WORLD_SEED" \
  +server.saveinterval "$SAVE_SECONDS" +server.pve "$PVE" "$@"
