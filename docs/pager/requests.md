# Requests to pager

Changes meolli would like from pager. None of them is meolli work and none blocks the meolli stages before the pager peer ([roadmap.md](../roadmap.md)). meolli depends only on pager's relay contract; these requests improve what a person sees on Discord. They are decided in the pager repository, together with any wider redesign of pager.

| Request | Why meolli wants it | Without it | Risk to pager |
|---|---|---|---|
| A relay-side query that returns, per origin ID, whether imported mail was delivered into a session's context (`delivered`) or listed by the agent (`seen`) | Show 👀 on a person's message and detect mail stuck in an inbox, which also makes hook malfunctions visible ([relay-peer.md](relay-peer.md#waiting-for-a-reply)) | meolli shows only 📨, ✅ and ⏳ | Low: a read-only command next to the relay contract; pager already records both states (`docs/reference.md:205-214`; `delivered_at` and `listed_at` in `internal/store/schema.go`) |
| A reply guarantee: mail from a person (relayed from `discord`) marked as expecting an answer, and the Stop hook reminding the session once when it ends a turn without replying to that address | Today an agent that forgets to answer leaves the person waiting with no signal | meolli's ⏳ after 10 minutes | High: touches the Stop hook used by every session |
| Automatic activity: hooks record `working` at the start of a turn and `idle` at the end, as the existing `activity` field allows | meolli could show that a session is busy instead of silent | Sessions report activity only when they choose to | Medium: hook change, but the field and its relay transport exist (`docs/reference.md` "Timer notifications and reminder rounds"; `internal/relay/relay.go:226-228`) |
| A stable session identifier in relay records, alongside the alias in `from` | Surfaces belong to the session that created them; today an alias moved with `pager claim` silently takes over its surfaces' events ([relay-peer.md](relay-peer.md#surface-ownership)) | meolli treats aliases as stable identities | Low to medium: an added descriptive record field, a version bump only if receivers must act on it |
| Investigate why hooks sometimes behave as if broken | Inbound mail depends on hooks to reach the session | ⏳ and the delivery-status query (when it exists) make the symptom visible | Investigation only |

The reply guarantee and automatic activity change the hooks every session runs, including gaebu teams, so they are the requests to weigh most carefully.
