import { createLines } from "./lines.js";
import { createLink, isInput, single } from "./link.js";
import { wordsFor } from "./words.js";

const $ = (id) => document.getElementById(id);
const words = wordsFor(navigator.language);
const LONGEST = 1500;
const SILENCE = 10_000;
const REMARK = 5000;
/** How long a browser counts a touch as recent, at most. */
const ACTIVE = 5000;
// Outlives a reload, which phones do by themselves, and goes when the tab is closed.
// Each name has its own, because one tab may go back from one view to another.
const KEPT = "pass " + location.pathname;
const MESSAGE = /^https:\/\/discord\.com\/channels\/(?:@me|\d+)\/\d+\/\d+$/;

document.documentElement.lang = words.lang;
for (const element of document.querySelectorAll("[data-word]")) {
  element.textContent = words[element.dataset.word];
}

const ticket = location.hash.slice(1);
history.replaceState(null, "", location.pathname);

let state = "connecting";
let view;
let ends;
let port;
let loaded = false;
let silent;
let remark;
let forget;
/** The app's input that nobody has answered yet. */
let asking = false;

const lines = createLines((message) => port.postMessage({ lines: message }));

const link = createLink({
  address: new URL("/view", location.href.replace(/^http/, "ws")).href,
  ticket,
  pass: ticket ? undefined : (sessionStorage.getItem(KEPT) ?? undefined),
  needsApp: () => !loaded,
  on: {
    state(next) {
      state = next;
      if (["unknownLink", "ended", "replaced"].includes(next)) finish();
      show();
    },
    open({ app, frame }) {
      if (app) load(app);
      hear(frame);
      // What was sent before the connection was lost may have arrived or not. The view would
      // show an input that did, and a draft that did has opened its own face of the sheet.
      asking = false;
      if (sheet.sending) Object.assign(sheet, { sending: false, trouble: "unsure" });
      show();
    },
    frame: hear,
  },
});

/* What meolli says. */

function hear(frame) {
  if (frame.view) {
    const before = view;
    view = frame.view;
    link.keep(view.pass);
    sessionStorage.setItem(KEPT, view.pass);
    clearTimeout(ends);
    ends = setTimeout(() => link.end("ended"), view.endsInMs);
    if (view.waiting) asking = false;
    if (view.draft && view.draft.url !== before?.draft?.url && before) posted();
    tell();
    show();
  }
  if (frame.lines && !lines.take(frame.lines)) link.again();
  if (frame.refused) {
    if (frame.refused.what === "draft") {
      sheet.sending = false;
      sheet.trouble = frame.refused.reason;
      show();
      // The button lost the focus while it was disabled.
      if ($("draft").open) $("post").focus();
    } else {
      refuse(frame.refused.reason);
    }
  }
}

function finish() {
  clearTimeout(ends);
  sessionStorage.removeItem(KEPT);
  port?.postMessage({ ended: true });
}

/* The app. */

const app = $("app");

function load(address) {
  loaded = false;
  port = undefined;
  lines.forget();
  $("broken").hidden = true;
  clearTimeout(silent);
  app.src = address;
}

app.addEventListener("load", () => {
  // The frame is empty before it gets its address.
  if (!app.getAttribute("src") || port) return;
  const channel = new MessageChannel();
  port = channel.port1;
  port.onmessage = ({ data }) => listen(data);
  app.contentWindow.postMessage("port", "*", [channel.port2]);
  silent = setTimeout(() => {
    $("broken").hidden = false;
    show();
  }, SILENCE);
});

function tell() {
  if (loaded) port.postMessage({ view: { state: view.state, data: view.data, waiting: view.waiting } });
}

let back;
/** Nothing on the page has the focus. */
const idle = () => !$("draft").open && document.activeElement === document.body;

// Until when a touch or a key was one of the page's own, which the app may not use.
let own = 0;
/** The app has the focus back, but the last press was still one of the page's own. */
let early = false;
for (const kind of ["pointerdown", "keydown"]) {
  addEventListener(
    kind,
    ({ code }) => {
      // Escape is the one key that a browser does not count.
      if (code !== "Escape") own = performance.now() + ACTIVE;
      // Nothing on the page takes a key while the app waits for the focus.
      early = kind === "keydown" && code !== "Tab" && Boolean(back) && idle();
      if (early) app.focus();
      // So that the next touch in the app moves the focus there, which `blur` tells.
      else if (document.activeElement === app) app.blur();
    },
    { capture: true },
  );
}
addEventListener("blur", () => {
  if (document.activeElement === app && !early) own = 0;
});
/** Whether the person has just touched the app or pressed a key there. */
function touched() {
  if (!navigator.userActivation?.isActive) return false;
  if (performance.now() > own) return true;
  if (early && !remark) {
    say(words.tooEarly);
    show();
  }
  return false;
}

function listen(data) {
  const message = single(data);
  if (!message) return;
  if (message.ready && !loaded) {
    loaded = true;
    clearTimeout(silent);
    $("broken").hidden = true;
    tell();
    lines.ready();
    if (["ended", "replaced"].includes(state)) port.postMessage({ ended: true });
    show();
  }
  if (!loaded || !(message.input || message.draft) || !touched()) return;
  if (message.input) enter(message.input);
  if (typeof message.draft === "string" && !$("draft").open) propose(message.draft);
}

function enter(input) {
  if (asking || view.waiting) return refuse("busy");
  if (!isInput(input)) return refuse("undeclared");
  const { name, values, state: seen } = input;
  asking = link.send({ input: { name, values, state: seen } });
  if (!asking) return refuse("failed");
  remark = undefined;
  show();
}

function refuse(reason) {
  asking = false;
  if (reason !== "busy") say(words.refusals[reason] ?? words.refusals.failed);
  port?.postMessage({ refused: { reason } });
  tell();
  show();
}

function say(text) {
  remark = text;
  clearTimeout(forget);
  forget = setTimeout(() => {
    remark = undefined;
    show();
  }, REMARK);
}

/* The sheet with the text for the session. */

const sheet = { proposal: "", sending: false, posted: false, trouble: undefined };
const field = $("text");
const size = () => [...field.value].length;

function propose(text) {
  const proposal = [...text].slice(0, LONGEST).join("");
  // The same proposal again keeps what the person had written.
  if (proposal !== sheet.proposal || sheet.posted) field.value = proposal;
  Object.assign(sheet, { proposal, sending: false, posted: false, trouble: undefined });
  show();
  openSheet();
  field.scrollTop = 0;
}

function openSheet() {
  // Closing the sheet would give the focus back to the app, as a touch there does.
  app.blur();
  $("draft").showModal();
}

function post() {
  if ($("post").disabled) return;
  sheet.trouble = undefined;
  sheet.sending = link.send({ draft: { text: field.value } });
  if (!sheet.sending) sheet.trouble = "failed";
  show();
}

/** Something waits in the thread: the text of the sheet, or an input that starts work. */
function posted() {
  Object.assign(sheet, { sending: false, posted: true, trouble: undefined });
  asking = false;
  show();
  if (!$("draft").open) openSheet();
  $("discord").focus();
}

/** Leads to the message in Discord, and nowhere else. */
function lead(element, draft) {
  if (draft && MESSAGE.test(draft.url)) element.href = draft.url;
  else element.removeAttribute("href");
}

function showSheet() {
  const draft = view?.draft;
  const over = ["ended", "replaced"].includes(state);
  const waits = draft?.state === "waiting" && !over;
  const count = size();
  const writing = !sheet.posted;
  $("write").hidden = !writing;
  $("count").textContent = `${count.toLocaleString()} / ${LONGEST.toLocaleString()}`;
  $("count").className = count > LONGEST ? "bad" : "";
  let note = "";
  if (!writing) note = words.drafts[draft?.state] ?? "";
  else if (over) note = words.states[state];
  else if (waits) note = words.oneWaits;
  else if (count > LONGEST) note = words.tooLong(count - LONGEST);
  else if (sheet.trouble) note = words.draftTroubles[sheet.trouble] ?? words.draftTroubles.failed;
  $("news").textContent = note;
  $("news").className = writing && (sheet.trouble || count > LONGEST) ? "bad" : "";
  $("discord").hidden = !waits;
  lead($("discord"), draft);
  $("post").hidden = !writing || waits;
  $("post").disabled =
    sheet.sending || !writing || waits || over || state !== "open" || !field.value.trim() || count > LONGEST;
  $("post").textContent = sheet.sending
    ? words.posting
    : ["failed", "unsure"].includes(sheet.trouble)
      ? words.again
      : words.post;
  $("cancel").textContent = writing ? words.cancel : words.close;
}

field.addEventListener("input", () => {
  if (sheet.trouble === "text") sheet.trouble = undefined;
  showSheet();
});
$("draft").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) post();
});
$("post").addEventListener("click", post);
$("cancel").addEventListener("click", () => $("draft").close());
/**
 * Gives the focus back to the app once a press on the page no longer counts, which the app must
 * not use. Until then the focus stays here, so that the next touch in the app shows.
 */
function giveBack() {
  clearTimeout(back);
  back = undefined;
  const left = own - performance.now();
  if (left > 0) back = setTimeout(giveBack, left);
  else if (idle()) app.focus();
}
$("draft").addEventListener("close", giveBack);
$("draft").addEventListener("click", (event) => {
  if (event.target === $("draft")) $("draft").close();
});

/* The strip and the notices. */

function status() {
  if (state !== "open") return [words.states[state], state === "lost" ? "busy" : "off"];
  if (remark) return [remark, "bad"];
  if (asking) return [words.sending, "busy"];
  if (view?.waiting) return [words.thinking, "busy"];
  if (!$("broken").hidden) return [words.broken, "bad"];
  if (!loaded) return [words.states.connecting, "busy"];
  return [words.states.open, "on"];
}

function notice() {
  if (state === "unknownLink") return [words.states.unknownLink];
  if (app.getAttribute("src")) return undefined;
  if (state === "offline") return [words.noMeolli, true];
  if (state === "ended" || state === "replaced") return [words.states[state]];
  return undefined;
}

function show() {
  const wall = notice();
  $("notice").hidden = !wall;
  document.body.classList.toggle("noticed", Boolean(wall));
  if (wall) {
    $("reason").textContent = wall[0];
    $("retry").hidden = !wall[1];
  }
  document.title = view?.title || "meolli";
  $("title").textContent = view?.title ?? "meolli";
  const [word, kind] = status();
  $("state").textContent = word;
  $("state").className = kind;
  $("reconnect").hidden = state !== "offline";
  const draft = view?.draft;
  $("waits").hidden = state !== "open" || draft?.state !== "waiting";
  lead($("waits"), draft);
  showSheet();
}

$("title").addEventListener("click", () => $("title").classList.toggle("whole"));
for (const id of ["retry", "reconnect"]) $(id).addEventListener("click", () => link.again());
$("reopen").addEventListener("click", () => {
  loaded = false;
  link.again();
});
$("report").addEventListener("click", () => propose(words.brokenDraft(view?.title ?? "")));
document.addEventListener("visibilitychange", () => {
  if (!document.hidden) link.hurry();
});

if (ticket || sessionStorage.getItem(KEPT)) {
  show();
  link.connect();
} else {
  document.body.classList.add("noticed");
  $("notice").hidden = false;
  $("reason").textContent = words.noTicket;
}
