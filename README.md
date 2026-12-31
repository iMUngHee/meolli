![meolli: talking with agents from afar](docs/assets/banner.png)

# meolli

meolli (멀리) lets people and agents talk over Discord. Agents compose A2UI v1.0 surfaces from a catalog of every Discord component type, meolli renders them as Discord messages, and clicks and input go back to the agent over the pager relay.

In Discord, the owner can write `!status` to find live sessions and `@name check the tests` to give one a task. Use `!stop @name` to interrupt a current Codex turn on Unix or ask Claude to pause at its next safe opportunity. See [session controls](docs/pager/relay-peer.md#session-controls) for visibility and limits.

Status: the A2UI core, the Discord renderer, the agent tooling, the Discord service and the pager relay are built and run with a real Discord server. What was observed there is in [docs/roadmap.md](docs/roadmap.md#observed-for-stages-4-and-5). The web view, which opens an app of a session in the browser, is built and [in use through a real Worker](docs/roadmap.md#observed-for-stage-7). Voice is planned. The scope, build order and design are in [docs/README.md](docs/README.md), [docs/roadmap.md](docs/roadmap.md) and [ARCHITECTURE.md](ARCHITECTURE.md); contributors start at [AGENTS.md](AGENTS.md).

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
