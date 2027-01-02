# Changelog

## 0.1.0-beta.6

- A playit.gg extension: players can join without opening ports on your router. It runs playit.gg's own program in a Docker container next to each server you connect.
- Add it in Games and extensions, Panel extensions. You need your own playit.gg account. Its page shows the steps, what to fill in on playit.gg, and the address for your players.
- Extensions can run a helper program next to a server, when you allow it. It shares that one server's network and gets none of its files.
- After an update nothing changes until you add the extension.

## 0.1.0-beta.5

- A timer that stops a server when nobody is on it: 10 minutes, or your own time. Each server can have its own.
- Find it on a server's page under Timers, or in its Schedule tab. The page counts down the minutes while nobody is on. The server keeps its files.
- It works for admins' own servers too, with a switch in Admin settings, Hosting.
- A customer can make the time of their server shorter than yours, not longer.
- After an update nothing changes until you turn it on.

## 0.1.0-beta.4

- Made for hosting companies: plans with a price, a page of all your customers, bans, auto ban, and servers that stop when nobody plays.
- Plans in Admin settings, Hosting: a name, a price, servers, memory, processor, disk, and how often a customer's servers are renewed. Customers see theirs in My plan and can ask for another one. The panel takes no money.
- A plan can be renewed by the customers themselves, or only by you, like after a payment.
- Customers (it was Users) shows everyone with an account, who is online and when each was last here.
- Ban a customer for some days or for good. Their servers stop, their files stay, and their renewal time stands still until the ban ends.
- Auto ban blocks an internet address for a while after too many wrong passwords or new accounts. It never locks an account, so strangers can't keep a real customer out.
- A warning when a customer's server works at full power for hours with nobody on it.
- Servers can stop by themselves when nobody plays. Each plan can have its own time.
- Auto accept new accounts is a switch of its own. You also pick the plan they start on, and which email domains are fine.
- Your company's name and support contact for customers, and two-factor sign-in for everyone if you want it.
- Ten wrong passwords used to lock the account for ten minutes. Now they only stop the place they came from.
- After an update everything stays as it was. Plans, auto stop, auto ban and the warning are off until you set them.

## 0.1.0-beta.3

- People can create an account on the sign-in page with their Gmail, when you switch it on. Bedrock servers run on ARM computers too.
- Creating accounts is off until an admin turns it on in Admin settings, New accounts. New accounts are normal users, and wait until an admin lets them in.
- Users have an email address. Only admins and the user see it, and they can sign in with it.
- Mojang's Bedrock server runs on ARM through Box64. It's slower there than on x64.
- After an update everything stays as it was.

## 0.1.0-beta.2

- Disk limits for users and servers, Auto limits that fit your computer, and Auto renewal: big servers renew sooner, small ones later.
- A server with a disk limit can't write past it, also not with uploads or backups. Nothing is deleted when it's full.
- Admins pick the limits, or let the panel divide the computer's memory, processor and disk between a number of users.
- Changing the renewal time never takes time away from servers that are running.
- Closing the browser during a backup, a restore or a copy doesn't stop it halfway any more.
- An upload that doesn't fit says so before it starts.
- After an update everything stays as it was. Pick a disk limit in Admin settings, Limits and renewals.

## 0.1.0-beta.1

- First beta of Rusty Panel Pro: a Linux app that runs every game server in its own Docker container.

What's in it:

- One-line install for x64 and ARM64. It installs Docker and Docker Compose when they're missing.
- Users with their own servers, and limits on servers, memory and processor.
- Servers of users have to be renewed, every 3 days unless the owner picks another number. The owner picks what happens to a server that isn't renewed: stop and keep it (the normal choice), or delete it.
- Minecraft Java and Bedrock are built in. Rust and Palworld are extensions, downloaded from GitHub, and other games can be added the same way.
- Admins can change the icon, the name, the theme and the texts, switch bots off, and take server types away or add new ones.
- A new look with 8 themes that also works on a phone.
