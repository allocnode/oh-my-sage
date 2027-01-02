"""Offline contracts only. Do not open a real adapter, private file or radio."""
import argparse
import asyncio
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace as Obj
import unittest
from unittest.mock import patch

source = Path(__file__).with_name("receiver.py")
spec = importlib.util.spec_from_file_location("receiver", source)
ble = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ble)
address = "02:00:00:00:00:01"
device = dict(device="example", address=address, model="MJWSD05MMC")
inventory = ble.inventory({"sensors": [device]})
sample = dict(device="example", property="temperature", value=24, observedAt=350000)


class ReceiverTests(unittest.TestCase):
    def test_offline_binary_without_network_or_driver(self):
        p = subprocess.run([sys.executable, "-IB", str(source), "--self-test"], capture_output=True, timeout=8)
        self.assertEqual(p.returncode, 0)
        self.assertFalse(json.loads(p.stdout)["hardware"])
        self.assertTrue(json.loads(p.stdout)["complete"])
        self.assertNotIn(b"02:00", p.stdout)

    def test_reject_bad_ids_duplicate_labels_and_keys(self):
        with self.assertRaises(ValueError):
            ble.parse(b'{"device":"a","device":"b"}')
        for item in [device, dict(device, device="other"), dict(device, model="unsupported"),
                     dict(device, address="02:00:00:00:00:02")]:
            with self.assertRaises(ValueError):
                ble.inventory({"sensors": [device, item]})
        for mapping in [{"example": "bad"}, {}, {"extra": "00" * 16}]:
            with self.assertRaises(ValueError):
                ble.keys(mapping, inventory)

    def test_fresh_fields_only(self):
        for row in [dict(sample, device="unexpected"), dict(sample, observedAt=1),
                    dict(sample, observedAt=350001), dict(sample, value=True),
                    dict(sample, value=float("inf")), dict(sample, value=-100),
                    dict(sample, property="unknown"), dict(sample, extra="metadata")]:
            with self.assertRaises(ValueError):
                ble.normalize(inventory, [row], "stdin", 350000)
        report = ble.normalize(inventory, [sample, dict(sample, property="humidity")], "stdin", 350000)
        self.assertTrue(report["complete"])
        self.assertFalse(report["hardware"])
        self.assertNotIn(address, json.dumps(report))
        self.assertFalse(ble.normalize(inventory, [], "listen", 350000)["complete"])

    def test_motion_and_contact_exact_booleans(self):
        for model, prop in [("MCCGQ02HL", "contact"), ("RTCGQ02LM", "motion")]:
            inv = ble.inventory({"sensors": [dict(device, model=model)]})
            row = dict(sample, property=prop, value=False)
            self.assertTrue(ble.normalize(inv, [row], "stdin", 350000)["complete"])
            with self.assertRaises(ValueError):
                ble.normalize(inv, [dict(row, value=1)], "stdin", 350000)

    def test_passive_interface_is_allowlisted_and_never_pairs(self):
        state = {}
        class Scanner:
            def __init__(self, **kw):
                state.update(kw)

            async def __aenter__(self):
                for peer in ["02:00:00:00:00:02", address, address]:
                    state["detection_callback"](Obj(address=peer), Obj(service_data={ble.FE95: bytes.fromhex("48503228") + bytes(14)}, rssi=-50))

            async def __aexit__(self, *args):
                return False

        class Parser:
            def __init__(self, bindkey):
                state["count"] = state.get("count", 0) + 1

            def supported(self, packet):
                return packet.address == address

            def update(self, packet):
                self.bindkey_verified = state["verified"]
                self.decryption_failed = False
                return Obj(devices={None: Obj(model="MJWSD05MMC")},
                           entity_values={1: Obj(name="Temperature", native_value=21.2)},
                           binary_entity_values={})
        with patch.dict(sys.modules, {"bleak": Obj(BleakScanner=Scanner),
                                    "home_assistant_bluetooth": Obj(BluetoothServiceInfo=Obj),
                                    "xiaomi_ble.devices": Obj(DEVICE_TYPES={}, DeviceEntry=Obj),
                                    "xiaomi_ble": Obj(XiaomiBluetoothDeviceData=Parser)}), patch.object(sys, "platform", "linux"):
            for ok in [True, False]:
                state.update(count=0, verified=ok)
                rows = asyncio.run(ble.listen(inventory, {"example": bytes(16)}, 0))
                self.assertEqual(bool(rows), ok)
                self.assertEqual(state["count"], 1)
                self.assertEqual(state["scanning_mode"], "passive")

    @unittest.skipUnless(os.name == "posix", "Unix private file policy")
    def test_private_file_and_stdin(self):
        with tempfile.TemporaryDirectory() as temp:
            p = Path(temp).resolve() / "policy.json"
            p.write_text(json.dumps({"sensors": [device]}), encoding="utf-8")
            p.chmod(0o644)
            with self.assertRaises(ValueError):
                ble.private(p)
            p.chmod(0o600)
            self.assertEqual(ble.private(p), {"sensors": [device]})
            alias = p.with_name("link")
            alias.symlink_to(p)
            with self.assertRaises(ValueError):
                ble.private(alias)
            args = argparse.Namespace(policy=p, keys=p, self_test=False, stdin=True)
            with self.assertRaises(ValueError):
                ble.run(args)


service_spec = importlib.util.spec_from_file_location("monitor", source.with_name("watch.py"))
watch = importlib.util.module_from_spec(service_spec)
service_spec.loader.exec_module(watch)


class MonitorTests(unittest.TestCase):
    def setUp(self):
        self.now = 150000
        self.cfg = {"retentionDays": 2, "quietSeconds": 60, "maxSamples": 1000,
                    "rules": [{"id":"humid","device":"example","property":"humidity",
                               "operator":"gt","threshold":65,"cooldown":30}]}
        self.db = watch.sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)

    def frame(self, packet, value, delay=1000, execute=True):
        self.now += delay
        rows = [] if value is None else [dict(sample, property="humidity", value=value,
                                                    observedAt=self.now)]
        with patch.object(watch.radio, "decode", return_value=rows), patch.object(watch, "millis", return_value=self.now):
            return self.service.radio_frame("example", packet, -51, self.now, bytes(16), execute)

    def monitor(self, controls=False):
        if controls:
            self.cfg.update(allowActions=True, hubKey="a"*64)
            path = Path.cwd().resolve() / "example.json"
            self.cfg["rules"][0].update(scene=str(path), sha256="0"*64)
        self.service = watch.Monitor(self.db, inventory, self.cfg, self.now)

    def test_radio_authentication_dedup_rssi_and_quiet_are_independent(self):
        self.monitor()
        self.assertFalse(self.frame(b"invalid", None))
        self.assertIsNone(watch.report(self.db, 5)["sensors"][0]["lastSeen"])
        self.assertEqual(watch.report(self.db, 5)["sensors"][0]["reception"], "never_heard")
        self.frame(b"first", 41)
        first = self.now
        self.frame(b"first", 41)
        self.assertEqual(watch.report(self.db, 5)["sensors"][0]["lastSeen"], first)
        self.now += 61000
        self.service.tick(self.now)
        self.service.tick(self.now)
        self.assertEqual(len(watch.report(self.db, 5)["events"]), 1)
        self.assertEqual(watch.report(self.db, 5)["sensors"][0]["reception"], "quiet")
        self.assertFalse(self.frame(b"second", 66))
        report = watch.report(self.db, 8)
        self.assertEqual([e["kind"] for e in report["events"]], ["frames_resumed", "no_recent_frames"])
        self.assertEqual(len(report["samples"]), 2)
        self.assertEqual(report["sensors"][0]["rssi"], -51)
        self.assertEqual(report["sensors"][0]["reception"], "heard")
        self.assertNotIn(address, json.dumps(report))
        self.service.tick(self.now + 2 * watch.DAY + 1)
        self.assertEqual(watch.report(self.db, 8)["samples"], [])

    def test_detector_cooldown_and_no_commands_without_matching_policy(self):
        self.monitor()
        for i, level in enumerate([50, 70, 71, 60, 85]):
            self.assertFalse(self.frame(bytes([i]), level))
        self.assertEqual(len(watch.report(self.db, 10)["events"]), 1)
        self.assertFalse(self.frame(b"return", 60))
        self.assertFalse(self.frame(b"high", 84, delay=31000))
        self.assertEqual(len(watch.report(self.db, 10)["events"]), 2)
        with self.assertRaises(ValueError):
            watch.policy(dict(self.cfg, allowActions=True), inventory)

    def test_pending_marker_persists_after_timeout_or_restart(self):
        self.monitor(True)
        self.assertFalse(self.frame(b"first", 50))
        self.assertFalse(self.frame(b"pre", 80, execute=False))
        self.assertFalse(self.frame(b"low", 40))
        commands = self.frame(b"high", 80, delay=31000)
        self.assertEqual(len(commands), 1)
        self.service.finish(commands[0], self.now, False)
        self.monitor(True)
        self.assertFalse(self.frame(b"low2", 45))
        self.assertFalse(self.frame(b"high2", 88, delay=31000))
        report = watch.report(self.db, 8)
        self.assertEqual(report["unconfirmed"], ["humid"])
        self.assertEqual(report["events"][0]["kind"], "unresolved_no_retry")
        with self.assertRaises(ValueError):
            watch.Monitor(self.db, inventory, dict(self.cfg, quietSeconds=90), self.now)

    def test_predecoded_input_is_never_accepted(self):
        for arg in ("--stdin", "--self-test"):
            p = subprocess.run([sys.executable, "-IB", str(source.with_name("watch.py")), "--monitor",
                                "--execute", "--state", str(Path.cwd()), arg], capture_output=True)
            self.assertNotEqual(p.returncode, 0)
        self.monitor(True)
        with patch.object(watch, "millis", return_value=self.now + 12000):
            with self.assertRaises(ValueError):
                self.service.radio_frame("example", b"old", -55, self.now, bytes(16), True)

    def test_only_pinned_one_step_lighting_and_verified_result(self):
        self.monitor(True)
        rule = self.cfg["rules"][0]
        item = {"device":"did:fixture","property":"light/on","value":True}
        plan = {"steps":[{"devices":[item]}]}
        with patch.object(watch.radio, "private", return_value=plan):
            for field, bad in [("device", "Room"), ("property", "switch/on"), ("value", 1)]:
                original = item[field]
                item[field] = bad
                with self.assertRaises(ValueError):
                    watch.allowed_scene(Path(rule["scene"]), rule["sha256"])
                item[field] = original
        with tempfile.TemporaryDirectory() as d:
            args = Obj(cli="fixture", state=Path(d), execute=True, config="config", keys="keys", policy="inventory")
            def private(path, **kwargs):
                return {"config":self.cfg,"keys":{"example":"00"*16},"inventory":{"sensors":[device]}}.get(path, plan)
            status = {"hubKey":self.cfg["hubKey"],"responsive":True}
            ok = {"complete":True,"localOnly":True,"execute":True,"receipts":[{"complete":True}]}
            with patch.object(watch.radio, "private", side_effect=private), patch.object(watch, "millis", return_value=self.now):
                for values, result in [([status,ok], True),([dict(status, hubKey="b"*64)],False),
                                       ([status,dict(ok,complete=False)],False),([status,TimeoutError()],False)]:
                    with patch.object(watch, "cli_json", side_effect=values) as mocked:
                        self.assertEqual(watch.dispatch(args, self.service, rule, self.now, {"example":bytes(16)}), result)
                        self.assertEqual(len(values), mocked.call_count)

    @unittest.skipUnless(os.name == "posix", "Unix private files")
    def test_approved_bytes_and_status_do_not_need_a_real_adapter(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d).resolve()
            p = root / "scene.json"
            p.write_bytes(b'{"steps":[{"devices":[{"device":"did:lamp","property":"light/on","value":true}]}]}')
            p.chmod(0o600)
            digest = watch.hashlib.sha256(p.read_bytes()).hexdigest()
            self.assertIn("steps", watch.allowed_scene(p,digest))
            p.write_bytes(p.read_bytes()+b" ")
            with self.assertRaises(ValueError):
                watch.allowed_scene(p,digest)
            db = watch.state_file(root)
            with watch.contextlib.closing(watch.sqlite3.connect(db)) as conn:
                watch.Monitor(conn, inventory, self.cfg, self.now)
            db.chmod(0o600)
            status = watch.run(Obj(state=root, status=True, execute=False, cli=None, config=None,
                                   keys=None, policy=None, limit=25))
            self.assertEqual(status["sensors"][0]["device"], "example")

compare_spec = importlib.util.spec_from_file_location("comparison", source.with_name("compare.py"))
comparison = importlib.util.module_from_spec(compare_spec)
compare_spec.loader.exec_module(comparison)


class ComparisonTests(unittest.TestCase):
    def setUp(self):
        self.db = watch.sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.monitor = watch.Monitor(self.db, inventory, {}, 1000)
        port = dict(did="private-id", siid=2, piid=1)
        self.cfg = dict(hubKey="f"*64, toleranceSeconds=1, quietSeconds=5,
                        bindings=[dict(port, device="example", property="temperature")])
        sample1 = dict(port, value=20, unit="celsius", observedAt=2000)
        self.export = dict(hubKey="f"*64, execute=False, localOnly=True, measurement="observations_only",
                           gaps=1, retentionLimited=False, truncated=True, to=15000, counts={"readings":4},
                           readings=[sample1, sample1, dict(sample1, observedAt=6000),
                                     dict(sample1, did="other")])
        self.export["from"] = 1000
        self.db.executemany("INSERT INTO samples VALUES(?,?,?,?,?)", [
            ("example","temperature",str(value),at,rssi)
            for value, at, rssi in [(21,1500,-71),(19,2200,-51),(23,6500,-49),(30,20000,-33)]])

    def test_pairing_is_bounded_one_to_one_and_redacted(self):
        result = comparison.compare(self.db, self.cfg, self.export)
        self.assertNotIn("private-id", json.dumps(result))
        self.assertTrue(result["truncated"])
        self.assertEqual(result["hubGaps"], 1)
        row = result["bindings"][0]
        self.assertEqual(row["matched"], 2)
        self.assertEqual(row["meanBias"], 2)
        self.assertEqual(row["bleCoverage"], 2/3)
        self.assertEqual(row["hubCoverage"], 1)
        self.assertEqual(row["ble"]["rssiDbm"]["max"], -49)
        self.assertEqual(row["hub"]["duplicates"], 1)
        self.assertEqual(row["ble"]["longestSilenceMs"], 8500)
        self.assertEqual(row["hub"]["quietIntervals"], 1)
        self.assertEqual(comparison.match([(1,True)],[(1,False)],0,True)["disagreements"],1)
        self.assertIsNone(comparison.match([],[],0,False)["hubCoverage"])

    def test_bad_bindings_units_and_conflicts_are_refused(self):
        entry = self.cfg["bindings"][0]
        for config in [dict(self.cfg, hubKey="a"*64), dict(self.cfg, bindings=[entry,entry]),
                       dict(self.cfg, bindings=[dict(entry, device="unlisted")])]:
            with self.assertRaises(ValueError):
                comparison.compare(self.db, config, self.export)
        for changes in [dict(value=21), dict(unit="fahrenheit"), dict(value=True)]:
            journal = dict(self.export, readings=self.export["readings"].copy())
            journal["readings"][1] = dict(journal["readings"][1], **changes)
            with self.assertRaises(ValueError):
                comparison.compare(self.db, self.cfg, journal)

    def test_private_cli_uses_only_read_only_database(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            file = root / "monitor.sqlite3"
            with watch.contextlib.closing(watch.sqlite3.connect(file)) as target:
                self.db.commit()
                self.db.backup(target)
            before = file.read_bytes()
            with patch.object(sys, "argv", ["compare.py", "--bindings", "config", "--state", str(root),
                                             "--journal", "journal"]), patch.object(
                    comparison.watch, "state_file", return_value=file), patch.object(
                    comparison.watch.radio, "private", side_effect=[self.cfg, self.export]), patch("builtins.print") as out:
                self.assertEqual(comparison.main(),0)
                self.assertEqual(json.loads(out.call_args.args[0])["bindings"][0]["matched"],2)
            self.assertEqual(before, file.read_bytes())


relay_spec = importlib.util.spec_from_file_location("relay", source.with_name("relay.py"))
relay = importlib.util.module_from_spec(relay_spec)
relay_spec.loader.exec_module(relay)


class LocalTests(unittest.TestCase):
    def db(self):
        db = watch.sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        return db

    def setUp(self):
        self.now = 850000
        self.cfg = {"quietSeconds": 60, "rules": [
            {"id":"warm","device":"example","property":"temperature","operator":"gt","threshold":25,"cooldown":30}
        ]}
        self.nodes = {n: {"key":os.urandom(32).hex(),"devices":["example"]} for n in ["one","two"]}
        self.receiver = watch.Monitor(self.db(),inventory,self.cfg,self.now)
        self.receiver.forward = True
        self.collector = watch.Monitor(self.db(),inventory,self.cfg,self.now,role="collector")

    def sample(self, value, packet):
        self.now += 1000
        with patch.object(watch, "millis", return_value=self.now), patch.object(
                watch.radio, "decode", return_value=[dict(sample, observedAt=self.now, value=value)]):
            self.receiver.radio_frame("example", packet, -47, self.now, bytes(16), False)

    def test_windows_passive_and_local_history(self):
        with patch.object(sys, "platform", "win32"):
            self.assertEqual(ble.scanner_options(), {"scanning_mode":"passive"})
        self.sample(20, b"test1")
        self.sample(26, b"test2")
        report = watch.history(self.receiver.db, "example", "temperature", 0, self.now, 1)
        self.assertEqual(report["samples"][0]["value"], 26)
        self.assertTrue(report["truncated"])
        self.assertFalse(watch.history(self.receiver.db, "example", "humidity", 0, self.now, 2)["samples"])
        self.assertEqual(watch.history(self.receiver.db,"example",None,self.now-1000,self.now-1,10)["samples"][0]["value"],20)
        for device_id,low,high in [("invalid",0,10), ("example",2,1)]:
            with self.assertRaises(ValueError):
                watch.history(self.receiver.db,device_id,None,low,high,2)

    def test_registration_opens_no_scanner(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            args = Obj(status=False, register=True, state=root, policy="p",config="c",keys="k",
                       execute=False,monitor=False,cli=None)
            values = {"p":{"sensors":[device]}, "c": self.cfg, "k":{"example":os.urandom(16).hex()}}
            with patch.object(watch.radio, "private", side_effect=values.get), patch.object(
                    watch,"state_file",return_value=root/"monitor.sqlite3"), patch.object(
                    watch,"exclusive",return_value=watch.contextlib.nullcontext()), patch.object(
                    watch,"observe",side_effect=AssertionError):
                response = watch.run(args)
            self.assertFalse(response["hardwareChecked"])
            self.assertNotIn(address, json.dumps(response))
            self.assertEqual(response["registered"][0]["model"],device["model"])

    def test_verified_ssh_receipt_deduplicates_across_receivers(self):
        self.sample(20,b"test1")
        self.sample(28,b"test2")
        cfg = {"node":"one", "profile":"synthetic", "key":self.nodes["one"]["key"]}
        def ssh(command, **kw):
            self.assertIn("StrictHostKeyChecking=yes",command)
            self.assertNotIn(cfg["key"],str(command))
            self.assertNotIn(address.encode(),kw["input"])
            first = relay.collect(self.collector,self.nodes,kw["input"],self.now,"one")
            body = relay.radio.parse(kw["input"])["body"]
            body["node"] = "two"
            second = relay.envelope(body,relay.auth_key(self.nodes["two"]["key"]))
            replay = relay.collect(self.collector,self.nodes,second,self.now,"two")
            self.assertEqual(relay.radio.parse(replay)["body"]["duplicates"],2)
            return Obj(stdout=first)
        with patch.object(relay.subprocess,"run",return_value=Obj(stdout=b"{}")):
            with self.assertRaises(ValueError):
                relay.push(self.receiver.db,cfg,self.now)
        with patch.object(relay.subprocess,"run",side_effect=ssh):
            self.assertEqual(relay.push(self.receiver.db,cfg,self.now)["accepted"],2)
            self.assertEqual(relay.push(self.receiver.db,cfg,self.now)["sent"],0)
        report = watch.report(self.collector.db,10)
        self.assertEqual(len(report["samples"]),2)
        self.assertEqual(len(report["events"]),1)
        self.assertEqual(report["nodes"][1]["duplicateFrames"],2)
        self.assertFalse(report["unconfirmed"])
        with self.assertRaises(ValueError):
            watch.Monitor(self.collector.db, inventory, self.cfg, self.now)
        with self.assertRaises(ValueError):
            watch.Monitor(self.db(), inventory, dict(self.cfg,allowActions=True),self.now,role="collector")

    def test_invalid_report_cannot_mutate_aggregate(self):
        self.sample(25,b"test1")
        item = json.loads(self.receiver.db.execute("SELECT content FROM outbox").fetchone()[0])
        key = relay.auth_key(self.nodes["one"]["key"])
        body = {"node":"one","sent":self.now,"frames":[item]}
        valid = relay.envelope(body, key)
        for packet, node, now in [(valid, "two", self.now), (valid, "one", self.now+40000),
                                   (relay.envelope(body,os.urandom(32)), "one", self.now)]:
            with self.assertRaises(ValueError):
                relay.collect(self.collector,self.nodes,packet,now,node)
        for field, val in [("binding","0"*64), ("device","not_enrolled"), ("model","unknown"),
                           ("values",{"temperature":200}), ("at",self.now-300001)]:
            payload = relay.envelope(dict(body,frames=[item,dict(item,**{field:val})]), key)
            with self.assertRaises(ValueError):
                relay.collect(self.collector,self.nodes,payload,self.now,"one")
        self.assertEqual(watch.report(self.collector.db,5)["samples"],[])

    def test_local_events_preserve_history_and_ignore_legacy_tables(self):
        db = self.receiver.db
        tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        self.assertFalse(tables & {"notices", "delivery"})
        self.sample(20, b"low")
        db.executescript("""
            CREATE TABLE notices(stamp INTEGER, kind TEXT);
            CREATE TABLE delivery(singleton INTEGER PRIMARY KEY, stamp INTEGER, status TEXT);
            INSERT INTO notices VALUES(1,'threshold');
            INSERT INTO delivery VALUES(1,1,'unconfirmed');
        """)
        with patch.object(watch.subprocess, "run") as run:
            self.receiver = watch.Monitor(db, inventory, self.cfg, self.now)
            self.sample(20, b"baseline")
            self.sample(26, b"high")
            self.now += 60000
            self.receiver.tick(self.now)
            self.sample(21, b"back")
            report = watch.report(db, 10)
            history = watch.history(db, "example", "temperature", 0, self.now, 10)
            run.assert_not_called()
        self.assertEqual([e["kind"] for e in report["events"]],
                         ["frames_resumed", "no_recent_frames", "threshold"])
        self.assertEqual([r["value"] for r in history["samples"]], [21, 26, 20, 20])
        self.assertEqual(db.execute("SELECT * FROM notices").fetchall(), [(1, "threshold")])
        self.assertEqual(db.execute("SELECT * FROM delivery").fetchall(), [(1, 1, "unconfirmed")])


    def test_product_mapping_never_overrides_library_or_wrong_model(self):
        known = {}
        with patch.dict(sys.modules, {"xiaomi_ble.devices":Obj(DEVICE_TYPES=known, DeviceEntry=Obj)}):
            with ble.product_entry("MJWSD05MMC",0x2832) as allowed:
                self.assertTrue(allowed)
                self.assertEqual(known[0x2832].model,"MJWSD05MMC")
            self.assertFalse(known)
            with ble.product_entry("MJWSD06MMC",0x2832) as allowed:
                self.assertFalse(allowed)
            known[0x2832] = Obj(model="different")
            with ble.product_entry("MJWSD05MMC",0x2832) as allowed:
                self.assertFalse(allowed)
            self.assertEqual(known[0x2832].model,"different")

    def test_synthetic_mibeacon_with_installed_decoder(self):
        try:
            from Cryptodome.Cipher import AES
            from xiaomi_ble.devices import DEVICE_TYPES
        except ImportError:
            self.skipTest("optional xiaomi-ble and pycryptodomex")
        import struct
        import logging
        prior = logging.root.manager.disable
        logging.disable(logging.CRITICAL)
        self.addCleanup(logging.disable,prior)
        model = "MJWSD05MMC"
        previous = DEVICE_TYPES.get(0x2832)
        key = os.urandom(16)
        reverse = bytes.fromhex(address.replace(":",""))[::-1]
        for count, (obj, expected) in enumerate([
            (bytes.fromhex("0d1004")+struct.pack("<hH",215,463), {"temperature":21.5,"humidity":46.3}),
            (bytes.fromhex("014c04")+struct.pack("<f",22.5), {"temperature":22.5}),
            (bytes.fromhex("084c04")+struct.pack("<f",55.5), {"humidity":55.5}),
            (bytes.fromhex("024c0132"), {"humidity":50}),
            (bytes.fromhex("034c015a"), {"battery":90}),
        ]):
            header = bytes.fromhex("58513228")+bytes([count])+reverse
            tail = bytes([1,2,3])
            cipher = AES.new(key,AES.MODE_CCM,nonce=reverse+header[2:5]+tail,mac_len=4)
            cipher.update(bytes([17]))
            encoded,tag = cipher.encrypt_and_digest(obj)
            frame = header + encoded + tail + tag
            def decode(k, packet, m=model):
                return ble.decode("example",m,address,k,packet,-45,self.now)
            self.assertEqual({r["property"]:r["value"] for r in decode(key,frame)},expected)
            self.assertFalse(decode(os.urandom(16), frame))
            self.assertFalse(decode(key,frame,"MJWSD06MMC"))
            self.assertFalse(decode(key,bytes.fromhex("50513228") + frame[4:]))
            self.assertIs(DEVICE_TYPES.get(0x2832),previous)


if __name__ == "__main__":
    unittest.main()
