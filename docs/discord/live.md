# Manual Discord test tier

The ordinary gate is offline. These commands use a private test guild to exercise real
Discord REST after `scripts/check.sh` passes. The manual commands send to one configured
text channel. The bot needs access to the test channel and the permissions listed in
[the connection scope](connection.md#permissions).

## First setup

Create an application in the [Discord Developer Portal](https://discord.com/developers/applications).
Enable Message Content Intent on its Bot page and save the bot token in a
private file. Use the server ID and the pager alias that should receive new
conversations. The server owner is automatically allowed. Add each additional
member with `--allow-user MEMBER_ID`.

```sh
meolli discord setup --guild SERVER_ID --agent PAGER_ALIAS --token-stdin < /path/to/private-bot-token
```

If the command prints a Discord installation link, open it and approve the
bot for that server. Run the same command again without `--token-stdin`.
Setup requests channel and permission management, message deletion, thread
management, sending, history and reactions. It checks the effective
permissions when selecting the channel. The bot's authorization omits
Administrator because that permission bypasses private channel overwrites.

Setup reuses an existing verified configuration or creates a private
`meolli` channel with its access rules in one request. It saves the
configuration, pairs the `discord` peer with the local pager store, and
installs the skill for Claude Code and Codex. Start the service with
`meolli discord serve`. On a configured machine, `meolli discord setup`
checks and restores the setup using its saved channel and default alias.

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

The test channel must deny viewing to `@everyone`, grant viewing to no role, and grant
viewing only to the listed people and the bot. The test guild must have no role with
`ADMINISTRATOR`. The client checks the guild and channel before each POST or PATCH,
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
last seed disables its active controls. Seeded surfaces have the
`local-preview` owner until pager routing is enabled.

Use `meolli discord delete MESSAGE_ID --place THREAD_ID` for an explicit
message deletion. The place defaults to the configured channel and is
verified before the request. Discord applies the bot's granted permissions.
