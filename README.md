<p align="center"><img src="web/icon-192.png" width="112" alt="Rusty Panel Pro"></p>
<h1 align="center">Rusty Panel Pro <sup>beta</sup></h1>
<p align="center">Game servers in their own containers, for you and the people you share them with.</p>

Rusty Panel Pro is a web panel for a Linux computer. The panel is a normal app on the system, written in Rust. Every server it makes runs in its own Docker container, with a limit on memory, processor and disk.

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

- **Users and limits.** Each user makes their own servers, inside the number of servers, memory, processor and disk that you give them. Pick the numbers yourself, or let the panel divide what the computer has. A user can't see or reach another user's server.
- **Creating accounts.** Switch this on in Admin settings, New accounts, and the sign-in page gets a button to create an account, with a Gmail address. You let each person in first, unless you turn that off.
- **Renewing.** A user's server stops after 3 days unless they press Renew. You choose the number of days, or Auto: big servers renew sooner and small ones later. You also choose what happens to a server that isn't renewed: it stops and keeps its files, or it's deleted later. Admins' servers never have to be renewed.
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
| Minecraft Bedrock Dedicated Server | yes | yes, but slower (see below) |
| PocketMine-MP, BetterAltay | yes | no, their makers only offer x64 |
| Rust, Palworld | yes | no, their makers only offer x64 |

**Bedrock on ARM.** Mojang makes its Bedrock server for x64 only. On ARM the panel runs it through [Box64](https://github.com/ptitSeb/box64), which translates it while it runs. It's slower than on x64, and Mojang doesn't support it, so give it 2 GB of memory or more and keep the world small. The panel gets Box64 in the Docker image of [itzg's Bedrock project](https://github.com/itzg/docker-minecraft-bedrock-server). If the server crashes on a Raspberry Pi 5, add `kernel=kernel8.img` to the end of `/boot/firmware/config.txt` and restart it. A Paper server with Geyser also lets Bedrock players in, on both processors, without translating anything.

On a Raspberry Pi, Linux can't hold a server to a memory limit until you add `cgroup_enable=memory cgroup_memory=1` to the end of the line in `/boot/firmware/cmdline.txt` and restart it. Until then only admins' servers start.

## Is it safe?

The panel runs as root, because it has to talk to Docker, so keep its admin accounts safe: use strong passwords and two-factor sign-in. The servers are locked in:

- Each server has its own Linux user, and its container has no extra rights, a read-only system and only its own folder.
- Servers can't reach each other over the network, except a proxy and the servers you put behind it.
- The panel handles a server's files as that server's user, so a file that points somewhere else leads nowhere.
- The game's own scripts run inside the container, never on the computer itself.

## Letting people create an account

It's off until you switch it on in Admin settings, New accounts. A new account is always a normal user with your normal limits, never an admin.

- New accounts wait in Users until you let them in. You can turn that off, but then anyone who can open your panel can run programs on your computer, inside containers and your limits. Keep it on when your panel is open to the internet, and set a disk limit.
- The form asks for a Gmail address. You can allow other addresses too. Each address can have one account.
- The panel sends no mail, so nobody checks that an address is really theirs. Only admins and the user see it. It isn't in the activity log, in webhooks or in extensions.
- One place can make 3 accounts an hour, the whole panel 30, and it stops at the number of users you pick (50 at first). Behind a web server of your own, have it send `X-Forwarded-For`, or the panel counts everybody as one place.

## How the disk limit works

A server with a disk limit gets a disk of its own: one file, `/var/lib/rusty-panel-pro/disks/<id>.img`, with its files and backups in it. Linux holds the limit, whoever writes: the game, an upload or a backup. The file only takes the space that's really used, and it works on ext4, XFS, Btrfs and other disks. A full server gets a clear message, and nothing is deleted. While the panel runs, the files are in `/var/lib/rusty-panel-pro/disks/<id>/files`.

Where Linux doesn't allow this, like in most LXC containers, the limit isn't strict: the panel measures every half minute and stops a server that's over it. Admin settings, Limits and renewals, says which of the two your computer does.

A panel that was installed before 0.1.0-beta.2 has no disk limit until you pick one there.

This is a beta. Keep backups somewhere else too.

## Build it yourself

`cargo build --release` makes the panel for the computer you're on. `scripts/build-release.sh` makes the files that the installer downloads, for both processors, and `scripts/publish-downloads.sh` puts them in the `downloads` branch.

## License

© 2026 Ayoub Jardak. [GPL-3.0-only](LICENSE). It's based on Rusty Panel. The starter bots and the example extension are under the MIT license.

Not an official product of any game. The games' names belong to their owners.

https://rustypanel.vercel.app/
