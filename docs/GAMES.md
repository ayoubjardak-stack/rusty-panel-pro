# Add a game to Rusty Panel Pro

A game is a folder, or a .zip of it, with three small text files and a picture:

| File | What it is |
|---|---|
| `game.json` | Its name, image, ports, memory, settings and console |
| `install.sh` | Gets the game. It runs when a server is made, and again for **Update** |
| `start.sh` | Starts the server |
| `icon.png` | A square picture, 256 x 256 (it can be left out) |

You can write one in the panel: **Games and extensions**, then **Make a game**. Or upload a .zip there. [Rust](../games/rust-game) and [Palworld](../games/palworld) are good examples to start from.

## How a server runs

Each server is a Docker container made from the image you name. Inside it:

- `/data` is the server's own folder, and the only place it can write, next to `/tmp`. `HOME` is `/data` too.
- `/game` has the files of your game, to read.
- The scripts run with `sh` as a normal user, never as root. They can't install packages, so pick an image that has what you need, for example `debian:trixie-slim`, or `cm2network/steamcmd:latest` for games on Steam.

The scripts get these variables: every setting under its own name, `PORT` (the first port), `PORT_` with the id of each port in capitals (like `PORT_QUERY`), `MEMORY_MB` and `CPU_CORES`.

End `start.sh` with `exec`, so the game itself gets the stop signal. When `install.sh` ends with an error, the panel says that the install failed and shows its last lines.

## game.json

```json
{
  "id": "my-game",
  "name": "My game",
  "version": "1.0.0",
  "author": "You",
  "description": "One line about the game.",
  "note": "Shown when someone makes a server, for example how big the download is.",
  "website": "https://example.com",
  "image": "debian:trixie-slim",
  "arch": ["x64", "arm64"],
  "memory": { "min_mb": 1024, "recommended_mb": 4096 },
  "ports": [
    { "id": "game", "name": "Game", "protocol": "udp", "port": 7777 },
    { "id": "admin", "name": "Console", "protocol": "tcp", "port": 7778, "private": true }
  ],
  "settings": [
    { "name": "SERVER_NAME", "label": "Server name", "default": "My server", "required": true },
    { "name": "MAX_PLAYERS", "label": "Players at most", "kind": "number", "default": "16", "min": 1, "max": 64 },
    { "name": "ADMIN_PASSWORD", "label": "Admin password", "kind": "secret", "random": true }
  ],
  "ready": "Server started",
  "stop": "stop",
  "stop_seconds": 60,
  "console": { "type": "rcon", "port": "admin", "password": "ADMIN_PASSWORD" },
  "players": { "joined": "(?P<name>.+) joined", "left": "(?P<name>.+) left" }
}
```

- **id**: small letters, numbers, `-` and `_`. Keep it the same in newer versions.
- **arch**: the processors the game has a server for. It's only offered on those.
- **ports**: the first one is what players connect to. The panel gives each server free numbers, so always use the variables in `start.sh`. A `private` port isn't opened to the network: only the panel can reach it.
- **settings**: `kind` is `text`, `number`, `switch` (`true` or `false`), `choice` (with `choices`) or `secret`. A secret isn't shown again. With `random` it gets a password by itself when it's left empty. `MAX_PLAYERS` is also shown as the number of places.
- **ready**: a piece of the line that the server writes when it's up. Until then the panel shows Starting.
- **stop**: the command that stops the server and saves the world. Without it, the server gets Ctrl+C.
- **players**: how to see in the log who comes and goes, as regular expressions with a `name` part.

### console

How the panel sends commands:

| type | For |
|---|---|
| `typed` | Games that read what's typed in their window. This is the normal one |
| `rcon` | Valve's RCON. Needs `port` (the id of a port) and `password` (the name of a setting) |
| `webrcon` | RCON over a web socket, like Rust |
| `http` | A web API with a user and password, like Palworld. See its [game.json](../games/palworld/game.json) for the list of commands |
| `none` | Games without commands |

## Share it on GitHub

A public repo can offer games to every panel. Put them in a folder `store` with an `index.json`, the way [this repo](../store) does. [`scripts/pack-store.py`](../scripts/pack-store.py) makes that folder from `games/`: copy the script and your game folders to your own repo and run it. Others then add your repo as `owner/repo` in **Games and extensions**, under **Other repos**.

The panel checks the size and the SHA-256 checksum of each file from `index.json` before it uses it.
