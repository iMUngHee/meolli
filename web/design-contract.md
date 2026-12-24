# design-contract.md

## Scope & Inheritance

The web view of meolli: the **page** that opens in the browser from a button in a Discord thread (`web/`), and the **test sky**, the first app shown in it. No parent contract. Owner: the owner of the server. Last updated 2026-12-24.

Medium: web, in the owner's browser on a phone or a computer. Toolkit: plain HTML, CSS and JavaScript for the page; three.js for the test sky.

Host ceiling, as measured in [docs/discord/web-view.md](../docs/discord/web-view.md): the app runs in a sandboxed frame without network or storage, so everything it needs is inside its one document. WebGL 2 works; in Discord's phone app the phone gave 30 frames per second, in its browser this is not measured yet. The browser's own bars take part of the height and change while scrolling, so sizes follow `100dvh`.

## Surface Type & Craft Profile

The page is a frame that recedes: an app fills it. The test sky is an instrument to watch and then to question, so it optimises for seeing the state of the whole run at a glance and for reaching a failure in two touches.

| Reference | Studied for | Capture |
|---|---|---|
| Gource, https://gource.io/ | The scene. **The direction is taken from it.** | `gource-linux.jpg`, `gource-git.jpg` |
| Vitest UI, https://vitest.dev/guide/ui | Failure report, counts, state colours, text levels | `vitest-ui.png`, `vitest-module-graph.png` |
| Perfetto UI, https://perfetto.dev/docs/visualization/perfetto-ui | The overview strip above a timeline, a selection that opens a drawer | `perfetto.png` |

Captures stay in `.agents/design/refs/` on the author's machine and are not committed. The Playwright trace viewer was a candidate; its published capture shows only the start screen, so nothing is taken from it.

## Product Context

One person, away from the computer, usually with a phone in one hand. They want to know: is it still going, did anything break, what broke, and to tell the session what to do about it. Success is understanding a failure and asking for its fix without going to the computer. Out of scope: running or stopping commands from the web, several people, several sessions in one view, drawing on the screen.

## UX Model

Screens: **Notice** (nothing to show, and why) → **View** (the app, a title strip) → **Draft** (a sheet over the view). Inside the test sky: **Sky** → **Report** (a sheet over the sky).

### Objects and actions

| Object | Open / view | Edit | Remove | Find / filter | Undo | By touch or mouse | By keyboard |
|---|---|---|---|---|---|---|---|
| View | yes: the trigger button in Discord | no: the session owns it | no: closing the tab leaves it, and it ends 10 minutes later | no: each button opens its own, any number at a time | no: open it again | yes | yes: the browser's |
| App | yes: fills the view | no | no | no | no | yes: all input goes to it | yes: focus moves into it after the strip |
| Draft | yes: the sheet shows the whole text, then the thread shows it again | yes: the text field, until it is in the thread | yes: "취소" closes the sheet; in the thread "버리기" removes the draft | no | no: nothing reached the session before the press in Discord | yes | yes: Escape closes, Ctrl+Enter sends |
| Input of an app (a move, a choice) | yes: the app shows it | no | no: it is sent | no | no: the app may offer one | yes: one touch sends it, no confirmation | yes: as the app offers it |
| Test run | yes: the sky, live | no | no | no | no | yes: drag to orbit, pinch or wheel to zoom | yes: arrow keys orbit, + and - zoom |
| Moment in the run | yes: the time bar | no | no | yes: "다음 실패" jumps to the next failure | yes: "현재로" returns to now | yes: drag the bar | yes: Left and Right step, Space plays and pauses |
| Test | yes: a touch opens its report | no | no | yes: "다음 실패" | no | yes: the nearest point within 24 px | yes: F goes from failure to failure |
| Failure output | yes: in the report | no | no | no | no | yes: scrolls; "복사" is not possible in the frame, so the text goes into the draft | yes |

Permission: only the owner can press the trigger, and only the browser that uses the link first sees the view. Any later use of the link gets a notice.

### Journeys

```text
J1: Watch a run and ask for a fix
1. Press "크게 보기" in the thread → an answer only the presser sees, with the button "브라우저에서 열기"
   and "2분 안에 한 번 열 수 있습니다."
2. Press it → the browser opens the page; the strip shows the title and "연결 중". The app loads → the sky appears with every test as a dim point; the strip shows "연결됨".
   What already happened lights up within about 2 seconds, in its order.
3. Tests finish → points light up one after another and the counts move.
4. A test fails → it flares red, a red mark appears on the time bar and a line rises above the time
   bar, in reach of the thumb: "rooms · the room opened twice ›".
5. Touch it → the camera flies to the test, the picture stops at its end, its report opens with the
   cause on top. The counts above go on.
6. Touch "고쳐 달라고 하기" → the draft sheet opens with the test's name and the end of its output.
7. Add words or leave it, touch "스레드에 올리기" → the sheet says "스레드에 올렸습니다. 거기서
   눌러야 세션이 받습니다." with the button "Discord에서 확인".
8. Touch it → Discord opens at the draft: the whole text, "세션에 보내기" and "버리기".
9. Press "세션에 보내기" → the buttons give way to "세션에 보냄" and the session answers in the thread.

J1a: Everything passes
1. J1 steps 1-3 → the last test finishes, one wave of light runs through the sky, and the
   counts read "949개 통과, 16초". Orbiting and rewinding still work.

J2: Rewind
1. In a running or finished view, drag the time bar left → points go dark in reverse order and
   the time bar shows "0:12" and the button "현재로". The counts stay those of now.
2. Play → the run replays from there. "현재로" → back to now.
3. A test fails meanwhile → the line about it rises as in J1.

J3: The draft is not wanted
1. J1 to step 8, press "버리기" → the draft goes away and the session receives nothing.
2. A second draft while one waits in the thread → the sheet says "스레드에 확인을 기다리는 글이
   있습니다." with "Discord에서 확인"; the new text is kept.

J4: Posting the draft fails
1. J1 to step 7, meolli cannot post it → "보내지 못했습니다." and "다시 시도" in the sheet; the text is kept.
2. The connection is lost before the answer → after it returns "연결이 끊겨 올라갔는지 알 수 없습니다.
   스레드를 확인한 뒤 다시 시도해 주세요." with "다시 시도"; the text is kept.

J5: No connection
1. meolli's connection drops while the view is open → the strip shows "다시 연결 중"; the app stays
   usable with what it has.
2. It returns → "연결됨", with the current state. After 30 seconds without it → "연결이 끊겼습니다"
   with "다시 연결".

J6: The view ends
1. 60 minutes after the press, or when the page comes back more than 10 minutes after it lost its
   connection (without another open view it cannot reach meolli, and J5 applies) → the strip shows "끝난 화면입니다. 스레드에서 다시 열어 주세요."
   The app stays as it was, without new data. A text in the draft sheet stays and can be
   copied, but not posted: "끝난 화면입니다. 스레드에서 다시 열어 주세요."

J10: An app that takes inputs, such as a board game
1. Touch a cell → the app shows the stone, the strip shows "보내는 중" and then "세션이 생각하는 중".
2. The session answers → its move appears in the app. The thread has one line: "웹에서 보낸 입력 12개".
3. Touch again before the answer → nothing is sent; the strip keeps "세션이 생각하는 중".
4. The input is refused → the strip says why ("화면이 바뀌어 보내지 않았습니다", "입력을 다 썼습니다.
   스레드에서 다시 여세요") and the app gets the current state again.
5. The input needs a confirmation → the sheet says "스레드에 올렸습니다. 거기서 눌러야 세션이
   받습니다." with "Discord에서 확인". Until then the strip has the button "스레드에서 확인을 기다림".

J7: The link no longer works
1. Open a link that was used, is older than 2 minutes or is incomplete → a notice: "이미 쓴 링크이거나
   시간이 지났습니다. 스레드에서 다시 열어 주세요."

J8: Opened again elsewhere
1. Press "크게 보기" again and open it on another device → both pages go on and show the same. After
   an input on one, both say "세션이 생각하는 중".

J9: The app is broken
1. The app reports nothing for 10 seconds after loading → the strip shows "앱이 응답하지 않습니다"
   with "다시 열기" and "세션에 알리기", which opens a draft that names the app.
```

## Data & State Model

The page holds: title, app document, connection state, end time, draft. A reload, which phones do by themselves, comes back to the view: the tab keeps the pass until it is closed or the view ends. Nothing else is kept.

| Screen | State | Words | Way out |
|---|---|---|---|
| Notice | no link in the address | 스레드에 있는 버튼으로 여세요. | the thread |
| Notice | used, expired or wrong link | 이미 쓴 링크이거나 시간이 지났습니다. 스레드에서 다시 열어 주세요. | the thread |
| View | opened again elsewhere | 다른 곳에서 열었습니다. | the thread |
| Draft | one already waits | 스레드에 확인을 기다리는 글이 있습니다. | Discord에서 확인 |
| Notice | meolli does not answer for 10 s | meolli에 연결할 수 없습니다. 컴퓨터가 켜져 있는지 확인해 주세요. | 다시 연결 |
| View | loading | 연결 중 | waits, then the notice above |
| Sky | live / replay / ended / no more data | 실시간 / 현재로 / 끝남 / 끊김, beside the time | time bar |
| Sky | no test yet | 테스트를 기다리는 중입니다. | fills by itself |
| Sky | build before the tests | 빌드 중입니다. | fills by itself |
| Sky | the build failed | 빌드 실패, with the first error, in the failure line; its report has the whole output | 고쳐 달라고 하기 |
| Report | output longer than 200 lines | the last 200 lines, "앞부분 N줄 생략" | none needed |
| Draft | longer than 1,500 characters | the counter turns red, "스레드에 올리기" is disabled and says why | shorten |

## Interaction Model

- Nothing keeps drawing when nothing moves. The idle turn of the sky stops at the first touch and 20 seconds after the end.
- Every action answers within 100 ms, also while data arrives.
- Touch on the sky orbits; it never scrolls the page. The time bar and the sheets take their own touches.
- Inputs that the session declared as harmless go out with one touch inside the app. Text, and inputs that start work, become a draft.
- Nothing on the page sends by itself. A draft that the app asks for opens the sheet, at most one at a time, and only after a touch or key inside the app.
- The page draws the draft sheet, not the app, and it shows the whole text that the thread will show.
- Keyboard on the desktop: Space, arrows, + and -, F (next failure), L (live), Escape. The same letters are in the buttons' tooltips.

## Visual System

Direction: **Gource's glowing seed heads, in three dimensions, over near black, with Vitest UI's report.** Dark only: the scene is light on darkness, and it is opened from a dark Discord.

| Value | | Source |
|---|---|---|
| Background | `#191919`, falling to `#0e0e10` at the edges | from Gource, linux capture; edge derived: darkened so points at the rim keep contrast |
| Sheet | `#212223`, line `#2b2b2b` | from Vitest UI |
| Text | `#dddddd`; second level `#a0a0a6` | from Vitest UI; second level derived: its `#4a4a4a` is below 4.5:1 |
| Waiting point | `#4a4a4a` | from Vitest UI's dimmed text |
| Running point | `#eab308`, pulsing | derived: Vitest UI's "RUNNING" yellow |
| Passed point | `#9fd8a4` in the scene; `#22c55c` in text | from Gource's green points; from Vitest UI |
| Failed point | `#f04444`, 2 times the size, a ring around it | from Vitest UI; size and ring so colour is not the only sign |
| Failure block | `#2b191a` behind the output | from Vitest UI |
| Branches | `#ffffff`, 14 % | from Gource |
| Glow | additive sprite, 4 times the point | from Gource |
| Primary button | `#5865f2`, text `#ffffff` | departure: Discord's own action colour, since the draft goes to Discord |
| Typeface | the system's face, Noto Sans KR for Korean; output in the system monospace | departure: nothing to load, and the page and the app look alike |
| Sizes | 17/24 title and counts, 15/22 body, 13/18 labels and output | derived: Vitest UI's three levels, raised for a phone |
| Shape | sheets 16 px at the top corners, buttons 10 px, no shadows | derived: Discord's phone sheets, seen in the owner's client |
| Spacing | step 4; 16 page edge, 12 between groups, 48 control height, 40 strip | derived: 44 px touch minimum |
| Icons | Lucide, 20 px, 2 px stroke, inline SVG | Vitest UI uses the same outline style |
| Motion | point lights in 400 ms and settles; camera flight 700 ms ease-in-out; sheet 200 ms; idle orbit 1 turn in 180 s until the first touch | derived: Gource's pace |

Signature: tests are seeds. A crate is a stem, a module a seed head laid out in a sunflower spiral, and a run in which everything passed ends with one wave of light from the root to the tips.

## Component Rules

- **Strip**: title (one line, ellipsis, whole title on touch), state with a dot and a word. It sits below the safe area and never over the app.
- **Time bar**: 48 px high at the bottom. Behind the handle, a strip shows how many tests finished in each moment, with failures as red marks (Perfetto's overview). It shows elapsed and total time and the play button.
- **Counts**: "통과 612 · 실패 1 · 남음 292". Always the totals of now, also while the picture shows an earlier moment: a count that falls looks like lost results. Figures have equal widths.
- **Failure line**: directly above the time bar, 48 px high, with the last part of the module that says something ("tests" does not) and the first line of the cause. With several failures, "실패 3 · rooms · …"; it opens the newest that was not looked at. The only red area besides the points.
- **Sheets**: above the time bar, which stays visible and usable. From the bottom on a phone, a 420 px column on the right from 900 px of width. In landscape below 500 px of height, a column on the right with 45 % of the width. A close button; they cover at most 60 % of a phone's height so the test stays visible. Focus moves into a sheet when it opens and back to what opened it when it closes.
- **Report**: first the cause, taken from the output: the message of the panic, then "왼쪽 1, 오른쪽 2" when it is a comparison, because Rust does not say which one was expected. Above it "0:05에 실패, 1.7초" in the line of the buttons; below it the test name with its module, the output without the lines of the test harness, "고쳐 달라고 하기". The cause is visible without scrolling in every size. Long names break after `_` and `::` first. Previous and next failure with "2/3" when there are several.
- **Draft**: the text field with the text, a counter, "취소" and "스레드에 올리기". The request and the cause come first, the log last.
- **Crate labels**: of two that overlap, the one farther from the camera fades out. None is drawn over a failed point.
- **Notice**: meolli's picture, one sentence, one button when there is something to do.

## Responsive & Accessibility

- From 320 px to 2560 px of width, portrait and landscape. In landscape on a phone the time bar shrinks to 40 px. Where the report does not fit, it scrolls as a whole and "고쳐 달라고 하기" stays at its bottom.
- Safe areas: `env(safe-area-inset-*)`.
- The sky has a text equivalent: a live region reads the counts at most every 10 seconds and each failure at once; the failure line and the report's buttons lead through the failures.
- `prefers-reduced-motion`: no idle orbit, no wave, no pulse; the camera jumps.
- Contrast at least 4.5:1 for text and 3:1 for points against the background, except waiting points, whose number is in the counts.

## Performance & Formatting

- The app appears within 3 seconds of the press on a phone network.
- 905 points in one draw call; 30 frames per second on the owner's phone while data arrives. Rendering stops while the page is hidden and drops to a still picture when nothing moves.
- The app document stays below 1 MB.
- Durations: `0:12` on the time bar, `41초` in text, `320ms` below one second.

## Microcopy

Korean and English, chosen by the browser's language, English as the default. The Korean words are the ones above. Draft for a fix:

```text
이 테스트를 고쳐 줘.
runtime::tests::rooms::a_room_opens_once
<the last 20 lines of the output>
```

## Do / Don't

- Do keep the page plainer than any app it shows.
- Do say who has to do what when something fails.
- Don't show an address, a token, an ID or a path of the computer in the page's own words.
- Don't imply that a draft already reached the session; only the press in Discord does.
- Don't let the app draw anything that looks like the page's strip or sheets: they lie outside its frame.

## Implementation Bridge

| Asset | Where | Size | Source |
|---|---|---|---|
| meolli's picture | notice | 96 px | the bot's picture already in `crates/discord` |
| Icons: play, pause, skip to failure, radio (live), close, send, rotate (retry) | strip, bar, sheets | 20 px | Lucide (ISC) |

Libraries: three.js 0.188.0 (MIT). `web/build.mjs` makes the page and the sky.

## Decision Log & Open Questions

- 2026-12-24, owner: be bold in what the view can do. The first app is a scene, not a table and a chart.
- 2026-12-24, owner: use Workers, and do not put the computer at risk. Text reaches a session only after the owner's press in Discord.
- 2026-12-24, delegated: Gource chosen as the direction, because a test run is a tree that changes over time, which is what Gource shows best, and it is the most striking of the three.
- 2026-12-24, owner, after trying the Activity: it opens only in a direct message, leaves a message at every start, and its share dialog lists everything. Sending became a draft with a confirm button in the thread.
- 2026-12-24, owner, after trying the browser version: opening it and the scene are fine; the second press in the thread is a pity but there is no alternative. The button "Discord에서 확인" shortens the way back.

- 2026-12-24, owner: a move in a game is a known input; hold back the dangerous ones instead of allowing the harmless ones one by one. Declared inputs go at once; only text and dangerous inputs are confirmed.

- 2026-12-24, critique of the trial: another agent used it at four sizes; sizes, overlaps, focus and load were measured separately. The scene does not delay seeing that something failed, but it delayed learning why. Hence the failure line in reach of the thumb, the cause on top of the report, counts that never fall, the report as a column in landscape, and the time bar that stays usable under it.

Decided for you:

- A view ends 60 minutes after the press; it is opened again with the same button.
- The link works once and for 2 minutes. Views stay open side by side, without a limit on their number (the owner's decision, 2026-12-24); one that nobody looks at ends after 10 minutes.
- Asking for a fix starts work on code, so it counts as dangerous: the text can be changed and is confirmed in the thread.
- Dark only.
- The view cannot stop or start a command.
- Korean and English texts.

Open:

- Does "Discord에서 확인" open the Discord app at the draft on the owner's phone and computer?
- How does the scene read on the owner's phone in daylight? Checked in the live review.
