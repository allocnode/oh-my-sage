# ![Oh My Sage · Tell your AI assistant how you want your Xiaomi Home automations to work](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/01-hero-en.png)

[简体中文](README.md) · **English** · [Setup guide](deploy/README.en.md) · [Releases](https://github.com/allocnode/oh-my-sage/releases)

**[Download Oh My Sage 0.8.2](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.2)** · [Windows x64 EXE](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.2/Oh-My-Sage_0.8.2_windows-x64.exe) · [Mac Apple silicon DMG](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.2/Oh-My-Sage_0.8.2_macos-arm64.dmg) · [Mac Intel DMG](https://github.com/allocnode/oh-my-sage/releases/download/v0.8.2/Oh-My-Sage_0.8.2_macos-intel.dmg) · [Linux and other installers](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.2)

The release also includes offline NAS images for AMD64 and ARM64, plus SHA256 checksums.

**Want to change an automation? Tell your AI assistant what you’d like it to do. With Oh My Sage, it can pick the right cards in Xiaomi Home Geek Mode, connect them, and edit an existing rule or build one from scratch.**

## Sound familiar?

![The lights go out during a movie, the bathroom fan runs all night, the curtains open early on Saturday, and a light comes on in the middle of the night.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/02-troubles-en.png)

You settle in on the sofa to watch a movie. A few minutes later, the lights go out. You wave at the sensor. The lights come back on. A few minutes later, you’re waving again.

The rule on your phone says “Lights off when everyone leaves.” You open Geek Mode and find a tangle of cards and lines. Somewhere in there, “nobody moved” turned into “the room is empty.”

## Say what you want to happen

![A tangle of connections on the left and three cards laid out after one request on the right.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/03-say-it-en.png)

> Wait until the living room’s been empty for ten minutes before turning off the lights. If anyone comes back, start the timer over.

Connect Oh My Sage to an assistant like Codex, Claude Code, or OpenCode. It can check which sensors you have, find the rule that turns the lights off, and talk you through a fix.

Once you save a rule built with Xiaomi Home’s own cards, it runs on your hub. You can turn off your computer.

## Four requests to try at home

Change a few words in any of these examples and send it to your assistant.

### Keep the lights on during a movie

![A motion sensor misses someone sitting still on the sofa. A presence sensor can still tell they’re there.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/04-movie-light-en.png)

> The living room lights keep going out while I’m watching a movie. Find the rule that’s doing it. I want the lights to stay on until everyone’s left the room, then wait ten minutes before turning them off. Tell me your plan first and wait for my OK.

A motion sensor can lose track of you when you sit still. Even a 30-minute delay can leave you in the dark halfway through a movie.

Ask your assistant to check which sensor you have. If it can detect someone sitting still, use that to decide when the room is empty. If it only picks up movement, ask about other options, like pausing the lights-off rule during movies.

### Let the bathroom fan run until the air clears

![The fan starts when humidity rises above 75% and stops after five minutes below 60%.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/05-bathroom-fan-en.png)

> Turn on the bathroom fan when humidity goes above 75%. Once it’s been below 60% for five minutes, turn the fan off. If I turned it on myself, leave it on.

First, have your assistant check that Geek Mode can read the humidity and switch the fan on and off. If it can’t tell who started the fan, stick to turning it off by hand.

Those percentages are just a starting point. If the fan stops too soon, try “Let it run for another ten minutes before switching it off.”

### Sleep in on weekends

![The curtains open fully at 7 am on weekdays. On weekends they open a little at 9 am and all the way at 9:10.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/06-weekend-curtain-en.png)

> Keep opening the bedroom curtains at 7 am Monday through Friday. On weekends, open them just a crack at 9 am, then all the way ten minutes later. If I close them again during those ten minutes, leave them closed for the rest of the day.

Some curtain motors can only open or close all the way. Ask your assistant to check whether yours can stop partway before it changes the rule.

### Why did the light come on last night?

![The hub log shows an automation that ran at 11:02 pm.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/07-night-light-en.png)

> The living room light came on by itself around 11 last night. Can you check whether any automations tried to turn it on around then?

Your assistant can look through the hub’s log for a rule that sent the command. If it finds one, it can trace it back to the card that triggered it.

Older entries may already be gone. And the log alone can’t tell you whether someone pressed the wall switch.

## How to change a rule through MCP

![Describe the change, let the assistant check your setup, review its plan, then save the rule to the hub.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/08-how-it-works-en.png)

1. **Describe what you want.** Say it the way you’d explain it to someone at home. You don’t need to know the names of the cards.
2. **Ask your assistant to check your setup.** Which sensors can it use? Do any other rules control the same light?
3. **Review the plan.** Ask what it’ll change and which rules that affects.
4. **Have it save the rule to your hub.** Ask it to check the connections between cards and what your devices support first. If you just edited the same rule on your phone, ask it to read the rule again.

New rules are enabled by default when saved. They run when their conditions are met. Your assistant may save changes through MCP without asking first. To review the plan before it does, add this to your request.

> Tell me what you’re going to change and wait for my OK before you do it.

## What if a device can’t do what you want?

![The lamp can dim on command but can’t report manual dimming. A double press on a wireless switch can trigger both actions instead.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/09-cannot-en.png)

Say you’d like the curtains to close when you dim a lamp. Some lamps can dim on command but never tell the hub when you turn the knob. The hub has no way to know it’s time to close the curtains.

You could have a double press on a wireless wall switch dim the lamp and close the curtains together. Ask your assistant which options your devices support.

AI can misunderstand a request. And even if the hub acknowledges a command, the light might still be off. Try the automation yourself once you’ve set it up.

## What you’ll need

![A Xiaomi Home hub with Geek Mode enabled, a computer, and an AI assistant on that computer.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/10-what-you-need-en.png)

1. **A Xiaomi Home hub with Geek Mode.** In the Xiaomi Home app, open your hub and tap **···** in the top right. Look for **自动化极客版** (Geek Mode). If it’s missing, you can’t use Oh My Sage with that hub yet.
2. **A computer on the same home network as the hub.** You only need it on when you want to check or change a rule.
3. **Want AI to edit rules for you?** Use an assistant that supports MCP on your computer, such as Codex, Claude Code, Cursor, or OpenCode. You can also edit automations yourself in the desktop app without an assistant.

Oh My Sage is free. Your assistant’s usual charges still apply.

## Two ways to use Oh My Sage 0.8.2

| | Connect your assistant via MCP | Desktop app |
| --- | --- | --- |
| What can I do? | Ask your assistant to create, edit, or disable Geek mode automations. | Drag cards on the Geek mode canvas or choose devices and actions for Xiaomi Home app automations. |
| Where do changes go? | Your assistant can write directly to the hub. | When you save, Geek mode rules go to the hub and phone automations sync to Xiaomi Home. Simulations stay on your computer. |
| How do I connect? | The setup below uses your hub’s address and a six-digit Geek Mode code. | Run locally and sign in by QR code or SMS, or connect to an existing service. |

### Set up MCP in your assistant to edit automations

<a id="connect-your-assistant-to-your-hub"></a>

**Step 1. Find your hub’s address.**

![In Xiaomi Home, open the main hub, tap the three dots, and select Geek Mode to find the address and login code.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/12-find-code-en.png)

In Xiaomi Home, open your main hub, tap **···** → **自动化极客版** (Geek Mode), and turn it on. Write down the address shown there. It’ll look something like `192.168.1.10`. You’ll need the six-digit code in step 3.

**Step 2. Ask your assistant to install Oh My Sage.**

Send this to the assistant you normally use. Replace `<hub-ip>` on the last line with the address you just wrote down.

```text
Please install Oh My Sage so you can check my Xiaomi Home devices and edit automations in Geek Mode.

The project is at https://github.com/allocnode/oh-my-sage
Follow the MCP setup instructions in the README to install oh-my-sage-mcp and mijia-automation.
Set them up for this assistant only. Check for Node.js 22.20+ and Git first.
Install either one if it’s missing, and update Node.js if it’s too old.
Tell me how to connect when you’re done. Leave my automations alone for now.

My hub’s address is <hub-ip>
```

**Step 3. Connect to your hub.**

Restart your assistant. Go back to the same page in Xiaomi Home, get the current six-digit code, and ask your assistant to connect.

> Connect to Xiaomi Home Geek Mode using the code `<login-code>`. Show me the lights and sensors in my living room. Don’t change anything yet.

If it can list the devices in your living room, you’re connected.

Each code works once. With this setup, you’ll usually need a fresh code after restarting your assistant. To keep the connection open, [run Oh My Sage in the background](deploy/README.en.md#local-service).

<details>
<summary>Install the MCP server and skill yourself</summary>

1. Install [Node.js](https://nodejs.org/) 22.20.0 or later and [Git](https://git-scm.com/).
2. On Windows, press the Windows key, type `cmd`, and press Enter. On a Mac, open Terminal.
3. In the first command, replace `<hub-ip>` with your hub’s address. Remove the angle brackets too. Paste each command separately and press Enter after each one. If a list appears, select only the assistant you use.

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<hub-ip>"
```

```bash
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

The first command lets your assistant connect to the hub. The second teaches it how to put cards together in Geek Mode. If your assistant isn’t listed, [set it up manually](deploy/README.en.md#stdio).

</details>

### Edit automations in the desktop app

1. Download an installer from [GitHub Release v0.8.2](https://github.com/allocnode/oh-my-sage/releases/tag/v0.8.2). Most Windows PCs use the x64 EXE. Choose ARM64 for a Windows PC with an Arm processor. On a Mac, choose the DMG for Apple silicon or Intel. Linux packages come in DEB, RPM, and AppImage formats for x64 and ARM64.
2. [Check the SHA256 checksum](docs/desktop.md#desktop-app), then open the installer. Your computer may warn that it can’t verify the developer.
3. **Try the example.** Open the app, click **Explore first** in the top right, then **Simulate a hallway light**. You don’t need to sign in or set up an AI assistant.

![With a two-minute timer, the hallway is dark on the way back. With five minutes, the light stays on until 00:07.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/13-hallway-preview-en.png)

You walk down the hall for a glass of water at 23:59 and come back at 00:02. With a two-minute timer, the light goes out at 00:01. Change it to five minutes and the light’s still on when you come back. Walking past the sensor again restarts the timer, so the light stays on until 00:07.

That’s a simulation. Your computer works out the timing and the lights in your home stay as they are.

**Ready to edit your own rules?** Click **Connect Xiaomi Home**, then **Run locally**. Scan the QR code with Xiaomi Home and check the home and hub. You’ll need a mainland China Xiaomi account and a `xiaomi.gateway.hub1` hub with Geek mode enabled. You can skip the assistant setup.

Open **Automations** and choose where you created the rule.

- **Geek mode**. Open a rule and select a card on the canvas to change a condition or delay. Click **Preview** to see when the light would turn off. Return to the canvas and save to update the rule on the hub.
- **Xiaomi Home app**. Choose a home, open an automation, and click **Add action**. Pick a device, then choose what it should do. Click **Save to Xiaomi Home** to sync the change to your phone.

The [chat assistant](docs/desktop.md#choose-a-chat-model) can help you figure out why a rule failed and suggest changes. You make and save those changes in the [editor](docs/desktop.md#edit-automations).

**Using a NAS?** The [SSH installer](docs/desktop.md#install-on-nas) checks for an existing service first. For a new installation, choose an access password of 8 to 128 characters. The app pairs automatically. To connect another computer, enter the service address and that password. An IP address alone uses port `3790`. For other ports, enter `IP:port`.

The app tries to restore your saved connection first. It also looks for local Codex and OpenCode settings. If you see **Connect directly**, check the source and address before clicking. For manual setup, enter an older server’s access token in the password field or use a one-time code under **Advanced options**. [Which settings allow a direct connection?](docs/desktop.md#connect-to-an-existing-service)

## More things to ask your assistant

| What you want | What to say |
| --- | --- |
| Take stock | What automations do I have? Explain what each one does in plain English. Leave everything as it is for now. |
| Get a reminder about the front door | If the front door’s been open for two minutes, have my XiaoAI speaker remind me. Keep it quiet after 10 pm. Check whether my devices can do this first. |
| Replace a sensor | I replaced the sensor in the entryway. List the rules that still use the old one. Wait for my OK before changing them. |
| Find out why a rule failed | “Lights on when I get home” didn’t work yesterday. Can you see where it got stuck? |
| Pause a rule while you’re away | Disable “Open the curtains in the morning” for now. Keep the rule so I can turn it back on when I get home. |

## Before you start

- **Your assistant can see information about your home.** Once the desktop app connects, the assistant can look up devices, automations, variables, and logs as needed. Your model provider may receive your messages and the results of those queries.
- **Keep your Xiaomi password and SMS codes out of chat.** Scan QR codes with Xiaomi Home. Enter SMS codes only on Xiaomi’s own sign-in page. The six-digit Geek Mode code you get from the hub is a separate code.
- **You can’t undo a deletion.** If you’re unsure, disable the rule for now. Before a big change, ask your assistant to save a complete copy of the original rule on your computer.
- **Keep Oh My Sage on your home network.** Don’t open a port on your router to let people connect from the internet.

## Common questions

![The Xiaomi Home hub keeps running its own automations when the computer is off.](https://cdn.jsdelivr.net/gh/allocnode/oh-my-sage@f2cab18755446d24f0a665ceaa8b9da023e13cc7/docs/images/14-offline-en.png)

<details>
<summary>Will my automations still work when my computer is off?</summary>

Yes. The hub stores and runs rules built with Xiaomi Home’s own cards. You only need your computer to check or edit them.

</details>

<details>
<summary>Could my assistant mess up a rule I already use?</summary>

It can edit a few cards in a rule and leave the rest where they are. But it can also misunderstand you, and Oh My Sage has no Undo button. Start with a rule you can live without and ask to see the plan before anything changes.

</details>

<details>
<summary>My assistant says the request timed out. Should I try again?</summary>

Check first. The hub may have saved the rule even if the reply never arrived. Ask your assistant, “Read the rule again and check whether the change went through.”

</details>

<details>
<summary>Do I need Home Assistant?</summary>

No. Oh My Sage connects directly to your Xiaomi Home hub.

</details>

<details>
<summary>What if I still can’t connect?</summary>

Check that your computer and hub are on the same home network, the hub’s address hasn’t changed, and you’re using a fresh login code. If you’re still stuck, try the [troubleshooting guide](deploy/README.en.md#troubleshooting) or [ask on GitHub](https://github.com/allocnode/oh-my-sage/issues). Hide addresses, account details, and login codes before posting screenshots.

</details>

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
