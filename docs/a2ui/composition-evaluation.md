# Composition evaluation

This is the stage 3c baseline run on 2026-12-07, using the generated skill from
`ee7c7be`. The [roadmap](../roadmap.md#composition-evaluation) defines the task
matrix, thresholds and owner rubric. The exact briefs and the task-specific
acceptance checks are kept in [compose-tasks.json](../checks/compose-tasks.json).

| Client | Model | First response | Within two corrections | Checklist | Discord receipt |
| --- | --- | ---: | ---: | ---: | ---: |
| Claude Code 2.1.337 | `claude-opus-5-5` | 28/30 | 30/30 | 27/30 | 30/30 |
| Codex CLI 0.174.0 | `gpt-6.2-sol` | 30/30 | 30/30 | 27/30 | 30/30 |

Each client contributed 27 distinct fresh sessions for its 30 rows. The three
task 10 continuations reused the matching task 3 session. Task 8 rendered the
invitation, final review and success in sequence before the retirement reply.
Claude required one correction each on its first task 3 and third task 1. All six original task 4 responses dispatched distinct retry and abort actions.
Each retry button was primary. The initial brief named the destructive abort
style but omitted the checklist's requirement for a secondary retry button.

The task 4 brief now specifies both styles. Both models repeated that task in
three new sessions each, with the original skill, binaries and scoring checks.
All six corrected responses passed first try, rendered a secondary retry and
danger abort, dispatched both actions and received Discord receipts. The
other nine briefs were unchanged. Substituting the six corrected task 4
attempts gives the following cohort for owner scoring.

| Model | First response | Within two corrections | Checklist | Discord receipt |
| --- | ---: | ---: | ---: | ---: |
| `claude-opus-5-5` | 28/30 | 30/30 | 30/30 | 30/30 |
| `gpt-6.2-sol` | 30/30 | 30/30 | 30/30 | 30/30 |

The initial run and targeted repeat remain separate local records. Discord
returned the original message ID for all six task 10 edits and through both
edits and retirement in all six task 8 runs.

The owner directed the agents to carry the evaluation through completion.
Mifo applied the four rubric criteria to the Claude cohort and Take applied
them to the Codex cohort. Both used the confirmed deliveries and saved
render and action evidence, including intermediate revisions. The scores
are reviewer judgments delegated by the owner.

| Model | Scored | Median | Zero points for interaction |
| --- | ---: | ---: | ---: |
| `claude-opus-5-5` | 30 | 8/8 | 0 |
| `gpt-6.2-sol` | 30 | 8/8 | 0 |

Examples of deductions include a confirmation control that can send empty
select values before the person chooses them, and job steps whose typographic
hierarchy gives little emphasis to the current step. Every task kept a
successful interaction or update path. Both model cohorts meet the stage 3
numerical targets.

## Reproduce the run

Build the CLI and offline example with
`cargo build --locked -p meolli --examples --bins`. Use a private working
directory for the evaluated skill and run. The generated skill is available
from `meolli skill install`. The runner passes the exact skill text on the
first turn, followed by the schema of every component, because the models
have no tools here to look one up with `meolli schema`. It takes the returned
body from each model client.

```sh
python3 docs/checks/compose.py generate --run "$RUN_DIR" --skill "$SKILL_FILE" --meolli target/debug/meolli
python3 docs/checks/compose.py inspect --run "$RUN_DIR" --probe target/debug/examples/compose_interactions
python3 docs/checks/compose.py summary --run "$RUN_DIR"
```

For the Discord part, use the [private test channel configuration](../discord/live.md).
The explicit publish command sends to Discord and journals each operation
before invoking the CLI. Inspect any delivery marked unresolved before trying
it again or editing the affected message.

```sh
python3 docs/checks/compose.py publish --run "$RUN_DIR" --meolli target/debug/meolli --config "$DISCORD_CONFIG"
python3 docs/checks/compose.py rubric --run "$RUN_DIR" --config "$DISCORD_CONFIG"
```

The rubric CSV starts with blank score columns. The owner or their delegated reviewer scores each posted
attempt on fit, Discord component choice, density and interaction wiring,
each on a scale from 0 to 2. Keep the run directory and scored copy private.
