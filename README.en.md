![Oh My Sage · Edit Xiaomi Home automations in plain English](docs/images/hero-en.png)

[简体中文](README.md) · **English** · [Setup guide](deploy/README.en.md) · [Releases](https://github.com/allocnode/oh-my-sage/releases)

> Which rule keeps the hallway light on for five minutes? Change it to two minutes at night. Leave the daytime settings alone and show me the change first.

Oh My Sage connects an MCP-compatible assistant to **Xiaomi Home Geek Mode**. Your assistant can find the rules that use the light, check the trigger and timer, then preview an edit. After you confirm, it saves the rule to your hub. You can still open the same cards in the Xiaomi Home app.

![Ask for a shorter delay, preview five minutes changing to two, then confirm and check the saved rule](docs/images/process-en.png)

## Start with a read-only request

You need a Xiaomi Home hub with Geek Mode enabled, a computer on the same local network and Node.js 20 or later. In Xiaomi Home, open the main hub, tap the three dots and find its local IP address under Geek Mode.

Replace `<hub-ip>` below. Run both commands and select your client, such as Codex, OpenCode or Claude Code.

```bash
npx -y add-mcp oh-my-sage-mcp -g -n oh-my-sage --env "GATEWAY_URL=http://<hub-ip>"
npx -y skills add allocnode/oh-my-sage --skill mijia-automation -g
```

The first command adds the MCP server. The second installs the guide your assistant uses to read cards, check device capabilities and edit rules. Restart the client and try this request.

> Check the connection, then list the rules that turn on the hallway light. Which ones run at night? Don’t change anything.

The default server needs a fresh six-digit **Geek Mode code** from the hub settings. Each code works once. To reconnect after a service restart without fetching a new code yourself, [set up the Rust service and sign in with Xiaomi](deploy/README.en.md#xiaomi-account-sign-in). Enter phone numbers and SMS codes only on Xiaomi’s site.

If the installer doesn’t list your client, [configure MCP manually](deploy/README.en.md#stdio). Clients without skill support can use the [English rule editing guide](.agents/skills/mijia-automation/references/english.md).

## More requests to try

| Task | What to ask |
| --- | --- |
| Create a rule | Between 11 pm and 6 am, turn on the hallway light when someone walks in. Check whether it can dim. If it can, set it to 15%. |
| Edit a schedule | Move the weekday curtain timer from 7 to 7:30 am. Leave weekends and card positions alone. |
| Diagnose a trigger | The living room light came on at 11 last night. Which rule ran? Tell me if the logs don’t explain it. |
| Check dependencies | Which rules read or write the “Home occupied” variable? List them without deleting anything. |

If a write times out, read the rule again before retrying. The hub may have saved the change even if the reply never arrived.

## What changed in the Rust version

The two commands above still start the TypeScript server. For a NAS or a shared setup, you can choose the new Rust runtime. Both expose 32 MCP tools.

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

## Deployment and language

- On one computer, the [local service](deploy/README.en.md#local-service) keeps the hub connection open when your assistant exits.
- For a NAS or several clients, use [Docker Compose](deploy/README.en.md#docker-compose). The guide covers the optional shared web app, account sign-in and [editing rules as local files](deploy/README.en.md#rust-cli).
- The CLI and MCP server follow the system locale. The web app follows your browser. Set `OH_MY_SAGE_LANG=zh` or `OH_MY_SAGE_LANG=en` to override the CLI and MCP language. Device names, variable names and existing rules stay as written.

Rules travel over the local network. You can use both runtimes without Home Assistant. Automatic sign-in contacts Xiaomi for initial authorization and reconnection. It currently supports mainland China accounts and the `xiaomi.gateway.hub1` hub. If Xiaomi revokes the authorization or it expires, sign in again. You can also enter a hub code manually without using the cloud sign-in flow.

The server may fetch public model specifications from `miot-spec.org`. Your chosen assistant or model provider processes your messages and tool results. Only grant hub access to clients you trust.

[Troubleshooting](deploy/README.en.md#troubleshooting) · [Issues](https://github.com/allocnode/oh-my-sage/issues) · [MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
