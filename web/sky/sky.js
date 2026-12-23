import { cause, createRun, FAILED, NEVER, PASSED, report } from "./run.js";
import { createScene } from "./scene.js";
import { clock, wordsFor } from "./words.js";

const $ = (id) => document.getElementById(id);
const words = wordsFor(navigator.language);
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
const DRAFT_LIMIT = 1400;
const SETTLED = 2500;

document.documentElement.lang = words === wordsFor("ko") ? "ko" : "en";
for (const element of document.querySelectorAll("[data-word]")) {
  element.textContent = words[element.dataset.word];
}
for (const element of document.querySelectorAll("[data-name]")) {
  const name = words[element.dataset.name];
  element.setAttribute("aria-label", name);
  if (element.dataset.press) element.title = `${name} (${element.dataset.press})`;
}

let reader = createRun();
let port;
let arrived = 0;
let cut = false;
let built = 0;
let rebuild;
// `now` is the moment that the picture shows. While `live` it follows what is known.
const time = { now: 0, live: true, playing: true, still: 0, speed: 1 };
let wave = -100;
let waved = false;
let shown;
let opener;
let flown = false;
let endedAt = 0;
const looked = new Set();
const told = new Set();

const scene = createScene($("sky"), $("labels"), { calm, onMove: wake });

const failures = () => {
  const { tests, broken } = reader.run;
  const list = tests.filter((test) => test.state === FAILED).sort((a, b) => a.end - b.end);
  return broken ? [broken, ...list] : list;
};
const testing = () => reader.run.phase === "testing" && !cut;
const length = () =>
  reader.run.latest + (testing() ? Math.max(0, performance.now() - arrived) : 0);
const atNow = () => time.live || time.now >= reader.run.latest;

// Names may break after "_" and "::" before they break anywhere else.
function breakable(element, name) {
  const pieces = name.split(/(?<=_|::)/);
  element.replaceChildren(
    ...pieces.flatMap((piece, i) => (i ? [document.createElement("wbr"), piece] : [piece])),
  );
}

/* Drawing. Nothing is drawn while nothing moves. */

let asked = false;
let last = 0;
let painted = 0;
let settle;
function wake() {
  if (asked) return;
  asked = true;
  requestAnimationFrame(frame);
}

function advance(passed) {
  const { latest } = reader.run;
  if (!time.playing || time.now >= latest) {
    time.still = Math.min(time.still + passed, SETTLED);
    return time.still < SETTLED;
  }
  const rate = Math.max(1, latest / 40_000);
  let step = passed * rate;
  if (time.live) {
    const behind = latest - time.now;
    step = Math.min(behind * (1 - Math.exp(-passed / 450)), passed * Math.max(1, latest / 2200));
    if (calm || behind - step < 1) step = behind;
  }
  time.speed = Math.max(1, time.live ? step / Math.max(passed, 1) : rate);
  time.still = 0;
  time.now += step;
  // Adding the last step may miss the end by a rounding error, which would never stop.
  if (latest - time.now < 1) time.now = latest;
  if (time.now >= latest) arriveAtNow();
  return true;
}

function arriveAtNow() {
  const { run } = reader;
  time.live = true;
  if (!run.ended) return;
  time.playing = false;
  if (!waved && !calm && run.tests.length && run.tests.every((test) => test.state === PASSED)) {
    wave = 0;
  }
  waved = true;
}

function frame(at) {
  asked = false;
  const passed = Math.min(at - last, 100);
  last = at;
  const flowing = advance(passed);
  if (wave >= 0) {
    wave += passed * 0.055;
    if (wave > scene.radius + 20) wave = -100;
  }
  if (endedAt && at - endedAt > 20_000) scene.rest();
  const beating =
    !calm &&
    time.playing &&
    reader.run.tests.some((test) => test.start <= time.now && test.end > time.now);
  const moving = scene.draw(
    at,
    {
      uNow: time.now,
      uStill: time.still * time.speed,
      uFlash: 400 * time.speed,
      uWave: wave,
      uPicked: shown?.index ?? -1,
      uBeat: beating ? Math.sin(at / 160) : 0,
    },
    failures().filter((test) => test.at && test.end <= time.now),
  );
  if (at - painted > 66) {
    painted = at;
    paint();
  } else {
    clearTimeout(settle);
    settle = setTimeout(paint, 80);
  }
  if (flowing || moving || beating || wave >= 0) wake();
}

const track = $("track").firstElementChild;
const slider = $("moment");

function drawTrack(total, now) {
  const ratio = Math.min(devicePixelRatio, 2);
  const [width, height] = [track.clientWidth, track.clientHeight];
  if (!width) return;
  track.width = width * ratio;
  track.height = height * ratio;
  const pen = track.getContext("2d");
  pen.scale(ratio, ratio);
  const count = Math.max(1, Math.floor(width / 3));
  const bins = new Array(count).fill(0);
  const { tests } = reader.run;
  for (const test of tests) {
    if (test.end < NEVER) bins[Math.min(count - 1, Math.floor((test.end / total) * count))] += 1;
  }
  const most = Math.max(...bins, 1);
  const base = height - 14;
  const head = (now / total) * width;
  bins.forEach((bin, i) => {
    pen.fillStyle = i * 3 <= head ? "#9fd8a4" : "#5a5a60";
    const tall = bin ? 2 + (base - 6) * Math.sqrt(bin / most) : 1;
    pen.fillRect(i * 3, base - tall, 2, tall);
  });
  pen.fillStyle = "#f04444";
  for (const test of tests) {
    if (test.state === FAILED) pen.fillRect((test.end / total) * width - 1.5, 2, 3, base - 2);
  }
  pen.fillStyle = "#5a5a60";
  pen.fillRect(0, base + 3, width, 2);
  pen.fillStyle = "#dddddd";
  pen.fillRect(0, base + 3, head, 2);
  pen.beginPath();
  pen.arc(Math.min(Math.max(head, 6), width - 6), base + 4, 6, 0, 7);
  pen.fill();
}

function stateWord() {
  const { run } = reader;
  if (!atNow()) return words.toNow;
  if (run.ended) return words.ended;
  if (cut) return words.cut;
  return run.phase === "building" ? words.building : words.live;
}

function text(id, value) {
  if ($(id).textContent !== String(value)) $(id).textContent = value;
}

function paint() {
  const { run } = reader;
  const [passed, failed] = [PASSED, FAILED].map(
    (state) => run.tests.filter((test) => test.state === state).length,
  );
  const left = run.tests.length - passed - failed;
  const over = run.ended && !run.broken;
  const clean = over && passed > 0 && !failed && !left;

  $("counts").hidden = !run.tests.length;
  $("each").hidden = clean;
  $("all").hidden = !clean;
  if (clean) text("all", words.allPassed(passed, run.latest));
  text("passed", passed);
  text("failures", failed);
  $("failed").hidden = !failed;
  text("left", left);
  text("leftWord", over ? words.unrun : words.left);
  $("remaining").hidden = over && !left;

  const note = run.tests.length || run.broken ? "" : noteFor(run);
  $("note").hidden = !note;
  text("note", note);

  $("bar").hidden = !run.latest;
  const total = Math.max(length(), 1);
  const now = atNow() && testing() ? total : time.now;
  drawTrack(total, now);
  slider.value = (now / total) * 1000;
  slider.setAttribute("aria-valuetext", clock(now));
  text("now", clock(now));
  text("total", ` / ${clock(total)}`);
  const replaying = time.playing && !time.live;
  $("glyph").setAttribute("d", replaying ? "M8 5v14M16 5v14" : "M7 4v16l13-8z");
  const act = replaying ? words.pause : words.play;
  $("play").setAttribute("aria-label", act);
  $("play").title = `${act} (Space)`;
  text("state", stateWord());
  $("live").className = atNow() ? (testing() ? "on" : "") : "away";
  $("live").disabled = atNow();
  paintAlarm();
}

function noteFor(run) {
  if (run.ended) return words.nothing;
  return run.phase === "building" ? words.buildingName(run.building) : words.waiting;
}

// Most modules of tests are called "tests", which says nothing.
const placeOf = ({ module }) => module.split("::").findLast((part) => !/^tests?$/.test(part));
const why = (test) => cause(test).text || words.noCause;

function paintAlarm() {
  const list = failures();
  const newest = list.findLast((test) => !looked.has(test)) ?? list.at(-1);
  const hide = !newest || Boolean(shown);
  $("alarm").hidden = hide;
  if (hide) return;
  const parts = newest.build
    ? [words.buildFailed]
    : [`${words.failed}${list.length > 1 ? ` ${list.length}` : ""}`, placeOf(newest)];
  text("alarmWhere", parts.join(" · "));
  text("alarmWhy", why(newest));
  $("alarm").onclick = () => look(newest);
}

/* The report. */

function look(test) {
  if (!test.build) {
    Object.assign(time, { playing: false, live: false, still: 0, speed: 1 });
    time.now = test.end;
  }
  open(test);
  if (test.at) {
    flown = true;
    scene.visit(test, free());
  }
  wake();
}

/** The part of the picture that neither the counts nor the report cover. */
function free() {
  const sheet = $("report").getBoundingClientRect();
  const beside = sheet.left > 40;
  const bottom = beside ? $("bar").getBoundingClientRect().top : innerHeight - sheet.height - barHeight();
  return { left: 0, top: 56, width: beside ? sheet.left : innerWidth, height: bottom - 56 };
}
const barHeight = () => $("bar").getBoundingClientRect().height;

function open(test) {
  if (!shown) opener = document.activeElement;
  shown = test;
  if (test.state === FAILED) looked.add(test);
  const { run } = reader;
  const failed = test.state === FAILED;
  const found = failed ? cause(test) : {};
  $("cause").hidden = !failed;
  $("cause").textContent = failed ? why(test) : "";
  const compared = failed && found.left !== undefined && found.right !== undefined;
  $("sides").hidden = !compared;
  $("sides").replaceChildren(
    ...(compared ? words.sides(found.left, found.right) : []).map((side) => {
      const element = document.createElement("span");
      element.textContent = side;
      return element;
    }),
  );
  breakable($("name"), test.build ? words.buildFailed : test.name);
  breakable($("where"), test.build ? run.building : test.module);
  $("result").textContent = resultOf(test);
  $("result").className = failed ? "bad" : test.state === PASSED ? "good" : "";
  const { lines, left } = failed ? report(test) : { lines: [], left: 0 };
  $("output").hidden = !lines.length;
  $("output").textContent = [...(left ? [`${words.cutOff(left)}\n`] : []), ...lines].join("\n");
  $("ask").hidden = !failed;
  const list = failures();
  $("steps").hidden = !failed || list.length < 2;
  text("place", `${list.indexOf(test) + 1}/${list.length}`);
  $("report").classList.add("open");
  $("report").scrollTop = 0;
  $("output").scrollTop = 0;
  $("report").focus({ preventScroll: true });
  paint();
}

function resultOf(test) {
  if (test.build) return "";
  if (test.state === FAILED) return words.failedAt(test.end, test.end - test.start);
  if (test.state === PASSED) return `${words.passed}, ${words.passedIn(test.end - test.start)}`;
  if (reader.run.ended) return words.unrun;
  return test.start < NEVER ? words.running : words.notRun;
}

function close() {
  if (!shown) return;
  shown = undefined;
  $("report").classList.remove("open");
  if (flown) scene.home();
  else scene.centre();
  flown = false;
  paint();
  const back = opener?.id === "alarm" && !$("alarm").hidden ? opener : $("sky");
  back.focus({ preventScroll: true });
  wake();
}

function step(by) {
  const list = failures();
  if (!list.length) return;
  const at = list.indexOf(shown);
  look(at < 0 ? list.at(by > 0 ? 0 : -1) : list[(at + by + list.length) % list.length]);
}

function ask() {
  const { text: said, left, right, place } = cause(shown);
  const head = [
    shown.build ? words.askBuild : words.askTest,
    ...(shown.build ? [] : [`${shown.module}::${shown.name}`]),
    ...(said ? [said] : []),
    ...(left !== undefined && right !== undefined ? [words.sides(left, right).join(", ")] : []),
    ...(place ? [place] : []),
  ];
  let draft = head.join("\n").slice(0, DRAFT_LIMIT);
  const log = [];
  for (const line of report(shown, 20).lines.reverse()) {
    if (draft.length + log.join("\n").length + line.length + 3 > DRAFT_LIMIT) break;
    log.unshift(line);
  }
  if (log.length) draft += `\n\n${log.join("\n")}`;
  port?.postMessage({ draft });
}

/* The time bar. */

function seek(to) {
  time.now = Math.min(Math.max(to, 0), reader.run.latest);
  Object.assign(time, { live: false, playing: false, still: 0, speed: 1 });
  wake();
}

function toggle() {
  if (!reader.run.latest) return;
  if (time.playing && !time.live) time.playing = false;
  else {
    if (atNow()) time.now = 0;
    Object.assign(time, { playing: true, live: false, still: 0 });
  }
  wake();
}

function toNow() {
  time.live = true;
  time.playing = true;
  wake();
}

slider.addEventListener("input", () => seek((slider.value / 1000) * Math.max(length(), 1)));
$("play").addEventListener("click", toggle);
$("live").addEventListener("click", toNow);
$("close").addEventListener("click", close);
$("ask").addEventListener("click", ask);
$("before").addEventListener("click", () => step(-1));
$("after").addEventListener("click", () => step(1));

/* Touch and keys on the sky. */

let pressed;
$("sky").addEventListener("pointerdown", (event) => {
  pressed = event.isPrimary
    ? { x: event.clientX, y: event.clientY, at: event.timeStamp }
    : undefined;
});
$("sky").addEventListener("pointerup", (event) => {
  if (!pressed || !event.isPrimary) return;
  const moved = Math.hypot(event.clientX - pressed.x, event.clientY - pressed.y);
  const quick = event.timeStamp - pressed.at < 500;
  pressed = undefined;
  if (moved >= 8 || !quick) return;
  const test = scene.pick(event.clientX, event.clientY, event.pointerType === "mouse" ? 14 : 24);
  if (!test) return close();
  open(test);
  scene.uncover(test, free());
  wake();
});

// The page's sheet takes the focus away. When it comes back it belongs where it was.
let focused;
addEventListener("focusin", (event) => (focused = event.target));
addEventListener("focus", () => {
  if (document.activeElement === document.body) focused?.focus({ preventScroll: true });
});

const keys = {
  f: () => step(1),
  l: toNow,
  Escape: close,
  ArrowLeft: () => scene.turn(-0.12, 0),
  ArrowRight: () => scene.turn(0.12, 0),
  ArrowUp: () => scene.turn(0, -0.12),
  ArrowDown: () => scene.turn(0, 0.12),
  "+": () => scene.zoom(0.12),
  "=": () => scene.zoom(0.12),
  "-": () => scene.zoom(-0.14),
};
addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  const inside = event.target !== $("sky") && event.target !== document.body;
  if (event.key === " " && event.target.tagName !== "BUTTON") {
    event.preventDefault();
    toggle();
  } else if (!(inside && event.key.startsWith("Arrow"))) {
    keys[event.key]?.();
  }
});
addEventListener("resize", () => {
  scene.resize();
  paint();
});

/* What the page passes on. */

function build() {
  rebuild = undefined;
  built = reader.run.tests.length;
  scene.build(reader.run.tests);
  wake();
}

function take({ from, lines, ended }) {
  if (from === 0) {
    if (shown) close();
    reader = createRun();
    Object.assign(time, { now: 0, live: true, playing: true, still: 0 });
    [waved, endedAt, built] = [false, 0, 0];
    looked.clear();
    told.clear();
  }
  const { began } = reader.run;
  for (const [at, line] of lines) reader.add(at, line);
  if (ended) reader.end();
  const { run } = reader;
  if (run.began !== began) Object.assign(time, { now: 0, live: true, playing: true });
  arrived = performance.now();
  if (run.ended && !endedAt) endedAt = arrived;
  if (time.live && time.now >= run.latest) arriveAtNow();
  if (run.tests.length !== built) {
    // Without a list the tests appear one by one, and each time everything has to move.
    if (!built) build();
    else rebuild ??= setTimeout(build, 1000);
  } else {
    scene.refresh();
  }
  for (const test of failures()) {
    if (told.has(test)) continue;
    told.add(test);
    $("failure").textContent = words.spokenFailure(test.build ? words.buildFailed : test.name, why(test));
  }
  wake();
}

// While tests run the clock goes on, also when no line comes.
setInterval(() => {
  if (testing() && run().latest && !document.hidden) paint();
}, 250);
setInterval(() => {
  const { tests } = run();
  if (!tests.length || !testing()) return;
  const [passed, failed] = [PASSED, FAILED].map(
    (state) => tests.filter((test) => test.state === state).length,
  );
  $("spoken").textContent = words.spoken(passed, failed, tests.length - passed - failed);
}, 10_000);
function run() {
  return reader.run;
}

addEventListener("message", (event) => {
  if (event.source !== parent || !event.ports[0] || port) return;
  [port] = event.ports;
  port.onmessage = ({ data }) => {
    if (data.lines) take(data.lines);
    if (data.ended) {
      cut = true;
      paint();
    }
  };
  port.postMessage({ ready: true });
});
paint();
