# Changelog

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
