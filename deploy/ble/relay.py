#!/usr/bin/env python3
"""Forward authenticated receiver observations through a dedicated, pinned SSH profile.

Neither end scans the radio. The collector has no bindkeys or device controls.
"""
import argparse
import hashlib
import hmac
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys

_spec = importlib.util.spec_from_file_location("monitor", Path(__file__).with_name("watch.py"))
watch = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(watch)
check, integer, radio = watch.check, watch.integer, watch.radio
MAX_ROWS = 64
AGE_MS = 300000
NODE = r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}"


def encode(value):
    return json.dumps(value, allow_nan=False, sort_keys=True, separators=(",", ":")).encode("ascii")


def auth_key(value):
    check(isinstance(value, str) and re.fullmatch("[a-fA-F0-9]{64}", value))
    return bytes.fromhex(value)


def sign(body, key):
    return hmac.digest(key, b"mijia-ble/v1\0" + encode(body), "sha256").hex()


def envelope(body, key):
    payload = encode({"body": body, "tag": sign(body, key)})
    check(len(payload) <= radio.LIMIT - 1)
    return payload


def checked(message, key):
    check(type(message) is dict and set(message) == {"body", "tag"})
    check(hmac.compare_digest(message["tag"], sign(message["body"], key)))
    return message["body"]


def roster(raw, devices):
    check(type(raw) is dict and 1 <= len(raw) <= 32)
    keys = set()
    for node, cfg in raw.items():
        check(re.fullmatch(NODE, node) and set(cfg) == {"key", "devices"})
        key = auth_key(cfg["key"])
        check(key not in keys)
        keys.add(key)
        aliases = cfg["devices"]
        check(type(aliases) is list and 1 <= len(aliases) == len(set(aliases)) <= 64)
        check(set(aliases) <= devices.keys())
    return raw


def validate(entry, devices, aliases, sent):
    check(type(entry) is dict and set(entry) == {"device", "model", "binding", "packet", "at", "rssi", "values"})
    name = entry["device"]
    check(name in aliases and devices[name][0] == entry["model"])
    check(entry["binding"] == watch.sensor_binding(devices[name]))
    check(re.fullmatch("[a-f0-9]{64}", entry["packet"]))
    integer(entry["rssi"], -127, 20)
    stamp = integer(entry["at"], sent - AGE_MS, sent)
    values = entry["values"]
    check(type(values) is dict and 1 <= len(values) <= 3)
    rows = [dict(device=name, property=k, value=v, observedAt=stamp) for k, v in values.items()]
    radio.normalize({name: devices[name]}, rows, "listen", sent)
    return rows


def collect(monitor, nodes, payload, now, required_node):
    check(monitor.role == "collector")
    nodes = roster(nodes, monitor.devices)
    packet = radio.parse(payload)
    node = packet["body"]["node"]
    check(required_node == node and node in nodes)
    key = auth_key(nodes[node]["key"])
    body = checked(packet, key)
    check(set(body) == {"node", "sent", "frames"})
    sent = integer(body["sent"], now - 30000, now + 2000)
    frames = body["frames"]
    check(type(frames) is list and 1 <= len(frames) <= MAX_ROWS)
    decoded = []
    for frame in frames:
        rows = validate(frame, monitor.devices, nodes[node]["devices"], sent)
        integer(frame["at"], now - AGE_MS, now + 2000)
        decoded.append((frame, rows))
    count, duplicates = 0, 0
    with monitor.db as db:
        db.execute("BEGIN IMMEDIATE")
        # Only a receiver may deliver an action. The separate collector can
        # update historical samples and record local events, including after restarts.
        monitor.primed.update(n for n, in db.execute("SELECT name FROM signals"))
        for item, rows in sorted(decoded, key=lambda pair: pair[0]["at"]):
            at, device, rssi = item["at"], item["device"], item["rssi"]
            if not db.execute("INSERT OR IGNORE INTO seen VALUES(?,?)", (item["packet"], at)).rowcount:
                duplicates += 1
                continue
            count += 1
            last, quiet = db.execute("SELECT last,quiet FROM heard WHERE device=?", (device,)).fetchone()
            fresh = (last is None or at > last) and now - at < monitor.quiet
            if fresh:
                if quiet:
                    monitor.notice(at, "frames_resumed", device)
                db.execute("UPDATE heard SET last=?,rssi=?,quiet=0 WHERE device=?", (at, rssi, device))
            for row in rows:
                db.execute("INSERT INTO samples VALUES(?,?,?,?,?)",
                           (device, row["property"], json.dumps(row["value"], allow_nan=False), at, rssi))
                if fresh:
                    monitor.threshold(row, at, False)
        db.execute("INSERT INTO nodes VALUES(?,?,?,?) ON CONFLICT(node) DO UPDATE SET "
                   "last=excluded.last,received=received+excluded.received,duplicates=duplicates+excluded.duplicates",
                   (node, now, count, duplicates))
    return envelope({"receipt": packet["tag"], "accepted": count, "duplicates": duplicates}, key)


def push(db, cfg, now):
    check(type(cfg) is dict and set(cfg) == {"node", "profile", "key"})
    node, profile = cfg["node"], cfg["profile"]
    check(re.fullmatch(NODE, node) and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]{0,100}", profile))
    key = auth_key(cfg["key"])
    check(db.execute("SELECT role FROM receiver").fetchall() == [("receiver",)])
    # Leave headroom for transport time, even when a backlog is nearly stale.
    records = db.execute("SELECT content FROM outbox WHERE stamp BETWEEN ? AND ? ORDER BY stamp,rowid LIMIT ?",
                         (now - AGE_MS + 30000, now, MAX_ROWS)).fetchall()
    if not records:
        return {"sent": 0}
    frames = [json.loads(raw) for raw, in records]
    body = {"node": node, "sent": now, "frames": frames}
    payload = envelope(body, key)
    proc = subprocess.run(["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
                           "-o", "ForwardAgent=no", "-o", "ClearAllForwardings=yes",
                           "-o", "ConnectTimeout=7", profile, "mijia-ble-collect"],
                          input=payload, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=20, check=True,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    receipt = checked(radio.parse(proc.stdout), key)
    check(set(receipt) == {"receipt", "accepted", "duplicates"} and receipt["receipt"] == sign(body, key))
    check(integer(receipt["accepted"], 0, MAX_ROWS) + integer(receipt["duplicates"], 0, MAX_ROWS) == len(frames))
    with db:
        db.executemany("DELETE FROM outbox WHERE packet=? AND stamp=?",
                       [(r["packet"], r["at"]) for r in frames])
    return {"sent": len(frames), "accepted": receipt["accepted"], "duplicates": receipt["duplicates"]}


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["push", "collect", "tick"])
    parser.add_argument("--node")
    for arg in ("state", "policy", "config", "credentials"):
        parser.add_argument("--" + arg, type=Path, required=arg == "state")
    args = parser.parse_args()
    try:
        if args.task == "push":
            check(not any((args.node, args.config, args.policy)) and args.credentials)
            with watch.connect(args.state, "rw") as db:
                print(json.dumps(push(db, radio.private(args.credentials), watch.millis())))
            return 0
        check(args.config and args.policy)
        devices = radio.inventory(radio.private(args.policy))
        cfg = radio.private(args.config)
        if args.task == "collect":
            check(args.node and args.credentials)
            nodes = roster(radio.private(args.credentials), devices)
            raw = sys.stdin.buffer.read(radio.LIMIT + 1)
            # Reject unsolicited input before opening or initializing the state.
            checked(radio.parse(raw), auth_key(nodes[args.node]["key"]))
        else:
            check(not args.node and not args.credentials)
        with watch.connect(args.state, "rwc") as db:
            now = watch.millis()
            monitor = watch.Monitor(db, devices, cfg, now, "collector")
            if args.task == "collect":
                receipt = collect(monitor, nodes, raw, now, args.node)
                monitor.tick(now)
                sys.stdout.buffer.write(receipt)
            else:
                monitor.tick(now)
                print(json.dumps({"checked": len(devices), "readOnlyDevices": True}))
        return 0
    except Exception:
        print('{"error":"report_or_profile_unavailable"}', file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
