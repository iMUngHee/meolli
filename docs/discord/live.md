# Manual Discord test tier

The ordinary gate is offline. These commands use a private test guild to exercise real
Discord REST after `scripts/check.sh` passes. The manual commands send to one configured
text channel. The bot needs access to the test channel and the permissions listed in
[the connection scope](connection.md#permissions).

## First setup

Create an application in the [Discord Developer Portal](https://discord.com/developers/applications)
and save its bot token in a private file. Then run setup:

```sh
meolli discord setup --token-stdin < /path/to/private-bot-token
```

If the command prints a link, open it, pick the server and approve the bot.
Setup notices the approval within a few seconds and goes on by itself. It
waits up to 10 minutes; afterwards run the same command again. Approving is
the only step in Discord, and a bot that is already in a server skips it.

Setup uses the only server the bot is in. With several it lists them, and
`--guild SERVER_ID` chooses one. It turns on the Message Content Intent when it
is missing. The server owner is automatically allowed. Add each additional
member with `--allow-user MEMBER_ID`. Setup requests channel and permission
management, message deletion and pinning, thread and webhook management,
sending, files, history and reactions. It checks the effective permissions when selecting the channel. The
bot's authorization omits Administrator because that permission bypasses
private channel overwrites, except for a whole server.

Setup reuses an existing verified configuration or creates a private
`talk` channel with its access rules in one request. It saves the
configuration, pairs the `discord` peer with the local pager store, and
installs the skill for Claude Code and Codex.

It also finishes the look: the channel's topic and a pinned guide, the bot's
picture, banner and description, and the webhook and avatars with which
sessions speak under their own names. It fills in only what is missing, so
running it again changes nothing and what you chose yourself stays. In a server
that is for meolli only, add `--own-server` to give the server meolli's name and
icon too. Setup asks for the permission to manage the server only then. A step
that Discord refuses is named, and setup goes on without it.

meolli serves its home channel, that channel's threads and direct messages with the
allowed people. `meolli discord setup --whole-server` opens every other channel of the
server to it, and `--home-only` closes them again. The choice is saved. Setup then also
prints a link that makes the bot an administrator. That is optional: without it, meolli
does not see channels that are private to others. What this changes about who can read
and who is heard is in [Access control](connection.md#access-control).

In such a server a session can also list and create channels and use the rest of the
server's API:

```sh
meolli discord channels
meolli discord channel my-project --topic "Everything about my-project"
meolli discord api GET guilds/SERVER_ID/roles
```

To open apps that sessions make in your browser, set up the
[web view's Worker](web-view.md#set-up-the-worker). Everything else works without it.

On Linux with systemd, setup then installs the user service `meolli.service`,
which runs `meolli discord serve`, starts at login and restarts after a
failure. `journalctl --user -u meolli` shows its messages, and `systemctl --user
disable --now meolli` turns it off. The unit names the program that ran setup,
so run setup again after moving it. `--no-service` leaves the service out.

On Windows, setup registers the task `meolli-<your SID>` in Task Scheduler,
which does the same through `meolli-service.exe`. That program must be in the
folder of `meolli.exe`; `cargo install --locked --path crates/meolli` puts both
there. Messages go to `service.log` beside the [state](#durable-connection-smoke).
In PowerShell, this turns the service off:

```powershell
$task = "meolli-$([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"
Stop-ScheduledTask $task
Disable-ScheduledTask $task
```

Windows does not replace a program that runs, so stop the task before
installing another version, then run setup again.

Elsewhere start the connection with `meolli discord serve`.

On a configured machine, `meolli discord setup` checks and restores the setup
using its saved channel.

An unresolved channel creation is checked again on each run. If it still
cannot be found, inspect the selected server before passing
`--retry-channel-create`. Use the same `MEOLLI_CONFIG` path for setup and
serve when overriding the default configuration.

## Local configuration

Put `config.json` in `$XDG_CONFIG_HOME/meolli` or `~/.config/meolli`. It is an object with
`guild` and `channel` as decimal Discord ID strings, and `allowed_users` as an array of
Discord user ID strings that includes the guild owner. The `MEOLLI_CONFIG` environment
variable can point to a different config file. The bot token is read from the file
`token` in the default meolli configuration directory, readable only by its owner.
Keep both files outside the repository.

`whole_server`, set by setup, serves every channel of the guild.

Without it, the test channel must deny viewing to `@everyone`, grant viewing to no role, and grant
viewing only to the listed people and the bot. The test guild must have no role with
`ADMINISTRATOR` except the bot's own. The client checks the guild and channel before each POST or PATCH,
including rate-limit retries. This test does not need a pager peer or a Gateway session.

## Post, edit and retire

Build with `cargo build --locked -p meolli`. On Linux the native TLS backend uses the system OpenSSL libraries and their development headers. Use the checked fixtures in
[the live cases](../../crates/meolli/tests/fixtures/live/).

```sh
target/debug/meolli check crates/meolli/tests/fixtures/live/create.txt
target/debug/meolli discord post crates/meolli/tests/fixtures/live/create.txt
target/debug/meolli discord edit ID crates/meolli/tests/fixtures/live/update.txt --previous crates/meolli/tests/fixtures/live/create.txt
target/debug/meolli discord edit ID crates/meolli/tests/fixtures/live/retire.txt --previous crates/meolli/tests/fixtures/live/create.txt --previous crates/meolli/tests/fixtures/live/update.txt
```

Replace `ID` with the Discord message ID returned by the post. The edit should show the
new text on the same message. The retirement should leave that text and ID in place
and disable the Acknowledge button. An edit replays the supplied complete earlier
bodies in the order given. It changes the surface only. The relay owns prose delivery
during an edit.

A privacy refusal means the configured guild, channel or permissions failed the check.
A 401 or 403 reports its Discord status and code. An uncertain create means Discord
may have accepted the message. Inspect the test channel before issuing another create.


## Durable connection smoke

If `meolli discord setup` installed the service, run
`systemctl --user stop meolli` first and `systemctl --user start meolli`
afterwards. On Windows, use `Stop-ScheduledTask $task` and `Start-ScheduledTask
$task` with the name [from setup](#first-setup). Otherwise both processes act on
the same Discord events.

Use the same configuration and an empty, private state directory for each
independent test. Start the service and look for `Discord Gateway ready`.
Stop it with Ctrl-C and start it again with the same state to observe
`Discord Gateway resumed`. The service keeps its SQLite state under
`$XDG_STATE_HOME/meolli` or `~/.local/state/meolli`.

```sh
target/debug/meolli discord serve
target/debug/meolli discord thread MESSAGE_ID "meolli runtime verification"
target/debug/meolli discord serve --seed crates/meolli/tests/fixtures/live/create.txt --place THREAD_ID
target/debug/meolli discord serve --seed crates/meolli/tests/fixtures/live/update.txt --place THREAD_ID
target/debug/meolli discord serve --seed crates/meolli/tests/fixtures/live/retire.txt --place THREAD_ID
```

Use an existing message in the configured channel for `MESSAGE_ID`. The
thread command returns `THREAD_ID`. Run one service at a time against the
same state. The second seed changes the existing thread message and the
last seed disables its active controls. Seeded surfaces belong to
`local-preview`, which receives no clicks; `--agent PAGER_ALIAS` names another
owner.

Use `meolli discord delete MESSAGE_ID --place THREAD_ID` for an explicit
message deletion. The place defaults to the configured channel and is
verified before the request. Discord applies the bot's granted permissions.
