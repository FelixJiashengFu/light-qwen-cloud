"""Measure the packaged helper with a disposable HOME, synthetic history and no cloud key."""
import json
import math
import os
import pathlib
import statistics
import subprocess
import sys
import tempfile
import time
import uuid


def measure(exe):
    with tempfile.TemporaryDirectory() as temp:
        home = pathlib.Path(temp).resolve()
        root = home / "Library/Application Support/com.JiashengFu.LightQwenCloud/harness"
        if sys.platform != "darwin":
            raise SystemExit("This fixture uses the macOS Application Support layout.")
        sessions = root / "sessions"
        sessions.mkdir(parents=True)
        projects = [home / "project-a", home / "project-b"]
        for directory in projects:
            directory.mkdir()
        payload = "fn test() { assert_eq!(2 + 2, 4); }\n" * 39
        for n in range(200):
            cid = str(uuid.UUID(int=n + 1))
            messages = [
                {"role": "user" if i % 2 == 0 else "assistant", "at": 1700000000000 + i,
                 "text": f"{n} / {i} · 计算\n{payload}"}
                for i in range(250 if n == 0 else 36)
            ]
            (sessions / (cid + ".json")).write_text(json.dumps({
                "id": cid, "title": f"Conversation {n}", "project": str(projects[n % 2]),
                "model": "auto", "updated": 1800000000000 - n, "pinned": False,
                "messages": messages, "usage": {}
            }, ensure_ascii=False), encoding="utf8")
        env = {"HOME": str(home), "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "TMPDIR": str(home)}
        with subprocess.Popen([str(exe)], cwd=home, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as proc:
            seq = 0

            def rpc(action, **fields):
                nonlocal seq
                seq += 1
                wire = json.dumps({"action": action, "id": seq, **fields}).encode() + b"\n"
                start = time.perf_counter_ns()
                proc.stdin.write(wire)
                proc.stdin.flush()
                line = proc.stdout.readline()
                elapsed = (time.perf_counter_ns() - start) / 1e6
                result = json.loads(line)
                assert result["ok"] and result["id"] == seq
                return result, elapsed, len(line)

            def bind(n):
                res, duration, _ = rpc("workspace", sessionId=f"s{n}", path=str(projects[n]))
                state = res["snapshot"]
                assert len(state["history"]) == 100
                assert not state["configured"] and not state["busy"]
                return state, duration

            def stats(values):
                return {"p50_ms": round(statistics.median(values), 3),
                        "p95_ms": round(sorted(values)[math.ceil(.95 * len(values)) - 1], 3)}

            try:
                bind(0)
                bind(1)
                timings = []
                for i in range(25):
                    state, duration = bind(i % 2)
                    timings.append(duration)
                chat = state["history"][0]["id"]
                res, _, _ = rpc("resume", expectedSessionId="s0", conversationId=chat,
                                expectedConversationId=state["conversationId"])
                view = res["snapshot"]
                assert len(view["messages"]) == 250
                fields = {"ifVersion": view["version"]} if view.get("version") else {}
                sizes, polls = [], []
                for i in range(32):
                    reply, duration, size = rpc("state", **fields)
                    if fields:
                        assert reply.get("unchanged") is True and "snapshot" not in reply
                    else:
                        assert len(reply["snapshot"]["messages"]) == 250
                    if i >= 2:
                        polls.append(duration)
                        sizes.append(size)
                print(json.dumps({"switch": stats(timings), "idle": stats(polls),
                                  "idle_bytes": statistics.median(sizes)}))
            finally:
                proc.stdin.close()
                proc.wait(timeout=10)


if __name__ == "__main__":
    measure(pathlib.Path(sys.argv[1]).resolve(strict=True))
