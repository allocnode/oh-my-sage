#!/usr/bin/env python3
"""Optional, independent receive-only Xiaomi BLE diagnostics.

No account store, HTTP server, device connections, pairing or credential
discovery. Self-test and pre-decoded imports use only the Python stdlib.
"""
import argparse
import asyncio
import contextlib
import json
import hashlib
import logging
import math
import os
from pathlib import Path
import re
import stat
import sys
import time
import threading

LIMIT = 65536
FE95 = "0000fe95-0000-1000-8000-00805f9b34fb"
MODELS = {"MJWSD05MMC": "temperature_humidity", "MJWSD06MMC": "temperature_humidity",
          "LYWSD02MMC": "temperature_humidity", "LYWSD03MMC": "temperature_humidity",
          "MCCGQ02HL": "contact", "RTCGQ02LM": "motion"}
EXPECTED = {"temperature_humidity": ("temperature", "humidity"),
            "motion": ("motion",), "contact": ("contact",)}
NAMES = {"opening": "contact", "motion": "motion", "temperature": "temperature",
         "humidity": "humidity", "battery": "battery", "battery level": "battery"}


def pairs(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError()
        result[key] = value
    return result


def parse(raw, limit=LIMIT):
    if not 0 < len(raw) <= limit:
        raise ValueError()
    return json.loads(raw.decode("utf-8"), object_pairs_hook=pairs)


def private_windows(file):
    import msvcrt
    import win32security as security

    info = security.GetSecurityInfo(msvcrt.get_osfhandle(file.fileno()),
                                    security.SE_FILE_OBJECT,
                                    security.OWNER_SECURITY_INFORMATION |
                                    security.DACL_SECURITY_INFORMATION)
    check_acl(info)


def private_windows_directory(path):
    import win32security as security
    info = security.GetNamedSecurityInfo(str(path), security.SE_FILE_OBJECT,
                                        security.OWNER_SECURITY_INFORMATION |
                                        security.DACL_SECURITY_INFORMATION)
    check_acl(info)


def check_acl(info):
    import win32api
    import win32security as security
    import win32con
    token = security.OpenProcessToken(win32api.GetCurrentProcess(), win32con.TOKEN_QUERY)
    owner = security.GetTokenInformation(token, security.TokenUser)[0]
    dacl = info.GetSecurityDescriptorDacl()
    if info.GetSecurityDescriptorOwner() != owner or dacl is None:
        raise ValueError()
    allowed = {security.ConvertSidToStringSid(owner), "S-1-5-18", "S-1-5-32-544"}
    for i in range(dacl.GetAceCount()):
        ace = dacl.GetAce(i)
        if ace[0][0] != security.ACCESS_ALLOWED_ACE_TYPE or security.ConvertSidToStringSid(ace[-1]) not in allowed:
            raise ValueError()


def private(path, expected_sha256=None, *, limit=LIMIT):
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError()
    for ancestor in (path, *path.parents):
        st = ancestor.lstat()
        if stat.S_ISLNK(st.st_mode) or getattr(st, "st_file_attributes", 0) & 0x400:
            raise ValueError()
    meta = path.lstat()
    if not stat.S_ISREG(meta.st_mode) or meta.st_nlink != 1:
        raise ValueError()
    with path.open("rb") as file:
        opened = os.fstat(file.fileno())
        if not os.path.samestat(meta, opened) or opened.st_nlink != 1:
            raise ValueError()
        if os.name == "nt":
            private_windows(file)
        elif opened.st_uid != os.geteuid() or opened.st_mode & 0o077:
            raise ValueError()
        contents = file.read(limit + 1)
        if expected_sha256 is not None and hashlib.sha256(contents).hexdigest() != expected_sha256:
            raise ValueError()
        return parse(contents, limit)


def inventory(config):
    if not isinstance(config, dict) or set(config) != {"sensors"}:
        raise ValueError()
    entries = config["sensors"]
    if not isinstance(entries, list) or not 1 <= len(entries) <= 64:
        raise ValueError()
    devices = {}
    seen = set()
    for item in entries:
        if not isinstance(item, dict) or set(item) != {"device", "address", "model"}:
            raise ValueError()
        label = item["device"]
        model = item["model"]
        addr = item["address"].upper()
        if (not re.fullmatch(r"[\w-]{1,32}", label) or re.fullmatch(r"[A-Fa-f0-9]{24,}", label)
                or label in devices or model not in MODELS or addr in seen
                or not re.fullmatch(r"(?:[0-9A-F]{2}:){5}[0-9A-F]{2}", addr)):
            raise ValueError()
        devices[label] = (model, addr)
        seen.add(addr)
    return devices


def keys(raw, devices):
    if not isinstance(raw, dict) or set(raw) != set(devices):
        raise ValueError()
    if len(set(raw.values())) != len(raw) or any(
            not re.fullmatch(r"[a-fA-F0-9]{32}", value) for value in raw.values()):
        raise ValueError()
    result = {d: bytes.fromhex(v) for d, v in raw.items()}
    if len(set(result.values())) != len(result):
        raise ValueError()
    return result


def normalize(devices, samples, mode, now):
    if not isinstance(samples, list) or len(samples) > 1024:
        raise ValueError()
    latest = {}
    for row in samples:
        if not isinstance(row, dict) or set(row) != {"device", "property", "value", "observedAt"}:
            raise ValueError()
        label, prop, value, at = (row[k] for k in ("device", "property", "value", "observedAt"))
        if label not in devices or type(at) is not int or not 0 <= now - at <= 300000:
            raise ValueError()
        kind = MODELS[devices[label][0]]
        if prop not in EXPECTED[kind] and prop != "battery":
            raise ValueError()
        if prop in ("contact", "motion"):
            if type(value) is not bool:
                raise ValueError()
        elif (type(value) not in (float, int) or not math.isfinite(value)
              or not ((-50 <= value <= 100) if prop == "temperature" else (0 <= value <= 100))):
            raise ValueError()
        index = (label, prop)
        if index in latest and at <= latest[index]["observedAt"]:
            if at == latest[index]["observedAt"] and value != latest[index]["value"]:
                raise ValueError()
            continue
        latest[index] = dict(row, kind=kind, source="local_ble")
    complete = all((d, p) in latest for d, (model, _) in devices.items() for p in EXPECTED[MODELS[model]])
    return dict(source="local_ble", version=1, mode=mode, items=list(latest.values()),
                complete=complete, count=len(latest), authorizedDevices=len(devices),
                hardware=mode == "listen", readOnly=True, generatedAt=now)


# Product numbers are little-endian in the FE95 service data. Backfill
# documented IDs temporarily for old xiaomi-ble releases, never override a
# conflicting library identification. All advertised readings still go through
# the library's authenticated MiBeacon decoder.
KNOWN_IDS = {0x2832: "MJWSD05MMC", 0x4C47: "MJWSD05MMC",
             0x55B5: "MJWSD06MMC", 0x5BEA: "MJWSD06MMC",
             0x2542: "LYWSD02MMC", 0x16E4: "LYWSD02MMC", 0x055B: "LYWSD03MMC",
             0x098B: "MCCGQ02HL", 0x0A8D: "RTCGQ02LM"}
_PARSER_LOCK = threading.Lock()


@contextlib.contextmanager
def product_entry(model, product):
    from xiaomi_ble.devices import DEVICE_TYPES, DeviceEntry
    with _PARSER_LOCK:
        entry = DEVICE_TYPES.get(product)
        if entry is not None:
            yield entry.model == model
        elif KNOWN_IDS.get(product) == model and MODELS.get(model) == "temperature_humidity":
            entry = DeviceEntry(name="Temperature/Humidity Sensor", model=model)
            DEVICE_TYPES[product] = entry
            try:
                yield True
            finally:
                if DEVICE_TYPES.get(product) is entry:
                    del DEVICE_TYPES[product]
        else:
            yield False


def decode(label, model, address, key, payload, rssi, at):
    from home_assistant_bluetooth import BluetoothServiceInfo
    from xiaomi_ble import XiaomiBluetoothDeviceData

    if (len(payload) < 14 or len(key) != 16 or payload[1] >> 4 not in (4, 5)
            or payload[0] & 0xC8 != 0x48):
        return []
    product = int.from_bytes(payload[2:4], "little")
    if model not in MODELS or KNOWN_IDS.get(product) != model:
        return []
    # Use a fresh object for each frame: neither old values nor proof of a
    # previous packet's authentication may make a bad packet look current.
    parser = XiaomiBluetoothDeviceData(bindkey=key)
    packet = BluetoothServiceInfo(name="local", address=address, rssi=rssi,
                                  manufacturer_data={}, service_data={FE95: payload},
                                  service_uuids=[FE95], source="local")
    with product_entry(model, product) as supported:
        if not supported or not parser.supported(packet):
            return []
        data = parser.update(packet)
    if parser.bindkey_verified is not True or getattr(parser, "decryption_failed", False):
        return []
    if getattr(data.devices.get(None), "model", None) != model:
        return []
    rows = []
    for table in (data.entity_values, data.binary_entity_values):
        for item in table.values():
            prop = NAMES.get(str(item.name).lower())
            if prop and (prop in EXPECTED[MODELS[model]] or prop == "battery"):
                rows.append(dict(device=label, property=prop, value=item.native_value, observedAt=at))
    return rows


def scanner_options():
    if sys.platform == "linux":
        return {"scanning_mode": "passive", "bluez": {"or_patterns": [(0, 0x16, b"\x95\xfe")]}}
    if sys.platform == "win32":
        # MiBeacon may only advertise service data, with no service UUID list.
        # The callback checks both the exact allowlisted MAC and FE95.
        return {"scanning_mode": "passive"}
    raise ValueError()


async def listen(devices, secrets, seconds):
    from bleak import BleakScanner
    if sys.platform not in ("linux", "win32"):
        raise ValueError()
    aliases = {addr: d for d, (_, addr) in devices.items()}
    rows = {}
    packets = set()

    def receive(device, ad):
        address = device.address.upper()
        label = aliases.get(address)
        payload = ad.service_data.get(FE95)
        if not label or not payload or len(payload) > 255 or len(packets) >= 2048:
            return
        if (address, payload) in packets:
            return
        packets.add((address, payload))
        try:
            now = int(time.time() * 1000)
            decoded = decode(label, devices[label][0], address, secrets[label], payload, ad.rssi, now)
            normalize({label: devices[label]}, decoded, "listen", now)
            for item in decoded:
                rows[label, item["property"]] = item
        except (ValueError, KeyError, IndexError, TypeError, ArithmeticError):
            # Never log an address, the raw payload or a parser error.
            return

    async with BleakScanner(detection_callback=receive, **scanner_options()):
        await asyncio.sleep(seconds)
    return list(rows.values())


def run(args):
    if args.self_test:
        if args.policy or args.keys:
            raise ValueError()
        devices = inventory({"sensors": [
            dict(device="demo", model="MJWSD05MMC", address="02:00:00:00:00:01")]})
        now = int(time.time() * 1000)
        return normalize(devices, [
            dict(device="demo", property="temperature", value=22.5, observedAt=now),
            dict(device="demo", property="humidity", value=45, observedAt=now)], "self-test", now)
    if not args.policy:
        raise ValueError()
    devices = inventory(private(args.policy))
    if args.stdin:
        if args.keys:
            raise ValueError()
        rows = parse(sys.stdin.buffer.read(LIMIT + 1))
    else:
        if not args.keys or not 1 <= args.listen <= 180:
            raise ValueError()
        rows = asyncio.run(listen(devices, keys(private(args.keys), devices), args.listen))
    return normalize(devices, rows, "stdin" if args.stdin else "listen", int(time.time() * 1000))


def main():
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--self-test", action="store_true")
    mode.add_argument("--stdin", action="store_true")
    mode.add_argument("--listen", type=int, metavar="SECONDS")
    parser.add_argument("--policy", type=Path)
    parser.add_argument("--keys", type=Path)
    args = parser.parse_args()
    logging.disable(logging.CRITICAL)
    try:
        with open(os.devnull, "w") as sink, contextlib.redirect_stderr(sink), contextlib.redirect_stdout(sink):
            report = run(args)
        print(json.dumps(report, ensure_ascii=True, separators=(",", ":"), allow_nan=False))
        return 0 if report["complete"] else 2
    except Exception:
        print('{"source":"local_ble","version":1,"complete":false,"error":"invalid_input_or_unavailable_receiver","items":[]}')
        return 1


if __name__ == "__main__":
    sys.exit(main())
