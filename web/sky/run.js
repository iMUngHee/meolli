/**
 * Reads what `cargo nextest list --message-format oneline` and `cargo nextest run` print, one
 * line at a time. The list is optional: without it a test is known once it has ended.
 */
export const NEVER = 1e9;
export const WAITING = 0;
export const PASSED = 1;
export const FAILED = 2;

// nextest sets the status right-aligned in the first 12 columns, which test output never is.
const STATUS = /^( *(?:TRY \d+ )?([A-Z][A-Z-]*)) \[ *(> *)?([\d.]+)s\] +\([^)]*\) +(\S+) (.+)$/;
const LISTED = /^([\w-]+(?:::[\w./-]+)*) (\S+)$/;
const COLOUR = /\x1b\[[\d;]*m/g;

export function createRun() {
  const run = {
    tests: [],
    phase: "waiting",
    building: "",
    broken: null,
    began: 0,
    latest: 0,
    ended: false,
  };
  const known = new Map();
  let reading = null;
  let compiler = [];
  let compiled = false;

  function find(binary, path) {
    const id = `${binary} ${path}`;
    let test = known.get(id);
    if (!test) {
      const cut = path.lastIndexOf("::");
      test = {
        index: run.tests.length,
        crate: binary.split("::")[0],
        module: cut < 0 ? binary : `${binary}::${path.slice(0, cut)}`,
        path,
        name: path.slice(cut < 0 ? 0 : cut + 2),
        start: NEVER,
        end: NEVER,
        state: WAITING,
        output: [],
      };
      known.set(id, test);
      run.tests.push(test);
    }
    return test;
  }

  function begin(at) {
    Object.assign(run, { phase: "testing", began: at, latest: 0, broken: null });
    for (const test of run.tests) {
      Object.assign(test, { start: NEVER, end: NEVER, state: WAITING, output: [] });
    }
  }

  function finish(status, seconds, test, at) {
    const now = at - run.began;
    reading = null;
    test.start = Math.max(0, now - seconds * 1000);
    if (status === "SLOW" || status === "TERMINATING") return;
    test.end = now;
    test.output = [];
    test.state = status === "PASS" || status === "LEAK" ? PASSED : FAILED;
    if (test.state === FAILED) reading = test;
  }

  function add(at, raw) {
    const line = raw.replace(COLOUR, "");
    if (run.phase === "testing") run.latest = Math.max(run.latest, at - run.began);
    if (/^ Nextest run ID /.test(line)) return begin(at);
    if (run.phase === "testing") {
      const found = STATUS.exec(line);
      if (found?.[1].length === 12) {
        return finish(found[2], Number(found[4]), find(found[5], found[6]), at);
      }
      if (/^ +Summary \[/.test(line)) {
        run.phase = "done";
        reading = null;
      } else if (/^ +Cancell?ing due to /.test(line)) {
        reading = null;
      } else if (reading) {
        reading.output.push(line.replace(/^ {4}/, ""));
      }
      return undefined;
    }
    if (run.phase === "done") return undefined;
    const compiling = /^ +(?:Compiling|Checking|Building) (\S+)/.exec(line);
    if (compiling) {
      run.phase = "building";
      run.building = compiling[1];
      compiled = false;
      return undefined;
    }
    if (/^ +Finished /.test(line)) compiled = true;
    const listed = compiled && LISTED.exec(line);
    if (listed) return void find(listed[1], listed[2]);
    if (compiler.length || /^error(\[|:)/.test(line)) compiler.push(line);
    return undefined;
  }

  function end() {
    if (run.ended) return;
    run.ended = true;
    // Whoever started the tests stopped before they ran: the compiler has the reason.
    if (run.phase !== "testing" && run.phase !== "done" && compiler.length) {
      run.broken = { build: true, state: FAILED, output: compiler, start: 0, end: 0 };
    }
    run.phase = "done";
  }

  return { run, add, end };
}

const trimmed = (lines) => {
  const all = [...lines];
  while (all.length && !all[0].trim()) all.shift();
  while (all.length && !all.at(-1).trim()) all.pop();
  return all;
};

/** Why a test failed, in one sentence, and the two sides when it compared something. */
export function cause(test) {
  const lines = test.output;
  if (test.build) return { text: lines[0]?.replace(/^error(\[\w+\])?: */, "") ?? "" };
  const at = lines.findIndex((line) => / panicked at .+:\d+:\d+:$/.test(line));
  if (at < 0) {
    const error = lines.find((line) => /^Error: /.test(line));
    return { text: error?.slice(7) ?? "" };
  }
  const place = / panicked at (.+):(\d+):\d+:$/.exec(lines[at]);
  const from = lines.slice(at + 1);
  const stop = from.findIndex((line) => /^(note: |stack backtrace:)/.test(line));
  const said = trimmed(stop < 0 ? from : from.slice(0, stop));
  const side = (name) => said.find((line) => line.startsWith(name))?.slice(name.length);
  const [left, right] = [side("  left: "), side(" right: ")];
  const sentence = said[0] ?? "";
  // The words that every such panic has would push out the ones that matter.
  const text =
    /^(?:assertion `.*` failed|called `Result::unwrap\(\)` on an `Err` value): (.+)$/.exec(sentence)?.[1] ??
    sentence;
  return { text, left, right, place: `${place[1]}:${place[2]}` };
}

const FRAME =
  /^(?: {2}(?:stdout|stderr|output) ───|running \d+ tests?|test .+ \.\.\. FAILED|failures:|test result: .+)$/;

/** What the test itself wrote: without the lines of nextest and of the test harness. */
export function report(test, most = 200) {
  const own = `    ${test.path}`;
  const lines = trimmed(
    test.output
      .filter((line) => !FRAME.test(line) && line !== own)
      .filter((line, i, all) => line.trim() || all[i - 1]?.trim()),
  );
  return { lines: lines.slice(-most), left: Math.max(0, lines.length - most) };
}
