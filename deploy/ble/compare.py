#!/usr/bin/env python3
"""Compare a private journal export with an existing BLE monitor. No radio or actions."""
import argparse
import contextlib
import importlib.util
import json
import math
from pathlib import Path
import re
import sqlite3
import sys

_spec = importlib.util.spec_from_file_location("monitor", Path(__file__).with_name("watch.py"))
watch = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(watch)
check, integer = watch.check, watch.integer
UNITS = {"temperature": ("celsius", "°C"), "humidity": ("percentage", "%"),
         "battery": ("percentage", "%"), "motion": (None,), "contact": (None,)}


def summarize(rows, prop, start, end, quiet):
    values, signals = [], []
    duplicates = 0
    for at, v, rssi in sorted(rows, key=lambda x: x[0]):
        integer(at, start, end)
        if prop in ("motion", "contact"):
            check(type(v) is bool)
        else:
            check(type(v) in (int, float) and math.isfinite(v)
                  and (-50 if prop == "temperature" else 0) <= v <= 100)
        if values and values[-1][0] == at:
            check(v == values[-1][1])
            duplicates += 1
            continue
        if rssi is not None:
            signals.append(integer(rssi, -127, 20))
        values.append((at, v))
    gaps, longest, previous = 0, 0, start
    for t, _ in values + [(end, None)]:
        gaps += t - previous >= quiet
        longest = max(longest, t - previous)
        previous = t
    stats = dict(samples=len(values), duplicates=duplicates, quietIntervals=gaps,
                 longestSilenceMs=longest, lastSeen=values[-1][0] if values else None)
    if signals:
        stats["rssiDbm"] = dict(min=min(signals), max=max(signals), mean=sum(signals) / len(signals))
    return values, stats


def match(local, hub, tolerance, boolean):
    # Earliest feasible one-to-one chronological pairing, never reuse a point.
    i = j = 0
    diffs = []
    while i < len(local) and j < len(hub):
        delta = local[i][0] - hub[j][0]
        if delta < -tolerance:
            i += 1
        elif delta > tolerance:
            j += 1
        else:
            diffs.append(local[i][1] - hub[j][1])
            i += 1
            j += 1
    n = len(diffs)
    out = dict(matched=n, bleCoverage=n / len(local) if local else None,
               hubCoverage=n / len(hub) if hub else None)
    if n and boolean:
        out["disagreements"] = sum(d != 0 for d in diffs)
    elif n:
        out.update(meanBias=sum(diffs) / n, meanAbsoluteError=sum(map(abs, diffs)) / n,
                   maxAbsoluteError=max(map(abs, diffs)))
    return out


def compare(db, config, journal):
    check(set(config) == {"hubKey", "toleranceSeconds", "quietSeconds", "bindings"})
    check(re.fullmatch("[a-f0-9]{64}", config["hubKey"]) and config["hubKey"] == journal["hubKey"])
    check(journal["execute"] is False and journal["localOnly"] is True
          and journal["measurement"] == "observations_only")
    entries = config["bindings"]
    check(type(entries) is list and 1 <= len(entries) <= 64)
    tolerance = integer(config["toleranceSeconds"], 0, 3600) * 1000
    quiet = integer(config["quietSeconds"], 1, 604800) * 1000
    start = integer(journal["from"], 0, 2**63 - 2)
    end = integer(journal["to"], start + 1, 2**63 - 1)
    check(end - start <= 90 * watch.DAY)
    rows = journal["readings"]
    check(type(rows) is list and integer(journal["counts"]["readings"], 0, 60000) == len(rows))
    check(all(type(journal[k]) is bool for k in ("retentionLimited", "truncated")))
    gaps = integer(journal["gaps"], 0, 40000)
    known = {r[0] for r in db.execute("SELECT device FROM heard")}
    local, hub = {}, {}
    for entry in entries:
        check(set(entry) == {"device", "property", "did", "siid", "piid"})
        device, prop = key = (entry["device"], entry["property"])
        port = (entry["did"], integer(entry["siid"], 1, 2**32 - 1),
                integer(entry["piid"], 1, 2**32 - 1))
        check(re.fullmatch(r"[\w-]{1,32}", device) and device in known and prop in UNITS)
        check(isinstance(port[0], str) and port[0].strip() and port not in hub and key not in local)
        local[key] = []
        hub[port] = (key, [])
    for row in rows:
        port = (row["did"], integer(row["siid"], 1, 2**32 - 1), integer(row["piid"], 1, 2**32 - 1))
        if port in hub:
            key, group = hub[port]
            check(row["unit"] in UNITS[key[1]])
            group.append((row["observedAt"], row["value"], None))
    for d, p, v, t, r in db.execute(
            "SELECT device,attribute,value,stamp,rssi FROM samples WHERE stamp BETWEEN ? AND ?", (start, end)):
        if (d, p) in local:
            local[d, p].append((t, json.loads(v), integer(r, -127, 20)))
    output = []
    for key, group in hub.values():
        device, prop = key
        ble, left = summarize(local[key], prop, start, end, quiet)
        readings, right = summarize(group, prop, start, end, quiet)
        output.append(dict(device=device, property=prop, ble=left, hub=right,
                           **match(ble, readings, tolerance, prop in ("motion", "contact"))))
    return {"from": start, "to": end, "toleranceMs": tolerance, "quietMs": quiet,
            "hubGaps": gaps, "retentionLimited": journal["retentionLimited"],
            "truncated": journal["truncated"], "readOnly": True, "observationsOnly": True,
            "bindings": output}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("state", "bindings", "journal"):
        parser.add_argument("--" + key, type=Path, required=True)
    args = parser.parse_args()
    try:
        db_path = watch.state_file(args.state)
        binding = watch.radio.private(args.bindings)
        journal = watch.radio.private(args.journal, limit=32 * 1024 * 1024)
        with contextlib.closing(sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)) as db:
            db.execute("PRAGMA trusted_schema=OFF")
            db.execute("BEGIN")
            result = compare(db, binding, journal)
        print(json.dumps(result, allow_nan=False))
        return 0
    except Exception:
        print('{"error":"invalid_binding_journal_or_state"}', file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
