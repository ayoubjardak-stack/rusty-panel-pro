<p align="center"><img src="web/icon-192.png" width="112" alt="Rusty Panel Pro"></p>
<h1 align="center">Rusty Panel Pro <sup>beta</sup></h1>
<p align="center">Game servers in their own containers, for you and the people you share them with.</p>

Rusty Panel Pro is a web panel for a Linux computer. The panel is a normal app on the system, written in Rust. Every server it makes runs in its own Docker container, with a limit on memory and processor.

It's a separate app from [Rusty Panel](https://github.com/ayoubjardak-stack/rusty-panel). It can run on the same computer as CasaOS, Rusty Panel and Crafty: the panel uses port 8742, the installer picks another one when that's taken, and new servers skip every port that another program or Docker app has, also when that app is off.

## Install

On a 64-bit Linux computer (x64 or ARM64, with systemd):

```sh
curl -fsSL https://raw.githubusercontent.com/ayoubjardak-stack/rusty-panel-pro/main/install.sh | sudo bash
```

It installs Docker and Docker Compose when they're missing, starts the panel and shows its address, like `https://192.168.1.20:8742`. The browser warns about the certificate the first time: choose **Advanced**, then **Continue**. The first person to open the page makes the admin account.

| | |
|---|---|
| Update | `sudo rusty-panel-pro update` |
| Lost password | `sudo rusty-panel-pro reset-password NAME` |
| Remove it | `sudo rusty-panel-pro uninstall` |
| Another port | put `-s -- --port 9000` behind `bash` in the install line |
| Log | `sudo journalctl -u rusty-panel-pro` |

## What it does

- **Users and limits.** Each user makes their own servers, inside the number of servers, memory and processor that you give them. A user can't see or reach another user's server.
- **Renewing.** A user's server stops after 3 days unless they press Renew. You choose the number of days, and what happens to a server that isn't renewed: it stops and keeps its files, or it's deleted later. Admins' servers never have to be renewed.
- **Games.** Minecraft Java and Bedrock are built in, with plugins, mods and proxies. [Rust and Palworld](games) are extensions that the panel downloads from GitHub. You can [make one for another game](docs/GAMES.md) with three small text files.
- **Bots.** Discord bots and other programs in Python, Node.js, Rust, Go or Java. You can switch them off.
- **Your own look.** Change the name, the icon, the theme, the colours, the texts, or write your own CSS.
- Console, files, backups, schedules, two-factor sign-in, webhooks, API keys and an activity log.

## Which computer?

| | x64 | ARM64 |
|---|---|---|
| The panel | yes | yes |
| Minecraft Java, Velocity, WaterdogPE, Pumpkin | yes | yes |
| Bots | yes | yes |
| Minecraft Bedrock Dedicated Server, PocketMine-MP, BetterAltay | yes | no, their makers only offer x64 |
| Rust, Palworld | yes | no, their makers only offer x64 |

On a Raspberry Pi, Linux can't hold a server to a memory limit until you add `cgroup_enable=memory cgroup_memory=1` to the end of the line in `/boot/firmware/cmdline.txt` and restart it. Until then only admins' servers start.

## Is it safe?

The panel runs as root, because it has to talk to Docker, so keep its admin accounts safe: use strong passwords and two-factor sign-in. The servers are locked in:

- Each server has its own Linux user, and its container has no extra rights, a read-only system and only its own folder.
- Servers can't reach each other over the network, except a proxy and the servers you put behind it.
- The panel handles a server's files as that server's user, so a file that points somewhere else leads nowhere.
- The game's own scripts run inside the container, never on the computer itself.

There's no limit on disk space yet, so a user can fill the disk. Give accounts to people you trust with that.

This is a beta. Keep backups somewhere else too.

## Build it yourself

`cargo build --release` makes the panel for the computer you're on. `scripts/build-release.sh` makes the files that the installer downloads, for both processors, and `scripts/publish-downloads.sh` puts them in the `downloads` branch.

## License

© 2026 Ayoub Jardak. [GPL-3.0-only](LICENSE). It's based on Rusty Panel. The starter bots and the example extension are under the MIT license.

Not an official product of any game. The games' names belong to their owners.

https://rustypanel.vercel.app/
