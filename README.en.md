# Oh My Sage

**Tell your AI assistant what you want your home to do. It can build a Xiaomi Home Geek automation or change one you already use.**

[Download the desktop app](https://github.com/allocnode/oh-my-sage/releases/latest) · [简体中文](README.md) · [Desktop setup](docs/desktop.md#desktop-app)

![Movie night with a hallway light](docs/images/movie-night.png)

> The lights keep going out halfway through a movie. Find the rule that turns them off. If the sensor can detect someone sitting still, wait until the room has been empty for ten minutes. Restart the timer if anyone comes back.

Ask your assistant to check the sensor first. A motion sensor can miss someone sitting still. If yours only detects movement, try adding one more condition. “Leave the lights on while the TV is on.”

![Desktop chat](docs/images/desktop/light.png)

## Why did the light come back on?

One rule turns off the wall light after five seconds. A second switches on a night light when the wall light goes out. In **Rehearsal**, choose **Run together** and select both rules. The timeline shows which one would issue each command. No lights are switched during the simulation.

![Two rules acting at the same time](docs/images/desktop/joint.png)

To investigate last night, open **Trace** to compare hub logs. Check **Devices → History** for readings after a command. Gaps in the records leave the actual state unknown.

[Initial states](docs/images/desktop/hub-rehearsal.png) · [Before and after](docs/images/desktop/simulation.png)

## Change a phone scene

Under **Automations**, choose the Xiaomi Home app tab. Open a scene, select a device by room, then set the mode and temperature. [See the narrow layout](docs/images/desktop/mobile-temperature.png).

![Editing the evening scene](docs/images/desktop/mobile-editor.png)

## What can my devices do?

![Devices by room](docs/images/desktop/devices.png)

| Task | Where it runs |
| --- | --- |
| Add triggers, checks and actions with **Device cards** | Saved native rules run on the hub even after your computer shuts down. |
| Read sensors and control authorized devices | A home service with a paired hub certificate and device grants. |
| Set temperature, mode and fan speed | [Supported VRF gateways](docs/images/desktop/ac.png) on the LAN. |
| Recall a camera preset | Supported cameras via the local hub. Calibration requires a separate Xiaomi session. |

A local control may have no native Geek card. Use the device panel or configure a [variable bridge](docs/native-mips.md#english) for supported properties. Keep the service running for bridged rules. Hub certificate renewal needs a permitted issuer or the paired Home Assistant adapter. [See connection status](docs/images/desktop/routes.png).

## Get started

Enable Geek mode on your Xiaomi hub. Connect your computer to the same network, [install the app](https://github.com/allocnode/oh-my-sage/releases/latest), then choose this computer, your NAS or an existing service. Sign in with Xiaomi Home and choose an assistant you already use. Desktop chat helps draft edits. Save them in the editor.

[Setup](docs/images/desktop/welcome.png) · [Service and assistants](docs/images/desktop/service.png) · [Model settings](docs/images/desktop/model-wide.png)

To use an MCP client directly, install Node.js 22.20+ and Git. Replace `<hub IP>` with the LAN address displayed by your main hub.

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<hub IP>"
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

An MCP client can write changes directly. Ask it to show you the changes first if you want to review them.

Screenshots show the 0.9.2 desktop frontend in Chinese with simulated home and account data. The movie scene is an illustration.

## Technical details

Oh My Sage includes an MCP server, a desktop app, and a skill that teaches your assistant how to build rules in Geek Mode.

- [Deployment guide](deploy/README.en.md) covers three ways to run the server, client settings, automatic Xiaomi account sign-in, and Docker.
- The [desktop app guide](docs/desktop.md#desktop-app) covers NAS setup, device controls, privacy, and how to verify your download.
- [Simulate a rule](docs/rehearsal.md) · [Check device capabilities](docs/device-evidence.md#english) · [Connect directly to the local hub](docs/native-mips.md#english)
- [Performance tests and results](tests/rehearsal/README.md#english)

<details>
<summary>Tool list</summary>

The default TypeScript MCP server has 32 tools for connecting to the hub, looking up devices, reading and editing rules, and managing variables. The Rust server bundled with the desktop app and used for NAS installations adds 15 more.

| Purpose | Tools |
| --- | --- |
| Rooms and preferences | `mijia_get_rooms`, `mijia_device_preferences` |
| Health and connectivity | `mijia_health_check`, `mijia_get_data_sources` |
| Readings and history | `mijia_get_properties`, `mijia_get_history` |
| Snapshots and rule diagnostics | `mijia_snapshot`, `mijia_compare_snapshot`, `mijia_trace` |
| Device controls (off by default, separate setup required) | `mijia_control_capabilities`, `mijia_control`, `mijia_climate` |
| Cameras | `mijia_camera_presets`, `mijia_camera_ptz`, `mijia_calibrate_camera` |

</details>

[MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
