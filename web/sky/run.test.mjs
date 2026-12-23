import assert from "node:assert/strict";
import { test } from "node:test";
import { cause, createRun, FAILED, NEVER, PASSED, report, WAITING } from "./run.js";

const feed = (reader, lines) => lines.forEach(([at, text]) => reader.add(at, text));
const LIST = [
  [0, "   Compiling nx v0.1.0"],
  [20, "3 |"],
  [50, "    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.05s"],
  [60, "nx tests::a_room_opens_once"],
  [60, "nx::bin/nx tests::ok"],
  [60, "nx tests::slow"],
];
const START = [
  [100, "────────────"],
  [100, " Nextest run ID d41bc86b with nextest profile: default"],
  [100, "    Starting 3 tests across 2 binaries"],
];
const FAILURE = [
  [130, "        FAIL [   0.020s] (2/3) nx tests::a_room_opens_once"],
  [130, "  stderr ───"],
  [130, "    thread 'tests::a_room_opens_once' (12) panicked at src/lib.rs:13:9:"],
  [130, "    assertion `left == right` failed: the room opened twice"],
  [130, "      left: 1"],
  [130, "     right: 2"],
  [130, "            PASS [   0.001s] (1/1) nx tests::printed_by_a_test"],
  [130, "    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"],
  [130, ""],
];

test("the list names every test before one has run", () => {
  const reader = createRun();
  feed(reader, LIST);
  assert.equal(reader.run.phase, "building");
  assert.deepEqual(
    reader.run.tests.map(({ crate, module, name, state }) => [crate, module, name, state]),
    [
      ["nx", "nx::tests", "a_room_opens_once", WAITING],
      ["nx", "nx::bin/nx::tests", "ok", WAITING],
      ["nx", "nx::tests", "slow", WAITING],
    ],
  );
});

test("a run gives each test its times, its state and its output", () => {
  const reader = createRun();
  feed(reader, [
    ...LIST,
    ...START,
    [110, "        PASS [   0.005s] (1/3) nx::bin/nx tests::ok"],
    ...FAILURE,
    [900, "        SLOW [>  0.700s] (───) nx tests::slow"],
  ]);
  const [failed, ok, slow] = reader.run.tests;
  assert.equal(reader.run.tests.length, 3);
  assert.deepEqual([ok.start, ok.end, ok.state], [5, 10, PASSED]);
  assert.deepEqual([failed.start, failed.end, failed.state], [10, 30, FAILED]);
  assert.deepEqual([slow.start, slow.end, slow.state], [100, NEVER, WAITING]);
  assert.equal(reader.run.latest, 800);
  assert.deepEqual(cause(failed), {
    text: "the room opened twice",
    left: "1",
    right: "2",
    place: "src/lib.rs:13",
  });
  assert.equal(report(failed, 2).left, 4);
});

test("the summary's repeated failures change nothing", () => {
  const reader = createRun();
  feed(reader, [
    ...START,
    ...FAILURE,
    [200, "     Summary [   0.100s] 3 tests run: 2 passed, 1 failed, 0 skipped"],
    [200, "        FAIL [   0.020s] (2/3) nx tests::a_room_opens_once"],
    [200, "error: test run failed"],
  ]);
  reader.end();
  assert.equal(reader.run.tests[0].end, 30);
  assert.equal(reader.run.broken, null);
  assert.equal(reader.run.phase, "done");
});

test("a failure that passes when tried again has passed", () => {
  const reader = createRun();
  feed(reader, [
    ...START,
    [130, "  TRY 1 FAIL [   0.020s] (───) nx tests::ok"],
    [160, "  TRY 2 PASS [   0.020s] (1/3) nx tests::ok"],
  ]);
  assert.equal(reader.run.tests[0].state, PASSED);
  assert.equal(reader.run.tests[0].end, 60);
});

test("code that does not compile is the failure", () => {
  const reader = createRun();
  feed(reader, [
    [0, "   Compiling nx v0.1.0"],
    [10, "error[E0308]: mismatched types"],
    [10, " --> src/lib.rs:4:5"],
    [20, "error: could not compile `nx` (lib test) due to 1 previous error"],
  ]);
  reader.end();
  assert.equal(cause(reader.run.broken).text, "mismatched types");
  assert.equal(reader.run.broken.output.length, 3);
});

test("a second run in the same stream starts over", () => {
  const reader = createRun();
  feed(reader, [...START, ...FAILURE, [500, " Nextest run ID 2 with nextest profile: default"]]);
  assert.equal(reader.run.tests[0].state, WAITING);
  assert.deepEqual([reader.run.began, reader.run.latest], [500, 0]);
});

test("a panic without a message and an error returned by the test have a cause", () => {
  const plain = { output: ["thread 'a' (1) panicked at a.rs:1:2:", "assertion failed: room.open", "note: x"] };
  assert.equal(cause(plain).text, "assertion failed: room.open");
  const unwrap = ["thread 'a' (1) panicked at a.rs:1:2:", 'called `Result::unwrap()` on an `Err` value: Timeout'];
  assert.equal(cause({ output: unwrap }).text, "Timeout");
  assert.equal(cause({ output: ["Error: \"no such room\""] }).text, "\"no such room\"");
  assert.equal(cause({ output: [] }).text, "");
});

test("the report leaves out what the test harness prints", () => {
  const reader = createRun();
  feed(reader, [
    ...START,
    [130, "        FAIL [   0.020s] (2/3) nx tests::opens"],
    ...[
      "  stdout ───",
      "",
      "    running 1 test",
      "    opening",
      "    test tests::opens ... FAILED",
      "",
      "    failures:",
      "",
      "    failures:",
      "        tests::opens",
      "",
      "    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out",
      "",
      "  stderr ───",
      "",
      "    Error: \"boom\"",
      "",
      "  Cancelling due to test failure: 13 tests still running",
    ].map((line) => [130, line]),
  ]);
  assert.deepEqual(report(reader.run.tests[0]).lines, ["opening", "", "Error: \"boom\""]);
});
