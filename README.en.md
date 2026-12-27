![Oh My Sage · Edit Xiaomi Home automations in plain English](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@v0.4.0/docs/images/hero-en.png)

[简体中文](README.md) · **English** · [Setup guide](deploy/README.en.md) · [Releases](https://github.com/allocnode/oh-my-sage/releases)

**Tell your AI assistant how you want your home to work. Oh My Sage lets it create and edit automations in Xiaomi Home Geek Mode.**

Once you’ve set up Oh My Sage, open Codex, OpenCode or Claude Code and ask it to change a rule on your hub.

> The living room lights keep going out when I sit still to watch a movie. Can you fix that rule? Wait until the room’s been empty for ten minutes. If anyone comes back, start the timer over.

Can the sensor tell someone’s still on the sofa, or does it only pick up movement? With a motion sensor, even a 30-minute delay could leave you in the dark twice during one movie.

Ask your assistant to check the sensor and the existing rule first. It can figure out which events to listen for, when to check a device and how to connect the cards. You can skip the tutorials on triggers, queries and functions.

## Create a rule or change one you already use

**Keep the fan running after a shower**

> Turn on the bathroom fan when humidity goes above 75%. Wait until it’s been below 60% for five minutes before turning the fan off. If I turned it on myself, leave it on.

**Sleep in on weekends**

> Change the rule that opens my bedroom curtains at 7 am. Leave weekdays alone. On weekends, open them to 20% at 9 am, then all the way ten minutes later. If I’ve closed them again by then, let me sleep.

What you can automate depends on what Geek Mode exposes for each device. For the curtain rule, your assistant needs a way to set the opening percentage and check the position ten minutes later to see whether the curtains are closed.

## 0.8.0 Preview 5 · Desktop app

> The hallway goes dark before I get back from the kitchen. If I change the delay from two minutes to five and walk past the sensor again on my way back, when will the light turn off?

Choose **Simulate a hallway light** to compare the two timelines offline. To try your own rules, choose **Run locally** or **Install on NAS**, sign in with a Xiaomi Home QR scan or SMS, then select your main hub. You can also pair with an existing installation.

If you’re signed in to the Codex, OpenCode or Claude Code CLI, you can use it without another API key. Usage counts toward that account. Select an automation and choose **Discuss** to edit, simulate and save a draft on your computer. The desktop assistant can only read household data. Drafts stay on your computer.

**Why did the light stay on?** Open Devices to check when the sensor last reported, then compare it with the rule log. Sign in to browse rooms, manage aliases and check device health. Live readings and controls require [a local connection](docs/desktop.md#device-access). Controls are off by default. When enabled, the desktop shows a preview and asks for confirmation.

[Preview builds, NAS setup and privacy](docs/desktop.md#desktop-preview) · [Offline CLI example](docs/rehearsal.md)

## 0.7.0 · What else can my devices do?

> Can my speaker tell me if the pump in the pet fountain jams?

Ask your assistant to look for a blocked pump under **Show non-standard features** in the device card. Some models can report the current state only when asked. In that case, a timer in Geek Mode can check it every few minutes, even with your computer switched off.

Run `oh-my-sage-mcp --native rules scan --verify` to check sample cards and look up activity for saved rules. Add `--local` to read properties through a paired hub. Neither check changes a rule or sends a device command.

## Can the camera turn back to the door?

> When the door opens, point the camera at it. Once the door has stayed closed for 30 seconds, turn back to the table. Did that happen last night?

Ask the assistant to look up the camera's favorite positions. Some models have separate properties for the full list and the active position. Selecting a saved number leaves the other camera angles alone.

The assistant can now compare individual properties, events and actions with Geek Mode cards and existing rules. A success entry in the log confirms that the command was accepted. Check a subsequent device report or the image to confirm where the camera ended up.

[Scan your devices](docs/device-evidence.md#english) · [Optional local hub connection and variable cards](docs/native-mips.md#english)

## What can this device do in Geek Mode?

> When I dim the study light to 15%, can you have the curtains close too?

A light can accept a brightness setting without reporting the change to the hub. For a light like the one below, you could ask your assistant to use a double press on a wall switch to dim the light and close the curtains together. Check that Geek Mode supports both the double press and curtain control first.

![The example lamp supports reading and setting brightness but cannot trigger a rule on brightness changes](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@v0.4.0/docs/images/process-en.png)

Version 0.4.0 checks which triggers, queries, settings and actions the editor can offer for each device and selected service. It also checks whether a trigger can supply a value. A double press can turn on a light even if the button sends no argument to store in a variable.

Missing hub information shows up as “unknown”. An offline device can be unavailable in the editor without invalidating its existing rules. To tell whether a light actually came on, check the logs and device feedback.

<details>
<summary>Performance and reliability since 0.3.0</summary>

Both runtimes use the same 15 device fixtures. They share specifications across identical models and evaluate each device separately. If a rule write times out, Oh My Sage checks the hub and preserves the rule and variables when the outcome is unclear. The Rust service shows when it will retry a lost connection.

| Offline on Windows, default TypeScript runtime | 0.3.0 | 0.4.0 |
| --- | ---: | ---: |
| Look up 100 identical lights with a warm cache, P50 | 3.729 ms | 0.038 ms |
| Validate 500 device cards, P50 | 0.119 ms | 0.118 ms |
| Device list requests for a missing ID on a cold start | 2 | 1 |
| JSON summary for one example light | 2,342 bytes | 2,469 bytes |

Reusing specifications saved time on batch lookups. Validation took about the same time. Editor availability added 127 bytes to the example summary. These measurements exclude network, hub, physical device and AI response times. [Method and P95 results](tests/rehearsal/README.md#device-lookup-in-040)

</details>

## Connect your assistant to your hub

1. In Xiaomi Home, open the main hub, tap the three dots and enable Geek Mode. Note the local IP address on that screen.
2. Install [Node.js](https://nodejs.org/) 20 or later on a computer that can reach the hub.
3. Open a terminal. Replace `<hub-ip>`, including the angle brackets, with that address. Run both commands and select your AI client when prompted.

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<hub-ip>"
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

The first command configures your client to use the Oh My Sage MCP server. The second installs a skill that teaches your assistant how to edit Xiaomi Home automations. Restart your client and try asking it about the living room.

> Connect to Xiaomi Home Geek Mode and check my living room sensors. Can any of them detect me when I’m sitting still? Leave my rules alone for now.

The default server needs a fresh six-digit **Geek Mode code** from the hub settings. Each code works once. To reconnect after a service restart without fetching a new code yourself, [set up the Rust service and sign in with Xiaomi](deploy/README.en.md#xiaomi-account-sign-in). Enter phone numbers and SMS codes only on Xiaomi’s site.

If the installer doesn’t list your client, [configure MCP manually](deploy/README.en.md#stdio). Clients without skill support can use the [English rule editing guide](.agents/skills/mijia-automation/references/english.md).

## More requests to try

| Task | What to ask |
| --- | --- |
| Get a reminder about an open door | If the front door stays open for two minutes, have the Xiaomi speaker remind me. After 10 pm, send a Xiaomi Home notification instead. Check which parts Geek Mode supports and tell me what I’d need to set up in the app. |
| Find out why a light came on | The living room light came on at 11 last night. Which rules ran then? Do the logs show whether one of them turned on the light? |
| Replace a sensor | I replaced the hallway sensor. Find the rules that still use the old one and check whether the new model can do the same things. Show me the list before changing anything. |

If a write times out, read the rule again before retrying. The hub may have saved the change even if the reply never arrived.

<details>
<summary>The Rust runtime and the original 0.3.0 benchmarks</summary>


The two commands above still start the TypeScript server. For a NAS or a shared setup, you can choose the new Rust runtime. The TypeScript server keeps its 32 tools. The Preview 5 Rust service adds these 15 tools.

| Purpose | Rust-only tools |
| --- | --- |
| Rooms and preferences | `mijia_get_rooms`, `mijia_device_preferences` |
| Health and connectivity | `mijia_health_check`, `mijia_get_data_sources` |
| Readings and history | `mijia_get_properties`, `mijia_get_history` |
| Snapshots and rule diagnostics | `mijia_snapshot`, `mijia_compare_snapshot`, `mijia_trace` |
| Device controls | `mijia_control_capabilities`, `mijia_control`, `mijia_climate` |
| Cameras | `mijia_camera_presets`, `mijia_camera_ptz`, `mijia_calibrate_camera` |

| Task | 0.2.0 · TypeScript | 0.3.0 · Rust |
| --- | --- | --- |
| First connection | Fetch a one-time code in Xiaomi Home | Use the same code, or configure the hub IP and ID, then scan a QR code or verify by SMS on Xiaomi’s site |
| Restart the service | Fetch a new code | Reuse valid authorization to fetch a fresh code automatically. Network errors trigger spaced retries |
| Use the web app alongside other assistants | Separate hub connections | Share one service and hub connection |
| Recover an interrupted write | Read the rule again and reconcile manually | Use a local write record to check pending changes before retrying |
| Handle concurrent edits | Some operations check the rule revision | Check rule revisions before editing and layout revisions when moving cards |

### Measurements on one Linux x64 host

| Metric | 0.2.0 · TypeScript | 0.3.0 · Rust | Difference |
| --- | ---: | ---: | ---: |
| Start process and list all tools | 143.12 ms | 9.07 ms | 94% less time |
| Peak resident memory | 118.7 MiB | 23.1 MiB | 81% less memory |
| Six consecutive simulated calls | 4.88 ms | 8.63 ms | 3.75 ms longer |

Rust started faster and used less memory. It also saved recovery records to disk during writes. The older server finished the six calls faster in this test.

Each server ran five times against the same synthetic hub. We measured 12 sequences per run after warm-up and took the median of the five medians. The test excludes model inference, network latency and physical device response. [Reproduce the benchmark](tests/rehearsal/README.md#english)

</details>

## Deployment and language

- On one computer, the [local service](deploy/README.en.md#local-service) keeps the hub connection open when your assistant exits.
- For a NAS or several clients, use [Docker Compose](deploy/README.en.md#docker-compose). The guide covers the optional shared web app, account sign-in and [editing rules as local files](deploy/README.en.md#rust-cli).
- The CLI and MCP server follow the system locale. The web app follows your browser. Set `OH_MY_SAGE_LANG=zh` or `OH_MY_SAGE_LANG=en` to override the CLI and MCP language. Device names, variable names and existing rules stay as written.

Rules travel over the local network. You can use both runtimes without Home Assistant. Automatic sign-in contacts Xiaomi for initial authorization and reconnection. It currently supports mainland China accounts and the `xiaomi.gateway.hub1` hub. If Xiaomi revokes the authorization or it expires, sign in again. You can also enter a hub code manually without using the cloud sign-in flow.

The server may fetch public model specifications from `miot-spec.org`. Your chosen assistant or model provider processes your messages and tool results. Only grant hub access to clients you trust.

[Troubleshooting](deploy/README.en.md#troubleshooting) · [Issues](https://github.com/allocnode/oh-my-sage/issues) · [MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
