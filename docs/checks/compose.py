#!/usr/bin/env python3
"""Run the headless composition matrix from docs/roadmap.md."""

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import uuid

MODELS = ("claude", "codex")
RETURN_BODY = (
    "Return exactly the complete message body for meolli to deliver. "
    "The harness invokes meolli check and handles delivery, so answer directly without tools."
)


def json_file(path, value):
    """Keep each finished record intact across a restart."""
    stage = path.with_suffix(".tmp")
    stage.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")
    stage.replace(path)


def model_reply(model, prompt, session, turn_dir):
    (turn_dir / "prompt.txt").write_text(prompt)
    if model == "claude":
        cli = ["claude", "-p", "--tools", "", "--strict-mcp-config",
               "--mcp-config", '{"mcpServers":{}}',
               "--output-format", "stream-json", "--verbose"]
        if session is None:
            cli.extend(("--session-id", str(uuid.uuid4())))
        else:
            cli.extend(("--resume", session))
    else:
        cli = ["codex", "exec", "--sandbox", "read-only",
               "--color", "never", "--disable", "shell_tool", "--disable",
               "multi_agent", "--disable", "hooks", "--disable", "artifact",
               "-c", "mcp_servers={}"]
        if session is not None:
            cli.append("resume")
        cli.extend(("--skip-git-repo-check",
                    "--output-last-message", str(turn_dir / "body.txt")))
        if session is not None:
            cli.append(session)
        cli.append("-")
    result = subprocess.run(cli, cwd=turn_dir.parent.parent, input=prompt, text=True,
                            capture_output=True, timeout=480, check=False,
                            env={k: v for k, v in os.environ.items() if k != "MEOLLI_CONFIG"})
    (turn_dir / "stdout.log").write_text(result.stdout)
    (turn_dir / "stderr.log").write_text(result.stderr)
    if result.returncode:
        raise RuntimeError(f"{model} exited {result.returncode}; see the turn logs")
    if model == "claude":
        events = [json.loads(line) for line in result.stdout.splitlines() if line]
        init = next(x for x in events if x.get("type") == "system" and x.get("subtype") == "init")
        end = next(x for x in reversed(events) if x.get("type") == "result")
        if end.get("is_error"):
            raise RuntimeError("Claude reported a failed run; see the turn logs")
        (turn_dir / "body.txt").write_text(end["result"])
        return init["model"], init["session_id"]
    banner = result.stderr + "\n" + result.stdout
    model_id = re.search(r"^model: (.+)$", banner, re.MULTILINE)
    thread_id = re.search(r"^session id: ([-0-9a-f]+)$", banner, re.MULTILINE)
    if not model_id or not thread_id or not (turn_dir / "body.txt").is_file():
        raise RuntimeError("Codex result metadata or body missing; see the turn logs")
    return model_id[1], thread_id[1]


def evaluate_group(args, task_book, skill, model, replicate, start_task):
    group = args.run / model / f"{replicate:02d}-{start_task:02d}"
    group.mkdir(parents=True, mode=0o700, exist_ok=True)
    session = None
    model_id = None
    passed_bodies = []
    tasks = (3, 10) if start_task == 3 else (start_task,)
    for number in tasks:
        task_dir = group / f"task-{number:02d}"
        task_dir.mkdir(exist_ok=True)
        record_path = task_dir / "result.json"
        if record_path.is_file():
            record = json.loads(record_path.read_text())
            for key in ("session", "model_id"):
                if record.get(key) is None:
                    raise ValueError(f"ambiguous resume in {task_dir}; retain and inspect the logs")
            session, model_id = record["session"], record["model_id"]
            passed_bodies.extend(record["accepted"])
            continue
        record = {"task": number, "replicate": replicate, "model": model,
                  "model_id": model_id, "session": session, "prior": passed_bodies.copy(),
                  "accepted": [], "repairs": 0, "turns": [], "status": "in_progress"}
        if number == 10 and not passed_bodies:
            record["status"] = "prior_task_failed"
            json_file(record_path, record)
            continue
        try:
            for turn, brief in enumerate(task_book[str(number)]["prompts"], 1):
                question = f"{RETURN_BODY}\n\n{brief}"
                if session is None:
                    question = f"{skill}\n\n{question}"
                while True:
                    attempt = task_dir / f"{turn}-{record['repairs']}"
                    attempt.mkdir()
                    previous_session = session
                    actual_model, session = model_reply(model, question, session, attempt)
                    if previous_session is not None and previous_session != session:
                        raise RuntimeError("a continuation opened a different session")
                    if model_id is not None and model_id != actual_model:
                        raise RuntimeError("model identifier changed within the session")
                    model_id = actual_model
                    record.update(session=session, model_id=model_id)
                    body = attempt / "body.txt"
                    check = subprocess.run([args.meolli, "check", body], text=True,
                                           capture_output=True, timeout=30, check=False)
                    (attempt / "check.log").write_text(check.stderr)
                    relative = str(body.relative_to(args.run))
                    record["turns"].append({"body": relative, "exit": check.returncode,
                                           "model_id": actual_model, "session": session})
                    if check.returncode == 0:
                        record["accepted"].append(relative)
                        break
                    if check.returncode != 1 or not check.stderr.startswith("meolli error"):
                        raise RuntimeError("meolli check did not return a validation diagnostic")
                    if record["repairs"] == 2:
                        break
                    record["repairs"] += 1
                    question = f"{check.stderr}\nReturn the corrected complete body for this turn only."
                if check.returncode:
                    record["status"] = "check_failed"
                    break
            else:
                record["status"] = "check_passed"
                passed_bodies.extend(record["accepted"])
        except (RuntimeError, OSError, ValueError, KeyError, StopIteration, subprocess.TimeoutExpired) as exc:
            record.update(status="infrastructure_error", error=str(exc))
        json_file(record_path, record)


def component_schemas(meolli):
    """The schemas a session looks up with `meolli schema`; the models here have no tools."""
    catalog = Path(__file__).parents[2] / "crates/discord-render/catalog/discord.json"
    names = json.loads(catalog.read_text())["components"]
    return "\n" + subprocess.check_output([meolli, "schema", *names], text=True)


def generate(args):
    task_file = Path(__file__).with_name("compose-tasks.json")
    book = json.loads(task_file.read_text())
    skill = args.skill.read_text() + component_schemas(args.meolli)
    args.run.mkdir(parents=True, mode=0o700, exist_ok=True)
    fingerprint = {p: hashlib.sha256(f.read_bytes()).hexdigest() for p, f in
                   (("skill", args.skill), ("tasks", task_file), ("meolli", args.meolli))}
    manifest = args.run / "manifest.json"
    if manifest.exists():
        if json.loads(manifest.read_text()) != fingerprint:
            raise SystemExit("The skill, tasks or binary changed. Use a new run directory.")
    else:
        json_file(manifest, fingerprint)
        (args.run / "SKILL.md").write_text(skill)
        (args.run / "compose-tasks.json").write_bytes(task_file.read_bytes())
        json_file(args.run / "clients.json", {
            model: subprocess.check_output([model, "--version"], text=True).strip()
            for model in MODELS
        })
    first_tasks = tuple(int(n) for n in book if n != "10")
    groups = [(model, replicate, task) for replicate in range(1, 4)
              for task in first_tasks for model in MODELS]
    json_file(args.run / "matrix.json", [
        {"model": model, "replicate": replicate, "task": task}
        for model, replicate, first in groups
        for task in ((3, 10) if first == 3 else (first,))
    ])
    groups = [group for group in groups if group[0] in args.models
              and (args.groups is None or group[2] in args.groups)]
    with ThreadPoolExecutor(args.jobs) as pool:
        jobs = {pool.submit(evaluate_group, args, book, skill, *group): group for group in groups}
        for job in as_completed(jobs):
            model, replicate, task = jobs[job]
            job.result()
            print(f"{model} replicate {replicate} task group {task} recorded", flush=True)


def records(root):
    for path in sorted(root.glob("*/*/task-*/result.json")):
        yield path.parent, json.loads(path.read_text())


def summarize(args):
    rows = list(records(args.run))
    for model in MODELS:
        selected = [(d, r) for d, r in rows if r["model"] == model]
        passed = [(d, r) for d, r in selected if r["status"] == "check_passed"]
        first = sum(r["repairs"] == 0 for _, r in passed)
        ids = sorted({r["model_id"] for _, r in selected if r["model_id"]})
        delivered = 0
        for directory, record in passed:
            final = receipt_file(directory, len(record["accepted"]))
            if final.is_file() and json.loads(final.read_text())["status"] == "confirmed":
                delivered += 1
        infra = sum(r["status"] == "infrastructure_error" for _, r in selected)
        print(f"{model} {','.join(ids)} rows={len(selected)} first={first} "
              f"corrected={len(passed)} delivered={delivered} infra={infra}")


def inspect(args):
    for directory, record in records(args.run):
        if record["status"] != "check_passed":
            continue
        bodies = [args.run / body for body in record["prior"] + record["accepted"]]
        replay = subprocess.run([args.probe, *bodies], text=True, capture_output=True,
                                timeout=30, check=False)
        if replay.returncode:
            json_file(directory / "interactions.json",
                      {"error": replay.stderr.strip(), "exit": replay.returncode})
            continue
        evidence = json.loads(replay.stdout)
        if len(evidence["steps"]) != len(bodies):
            raise ValueError(f"missing replay steps in {directory}")
        json_file(directory / "interactions.json", evidence)


def receipt_file(directory, turn):
    return directory / f"delivery-{turn}.json"


def deliver(meolli, directory, turn, command, expected, previous_id):
    """Journal before taking a network effect and never repeat a started request."""
    journal = receipt_file(directory, turn)
    if journal.exists():
        saved = json.loads(journal.read_text())
        return saved["id"] if saved["status"] == "confirmed" else None
    try:
        journal.with_suffix(".started").mkdir()
    except FileExistsError:
        return None
    json_file(journal, {"status": "in_flight", "expected": expected})
    output = directory / f"delivery-{turn}.stdout"
    error = directory / f"delivery-{turn}.stderr"
    try:
        with output.open("xb") as stdout, error.open("xb") as stderr:
            result = subprocess.run([meolli, "discord", *command], stdout=stdout,
                                    stderr=stderr, timeout=180, check=False)
    except (OSError, subprocess.TimeoutExpired) as exc:
        json_file(journal, {"status": "unresolved", "error": str(exc), "expected": expected})
        return None
    receipts = [line.split() for line in output.read_text().splitlines()]
    matching = [fields[-1] for fields in receipts
                if len(fields) == 3 and fields[0] == expected and fields[-1].isdecimal()]
    if result.returncode or len(matching) != 1:
        json_file(journal, {"status": "unresolved", "exit": result.returncode,
                            "expected": expected, "receipts": receipts})
        return None
    message_id = matching[0]
    if previous_id is not None and previous_id != message_id:
        json_file(journal, {"status": "unresolved", "expected": expected, "receipts": receipts})
        return None
    json_file(journal, {"status": "confirmed", "id": message_id, "receipts": receipts})
    return message_id


def publish(args):
    os.environ["MEOLLI_CONFIG"] = str(args.config)
    candidates = list(records(args.run))
    for directory, record in candidates:
        if record["status"] == "check_passed" and not (directory / "interactions.json").is_file():
            raise SystemExit(f"Missing offline evidence in {directory}. Run inspect first.")
    for directory, record in candidates:
        if record["status"] != "check_passed":
            continue
        history = [args.run / body for body in record["prior"]]
        message_id = None
        if record["task"] == 10:
            predecessor = receipt_file(directory.parent / "task-03", 1)
            if predecessor.is_file():
                message_id = json.loads(predecessor.read_text()).get("id")
            if not message_id:
                print(f"{directory.name}: missing task 3 receipt in {directory.parent.name}",
                      flush=True)
                continue
        for turn, name in enumerate(record["accepted"], 1):
            body = args.run / name
            if message_id is None:
                command = ["post", body]
            else:
                command = ["edit", message_id, body]
                for previous in history:
                    command.extend(("--previous", previous))
            expected = "retired" if record["task"] == 8 and turn == 4 else "surface"
            message_id = deliver(args.meolli, directory, turn, command, expected, message_id)
            if message_id is None:
                break
            history.append(body)
        print(f"{record['model']} replicate {record['replicate']} task {record['task']}: "
              f"{'confirmed' if message_id else 'delivery unresolved'}", flush=True)


def rubric(args):
    import csv

    target = json.loads(args.config.read_text())
    if not all(isinstance(target.get(key), str) and target[key].isdecimal()
               for key in ("guild", "channel")):
        raise ValueError("expected the same guild and channel config used for Discord delivery")
    all_records = {(r["model"], r["replicate"], r["task"]): (d, r)
                   for d, r in records(args.run)}
    matrix = json.loads((args.run / "matrix.json").read_text())
    output = args.run / "owner-rubric.csv"
    with output.open("x", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["Client", "Model", "Repeat", "Task", "Check", "Delivery",
                         "Discord message", "Offline render and dispatch", "Fit (0-2)",
                         "Discord components (0-2)", "Density (0-2)", "Interactions (0-2)"])
        for row in matrix:
            key = (row["model"], row["replicate"], row["task"])
            found = all_records.get(key)
            if not found:
                writer.writerow([key[0], "", key[1], key[2], "unrun"])
                continue
            directory, record = found
            final = receipt_file(directory, len(record["accepted"]))
            confirmed = json.loads(final.read_text()).get("id") if final.is_file() else None
            link = (f"https://discord.com/channels/{target['guild']}/{target['channel']}/{confirmed}"
                    if confirmed else "")
            evidence = directory / "interactions.json"
            writer.writerow([key[0], record["model_id"], key[1], key[2], record["status"],
                             "confirmed" if confirmed else "unconfirmed", link,
                             evidence if evidence.is_file() else "", "", "", "", ""])
    print(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(required=True)
    run = sub.add_parser("generate", help="compose and run the stateless offline check")
    run.add_argument("--run", type=lambda path: Path(path).resolve(), required=True)
    run.add_argument("--meolli", type=lambda path: Path(path).resolve(), required=True)
    run.add_argument("--skill", type=Path, required=True)
    run.add_argument("--models", nargs="+", choices=MODELS, default=MODELS)
    run.add_argument("--groups", nargs="+", type=int, choices=range(1, 10),
                     help="run selected initial task groups; group 3 includes task 10")
    run.add_argument("--jobs", type=int, default=4)
    run.set_defaults(action=generate)
    stats = sub.add_parser("summary", help="summarize recorded attempts")
    stats.add_argument("--run", type=Path, required=True)
    stats.set_defaults(action=summarize)
    for name, action, extra in (
        ("inspect", inspect, ("--probe",)),
        ("publish", publish, ("--meolli", "--config")),
        ("rubric", rubric, ("--config",)),
    ):
        command = sub.add_parser(name, help=action.__name__ + " the recorded matrix")
        command.add_argument("--run", type=lambda path: Path(path).resolve(), required=True)
        for flag in extra:
            command.add_argument(flag, type=lambda path: Path(path).resolve(), required=True)
        command.set_defaults(action=action)
    args = parser.parse_args()
    args.action(args)


if __name__ == "__main__":
    main()
