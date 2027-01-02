<p align="center"><img src="web/icon-192.png" width="112" alt="Rusty Panel Pro"></p>
<h1 align="center">Rusty Panel Pro <sup>beta</sup></h1>
<p align="center">Game servers in their own containers, for companies that give or sell them to customers.</p>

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

- **Plans.** Make plans in Admin settings, Hosting, each with its price, number of servers, memory, processor and disk. Customers see theirs in My plan and can ask for another one, and you answer. The panel takes no money: you get paid your own way.
- **Customers.** One page with everyone who has an account: who is online, when they were last here, their plan and what they use. A customer can't see or reach another customer's server.
- **Renewing.** A customer's server stops when it isn't renewed in time, and keeps its files unless you choose otherwise. Each plan has its own number of days. Customers press Renew themselves, or only you do, like after a payment. Without a plan it's every 3 days, or Auto: big servers renew sooner and small ones later. Admins' servers never have to be renewed.
- **Creating accounts.** Switch this on in Admin settings, New accounts, and the sign-in page gets a button to create an account. You let each person in first, or turn on Auto accept.
- **Stopping empty servers.** A server can stop by itself when nobody is on it: after 10 minutes, or your own time. Set it for all servers in Admin settings, Hosting, or for one server under Timers on its page.
- **Bans.** Ban a customer for some days or for good, and let Auto ban block addresses that try too many passwords.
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

It's off until you switch it on in Admin settings, New accounts. A new account is always a normal customer, never an admin. It starts on the plan you pick, or with your normal limits.

- New accounts wait in Customers until you let them in. With Auto accept new accounts they're in at once, and then anyone who can open your panel can run programs on your computer, inside containers and your limits. Set a disk limit first.
- The form asks for a Gmail address. You can allow any address, or only your own domains. Each address can have one account.
- The panel sends no mail, so nobody checks that an address is really theirs. Only admins and the customer see it. It isn't in the activity log, in webhooks or in extensions.
- One place can make 3 accounts an hour, the whole panel 30, and it stops at the number of users you pick (50 at first). Behind a web server of your own, have it send `X-Forwarded-For`, or the panel counts everybody as one place.

## Bans, and who they can't hit

- A banned customer is signed out at once. Their API keys stop, their servers stop and can't be started, and their email can't make a new account. No files are deleted. When the ban ends they get everything back, with the renewal time they had left.
- Auto ban blocks an internet address, not an account. Who is signed in there stays signed in, and the real customer can sign in from anywhere else. It skips addresses that an admin or three customers used in the last day, because those are offices and homes.
- Behind a web server of your own, have it send `X-Forwarded-For`. Without it everybody seems to come from that server, and Auto ban does nothing.
- You can't ban yourself. If another admin banned you, `sudo rusty-panel-pro reset-password NAME` on the computer ends that ban.

## When a server stops by itself

Only when you turned that on, and only when the server itself says that nobody is on. Its files stay. Java servers are asked the way the game's server list does it, Bedrock servers with `list`, and Rust and Palworld through their own consoles. A server that doesn't answer keeps running, like one with `enable-status=false`. So do bots, proxies and the servers behind a proxy. Admins' own servers have a switch of their own. A customer can pick a shorter time than yours for their server, not a longer one. After a restart of the panel the minutes start again.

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
