# Optional BLE receiver

This standalone diagnostic has no HA runtime or Xiaomi cloud dependency.
It never starts from the Rust server. Import its JSON only as a diagnostic.
A file can be modified or replayed. It is not an authenticated automation trigger.

* Run `python -IB deploy/ble/receiver.py --self-test` and
  `python -IB deploy/ble/test_receiver.py` without radio hardware or additional packages.
  The test scanner and parser are synthetic. An offline pass says nothing about
  firmware, key acceptance, signal coverage or packet availability.
* For pre-decoded authorized input, pass a single UTF-8 JSON array to
  `python -IB deploy/ble/receiver.py --policy ABSOLUTE_FILE --stdin`. Each row has only
  device, property, value, observedAt (Unix milliseconds, no older than 300 seconds).
  Stdin is not a hardware measurement by this process. Never include keys in the array.
* Optional radio operation uses Python 3.12+, [xiaomi-ble](https://pypi.org/project/xiaomi-ble/)
  and [Bleak](https://bleak.readthedocs.io/en/stable/api/scanner.html) in a dedicated environment.
  The Xiaomi library uses a stand-alone Bluetooth data type from home-assistant-bluetooth.
  It does not access a Home Assistant instance, configuration or account. Windows also
  needs pywin32 for file owner and ACL checks in either private mode.
* Only with a locally authorized receiver, run
  `python -IB deploy/ble/receiver.py --policy ABSOLUTE_FILE --keys ABSOLUTE_KEY_FILE --listen 30`.
  Scanning is passive, limited to 1–180 seconds, requires an existing Linux BlueZ
  controller with passive monitoring or Windows WinRT. There is no active fallback.
  No pair, connect, firmware or account operation is provided. No payloads,
  hardware addresses, pairing keys or exception strings are included in JSON.
  This hardware path needs separate on-site validation with the installed library versions.

## Private allowlist

Both files must be ordinary, owner-only files in a controlled private directory
with absolute paths. Unix mode 0400/0600, Windows ACL restricted to current owner,
SYSTEM and local administrators. No links. Keep them outside Git. Only radio mode
reads the second file, which must map every allowlisted device alias to its own
already authorized 16-byte bindkey represented in hex. Use local aliases free of
credentials and address fragments. Never repurpose HA account files.

Example policy for a synthetic address:

```json
{"sensors":[{"device":"study","address":"02:00:00:00:00:01","model":"MJWSD05MMC"}]}
```

Current candidate model names follow the [Xiaomi BLE model table](https://github.com/Bluetooth-Devices/xiaomi-ble/blob/main/src/xiaomi_ble/devices.py).
MJWSD05MMC, MJWSD06MMC, LYWSD02MMC and LYWSD03MMC report temperature in Celsius and humidity in percent. These are candidates for authenticated MiBeacon firmware only. For T9 units identified as MJWSD05MMC, use that model in the receiver policy. Match the product and firmware rather than the retail name. For older releases such as xiaomi-ble 0.12.2, an authorized model and matching product number (including 0x2832 for MJWSD05MMC) may temporarily supply a missing device entry while decoding one frame. Existing entries are never replaced. Only encrypted MiBeacon v4/v5 objects with successful library verification are accepted. The optional synthetic frame test uses the installed library and pycryptodomex to check combined 0x100D, 0x4C01 temperature, 0x4C02/08 humidity and 0x4C03 battery data, as well as rejection of other keys and models. Actual firmware may use other objects. MCCGQ02HL
contact true means open. RTCGQ02LM motion true means a motion event. Lack of a
motion event cannot establish absence. Battery is optional. The receiver only
accepts the model configured for each address and requires library-verified
packets. Unverified broadcasts are ignored. Test a single sensor first.

The output identifies version 1, source local_ble, mode, hardware, complete,
generatedAt and items. Only the latest value per device and field is retained.
Exit status 0 means all expected fields appeared for the configured sensors,
2 means incomplete observation, 1 means an error. Neither completion nor
a verified broadcast proves that an imported document remains trustworthy.

## Continuous monitor for Linux and Windows

The optional `watch.py` companion uses the same private sensor roster, keys, passive receiver and verified decoder. Linux uses BlueZ. Windows uses [Bleak WinRT passive mode](https://bleak.readthedocs.io/en/latest/_modules/bleak/backends/winrt/scanner.html), requires pywin32 and owner-only inherited permissions for every file in a local private directory. Windows cannot execute scenes. Run it as an ordinary account which already has passive scanning access. It does not enroll hardware, log in to Xiaomi or require a running HA instance. Keep the receiver files together. The shipped CLI and server never start the companion on their own.

Prepare a separate private state directory (mode 0700) per receiver, and an owner-only policy file (0400/0600). This sample monitors a humidity threshold without controlling anything.

```json
{
  "retentionDays": 30,
  "maxSamples": 200000,
  "quietSeconds": 3600,
  "allowActions": false,
  "rules": [
    {
      "id": "highHumidity",
      "device": "study",
      "property": "humidity",
      "operator": "gt",
      "threshold": 70,
      "cooldown": 900
    }
  ]
}
```

```sh
python -IB deploy/ble/watch.py --monitor --state /private/ble-state \
  --config /private/watch.json --policy /private/sensors.json --keys /private/keys.json
python -IB deploy/ble/watch.py --status --state /private/ble-state --limit 50
```

The optional `--register` operation in place of `--monitor` initializes the state directory database and checks the supplied private configuration without starting a scanner. The directory must already exist. No bindkey is stored in SQLite. Use a new state directory after changing devices, addresses or policy. History accepts inclusive Unix milliseconds and a limit of 1–500. It returns the newest observations first. Example commands follow.

```sh
python -IB deploy/ble/watch.py --register --state /private/ble-state \
  --config /private/watch.json --policy /private/sensors.json --keys /private/keys.json
python -IB deploy/ble/watch.py --history --device study --property temperature \
  --state /private/ble-state --since 1700000000000 --until 1700086400000 --limit 100
```

- Use an existing supervisor to run the monitor. Only one process can own a state directory. A changed roster, key or rule configuration stops an active process. Start a new, private state directory after reviewing changes to the roster or rules. Preserve unresolved receipts for investigation before changing any state.
- SQLite retains observed values, receipt times in Unix milliseconds, RSSI, local alerts and the latest verified sighting. The oldest samples are pruned by age and count approximately every 30 seconds. The event log keeps at most 4096 entries. The normal deduplication window stores up to 250000 packet fingerprints for one day. No addresses, keys or raw frames go into the report. SQLite history is private and unencrypted.
- `--status` only reads the local database. Review `generatedAt`, `lastSeen`, `quiet`, `events` and `unconfirmed`. Threshold crossings, a quiet stream (`no_recent_frames`) and resumed reception (`frames_resumed`) appear in the local event log. A silent motion or contact sensor may simply be idle. A stopped monitor cannot detect its own downtime.
- Rules use `gt`, `lt` or `eq` and a 30–86400 second cooldown. The first sample after startup or a long gap only establishes a baseline. A transition from false to true creates a local threshold event. Repeated high samples do not keep triggering the same action. Imported observations and self-tests cannot trigger this service.

### Optional authorized local lighting

Only use this mode after independent hardware and signal verification. The BLE stack validates the model and bindkey on every radio frame. A receiver timestamp and a bounded duplicate filter cannot prove a captured broadcast was never replayed. Do not rely on it for safety, security or occupancy guarantees.

The only supported plan is a reviewed, single-device local lighting step. Use an exact DID and one of `light/on`, `light/brightness` or `light/color-temperature`. No socket, action, variable, delay or dynamic target is accepted. Example structure with a synthetic device ID:

```json
{"steps":[{"devices":[{"device":"did:fixture","property":"light/brightness","value":30}]}]}
```

1. Store the reviewed scene in an absolute owner-only file. Inspect it with `mijia scene run FILE --dry-run --json`. Pin the exact file SHA-256 in the rule's `sha256` field and its absolute path in `scene`. Changing even whitespace invalidates the approval.
2. Set `allowActions` to true and `hubKey` to the verified installation fingerprint returned by `mijia status --json`. Use the existing local HTTP profile via the service environment, with a loopback OH_MY_SAGE_URL ending in /mcp. Keep its authorization credentials out of files in this repository and command arguments.
3. Start the monitor with its normal arguments and `--execute --cli /absolute/path/to/mijia`. The program checks its private policy, the hub fingerprint and the age of the validated frame before dispatch. It creates a pending record before attempting the command. A missing receipt or timeout leaves the rule blocked. Inspect actual state before manually retiring an unresolved configuration. Never replay it automatically.

Run `python -IB deploy/ble/test_receiver.py` to exercise the monitor with synthetic radio and CLI peers. A successful offline run does not validate the sensor firmware, live reception, real scene execution or signal coverage.

### Passive discovery and offline comparison

Use `watch.py --status --state /private/ble-state` to check reception for the existing allowlist. Each alias has `reception` set to `never_heard`, `heard` or `quiet` as of the monitor's last update. No scan is started by this command. Only authenticated packets seen by the running passive monitor update the list. Nearby unlisted devices are ignored.

On the Linux receiver, supply a private journal export and a separate owner-only binding file. Use absolute paths. Pin the actual 64-character installation fingerprint from `mijia status --json`. Verify the device ID, port, units and meaning of boolean states yourself. The example uses placeholders.

```json
{"hubKey":"<installation fingerprint>","toleranceSeconds":30,"quietSeconds":3600,
 "bindings":[{"device":"study","property":"temperature","did":"fixture","siid":2,"piid":1}]}
```

```sh
mijia journal export --days 1 --out /private/day.json
python -IB deploy/ble/compare.py --state /private/ble-state \
  --bindings /private/bindings.json --journal /private/day.json
```

The second command reads SQLite in read-only mode. No keys, radio, network or actions are used. It pairs the earliest compatible observations in time order, once each, inside the export window. Numeric bias is BLE minus hub in Celsius or percentage points. Contact and motion use boolean disagreement counts. Coverage is the fraction matched on each side, or null for an empty series. Duplicates count identical timestamp/value rows after packet deduplication. Conflicting rows are rejected. RSSI summarizes retained BLE samples in dBm.

Quiet intervals include both window edges. Silence, clock drift, a change-only journal and retention limits can all reduce coverage. Check the export's gap count and truncation flags. These observations cannot establish packet loss or an outage. Keep bindings, clock settings and the state directory specific to one home.

### Optional multi-receiver reporting

Use a private state directory on each receiver and a different one for the collector. Start each receiver with `--monitor --forward` and its usual private files. Forwarding only queues freshly authenticated radio data. No pre-decoded import is available. The queue holds at most 4096 frames for up to five minutes. SQLite retains the usual local history even when forwarding is unavailable.

Provision an existing strictly verified SSH profile per receiver with a dedicated restricted key and a forced command on the collector. Restrict it to the exact collect invocation for its own node. Disable forwarding, PTY and shell access. Keep these credentials separate from device bindkeys and MCP credentials. No SSH listener or configuration is installed by this project. Use unique random 32-byte secrets in hex for node authentication. Store them in owner-only files, never as command arguments. Example structures with placeholders follow.

```json
{"node":"west","profile":"ble-collector","key":"<node secret>"}
```

```json
{"west":{"key":"<matching node secret>","devices":["study"]}}
```

Run push periodically on the receiver. The second command is the server-side forced command. Use absolute interpreter and script paths in the SSH deployment. The collector needs its own sensor allowlist and an observation-only policy with no actions, scenes or BLE keys.

```sh
python -IB deploy/ble/relay.py push --state /private/ble-state --credentials /private/node.json
python -IB deploy/ble/relay.py collect --node west --state /private/aggregate \
  --config /private/watch.json --policy /private/sensors.json --credentials /private/nodes.json
python -IB deploy/ble/relay.py tick --state /private/aggregate \
  --config /private/watch.json --policy /private/sensors.json
python -IB deploy/ble/watch.py --status --state /private/aggregate
```

Keep clocks synchronized. A push uses SSH and a separate HMAC-SHA256 per receiver, checks an authenticated receipt and acknowledges at most 64 queued frames. The collector checks node identity, permitted aliases, model and address binding, sample age and ranges. Repeated frame fingerprints are counted once across receivers within the bounded deduplication window. The collector trusts approved receivers for observations only. It cannot execute a scene. Run tick every 30 seconds to detect silent receivers even when nothing arrives. Use `--status`, `--history` or `compare.py` on the aggregate directory.

When upgrading, retire any separate notification schedule. Existing databases remain usable without migration. The monitor leaves earlier delivery records untouched and records new events locally.
