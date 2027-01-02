# Deploy Oh My Sage

[中文](README.md) · [Desktop downloads for 0.9.3](https://github.com/allocnode/oh-my-sage/releases/tag/v0.9.3) · [Desktop setup](../docs/desktop.md#desktop-app)

Enable **Geek Mode** in the Xiaomi Home app and note the main hub’s local IP address. The machine running Oh My Sage needs network access to the hub. Replace every placeholder in angle brackets, including the brackets themselves.

| What you need | How to run it | How sign-in works |
| --- | --- | --- |
| One agent, minimal setup | [stdio](#stdio) | The agent starts the process. Manual sign-in needs a fresh hub code after restart. |
| Several clients on one computer | [Local service](#local-service) | Clients share a hub connection on loopback. |
| A NAS or a shared web app | [Docker Compose](#docker-compose) | HTTP clients share the service. The optional Rust backend can [obtain hub codes automatically](#xiaomi-account-sign-in). |

## Language

The repository defaults to Chinese. The web app follows the browser’s `Accept-Language` header. Change your browser’s preferred language and reload. Without a preference the page opens in Chinese.

The CLI and MCP server use the host’s locale. Set **`OH_MY_SAGE_LANG=zh`** or **`OH_MY_SAGE_LANG=en`** in the process environment to override it. With Compose, set it in `deploy/.env` and run the same `up` command again. For stdio, add it to the client’s `env` block and restart the client. Refresh the tool list after a change. Device names, rule contents and IDs stay as written.

## stdio

Install Node.js 20 or later. Add this entry to the agent’s MCP configuration and restart the agent.

```json
{
  "mcpServers": {
    "oh-my-sage": {
      "command": "npx",
      "args": ["-y", "oh-my-sage-mcp"],
      "env": { "GATEWAY_URL": "http://<hub-ip>" }
    }
  }
}
```

Check `mijia_status` first. If disconnected, get a fresh six-digit Geek Mode code from the hub settings in Xiaomi Home and use `mijia_auth`. If you omitted `GATEWAY_URL`, supply `gateway_url` when signing in. Each attempt consumes the code.

An unversioned `npx` command may reuse a cached package. Use `oh-my-sage-mcp@latest` to update or `oh-my-sage-mcp@<version>` to pin a [published version](https://www.npmjs.com/package/oh-my-sage-mcp?activeTab=versions). With a global installation, run `oh-my-sage-mcp` directly.

## Local service

Install the package globally, then run the installer for your platform. Both scripts default to TypeScript, start at user login and check `/healthz`. To replace an existing installation, supply all options again and add `--replace` (Windows: `-Replace`). Service names start with an ASCII letter or digit and may also contain dots, underscores and hyphens, up to 80 characters.

Use `--native` (Windows: `-Native`) to run the Rust binary bundled with the npm package. The installer checks the platform, SHA-256 and version. Rust starts offline by default. For a live hub, set `MIJIA_LIVE_GATEWAY=1` and `MIJIA_TRUSTED_HUB_DID` (numeric hub ID) before installing, then pass the address with `-g` or `-GatewayUrl`.

```bash
npm install -g oh-my-sage-mcp
```

**macOS and Linux**

```bash
bash "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.sh" -g "http://<hub-ip>"
```

macOS uses a launchd user agent. Linux uses a systemd user service. To keep it available while signed out on Linux, run `loginctl enable-linger "$USER"`.

**Windows** requires Node.js 20.6 or later for `--env-file`. The installer creates a scheduled task for the current user. Run it in PowerShell.

```powershell
powershell -ExecutionPolicy Bypass -File "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.ps1" -GatewayUrl "http://<hub-ip>"
```

| Option | macOS / Linux | Windows |
| --- | --- | --- |
| Hub address | `-g` | `-GatewayUrl` |
| Port, default 3790 | `-p` | `-Port` |
| Optional loopback token | `-t` | `-Token` |
| Service name, default `oh-my-sage-mcp` | `-n` | `-TaskName` |
| Run the bundled Rust binary, offline by default | `--native` | `-Native` |
| Replace this service’s configuration and supply all options again | `--replace` | `-Replace` |
| Remove the service | `-u` | `-Uninstall` |

To upgrade, repeat the global installation and rerun the installer. To run in the foreground instead, set `GATEWAY_URL` in your environment and run `oh-my-sage-mcp --http`.

## Docker Compose

```bash
git clone https://github.com/allocnode/oh-my-sage.git
cd oh-my-sage/deploy
cp .env.example .env
```

Edit `deploy/.env` before starting. Keep secrets out of Git, chat and screenshots. Generate a token locally with `openssl rand -hex 32`.

```dotenv
GATEWAY_URL=http://<hub-ip>
MCP_AUTH_TOKEN=<mcp-token>
MCP_ALLOWED_HOSTS=<server-hostname>,<server-ip>
MCP_PORT=3790
```

Include the hostnames or IPs clients use to reach the **server**, without ports. Compose requires both the token and the allowed hosts. For the shared web app, complete the [additional settings](#xiaomi-account-sign-in) before starting.

```bash
docker compose up -d --build
curl -fsS "http://<server-ip>:3790/healthz"
```

The default TypeScript service uses port mapping. It reaches the hub over WebSocket and may query `miot-spec.org` for public model specifications. To update a source checkout, run `git pull --ff-only` and repeat the Compose command with the same profile. Preserve the named volumes.

## Xiaomi account sign-in

The Compose web profile requires the Rust runtime. Automatic code retrieval supports a mainland China Xiaomi Home account and a primary hub (`xiaomi.gateway.hub1` or BE3600 Pro `xiaomi.router.rp02`) with Geek Mode enabled. Assign the hub a stable private IPv4 address. Verify its numeric device ID (DID), model, address and home in your device inventory.

Add these settings to `deploy/.env`. Generate a second independent token for the web app. For web chat, supply an OpenAI-compatible API endpoint, model and API key.

```dotenv
MCP_RUNTIME=native
MIJIA_LIVE_GATEWAY=1
MIJIA_TRUSTED_HUB_DID=<hub-device-id>
MIJIA_AUTO_LOGIN=1
WEB_AUTH_TOKEN=<separate-web-token>
LLM_BASE_URL=<model-api-base-url>
LLM_MODEL=<model-name>
LLM_API_KEY=<model-api-key>
```

1. Run `docker compose --profile web up -d --build` in `deploy`.
2. Open `http://127.0.0.1:3000` on the server. For remote access, use an SSH tunnel or a trusted HTTPS reverse proxy and add the hostname used in the browser to `WEB_ALLOWED_HOSTS`. Keep both services off the public internet.
3. Enter the web token. Choose **Scan with Xiaomi Home** or **Sign in by SMS**. Enter your phone number and SMS code only on Xiaomi’s site. Keep the original tab open while confirming. If the request expires, start again.
4. Check the hub with `mijia_status` and `{"verify":true}`. Both `connected` and `responsive` should be true.

The web backend stages the authorization in the private `mijia-account` volume. Rust checks the hub identity with Xiaomi, obtains a single-use code and verifies the hub again over the LAN. It replaces the old authorization only after local authentication succeeds and the identity matches. Temporary outages keep the pending authorization for retry. An identity mismatch or rejection pauses automatic login. Only the two services should have access to this volume.

Initial automatic sign-in and reconnection require Xiaomi’s services. An active session uses local reads and writes. Three consecutive missed one-minute probes trigger reconnection. Network retries wait one minute, then five, then fifteen minutes, continuing at fifteen-minute intervals. Reconnection never replays writes. Expired or revoked authorization requires a new sign-in.

`mijia_disconnect` affects all shared clients and pauses automatic sign-in for the running process. To keep it disabled, set `MIJIA_AUTO_LOGIN=0` and recreate the services. Manual hub codes remain available and the stored grant stays in the volume.

### Standalone web app

From the repository root, run `npm ci` and copy `.env.example` to `.env`. Fill in `GATEWAY_URL` and the three `LLM_*` settings above. Start with `npm run dev` or use `npm run build` followed by `npm start`. The default address is `http://127.0.0.1:3000`. Set `WEB_AUTH_TOKEN` and `WEB_ALLOWED_HOSTS` before using `npm run dev:lan` or `npm run start:lan`.

By default, the standalone web app opens its own hub connection. To share a Rust service, set `OH_MY_SAGE_URL` to its full `/mcp` endpoint and `OH_MY_SAGE_TOKEN` to its MCP token in the web backend. Use a distinct web token. For automatic sign-in, configure both processes with the same hub and sign-in settings and point `MIJIA_ACCOUNT_FILE` at the same private file using absolute paths. On Linux restrict the parent directory to the service user and the file to mode `0600`.

## HTTP clients

For a local service use `http://127.0.0.1:3790/mcp`. For a private server use its reachable address. Omit `headers` only for a loopback service configured without a token.

```json
{
  "mcpServers": {
    "oh-my-sage": {
      "url": "http://<server-ip>:3790/mcp",
      "headers": { "Authorization": "Bearer <mcp-token>" }
    }
  }
}
```

**OpenCode 2** reads the token from the client’s environment in this HTTP example.

```json
{
  "mcp": {
    "servers": {
      "oh-my-sage": {
        "type": "remote",
        "url": "http://<server-ip>:3790/mcp",
        "oauth": false,
        "headers": { "Authorization": "Bearer {env:OH_MY_SAGE_TOKEN}" },
        "codemode": true
      }
    }
  }
}
```

For stdio in OpenCode 2, replace the `oh-my-sage` object with the following.

```json
{
  "type": "local",
  "command": ["npx", "-y", "oh-my-sage-mcp"],
  "environment": { "GATEWAY_URL": "http://<hub-ip>" },
  "codemode": true
}
```

In [Code Mode](https://opencode.ai/docs/mcp-servers/#permissions), allow `execute` and use `search({ namespace: "oh-my-sage", query: "mijia_get_graphs" })` to inspect the signature. This example returns the names of enabled rules.

```js
const {graphs} = await tools["oh-my-sage"].mijia_get_graphs({});
return graphs.filter(rule => rule.enable).map(rule => rule.name);
```

MCP clients can inspect schemas with `tools/list` and read objects from `structuredContent`. The `response_format` option changes the text representation. Narrow a query if a read exceeds the response limit. When a write returns `truncated:true`, verify the saved state before taking further action.

### HTTP settings

| Variable | Purpose |
| --- | --- |
| `MCP_TRANSPORT` | Defaults to `stdio`. Set `http` to run as if passing `--http`. |
| `MCP_HTTP_HOST` / `MCP_HTTP_PORT` | Default listener is `127.0.0.1:3790`. Off loopback, a bearer token is required. |
| `MCP_ALLOWED_HOSTS` | Comma-separated hostnames or IPs allowed in the HTTP Host header. Include the address clients use when binding to `0.0.0.0`. |
| `MCP_SESSION_TTL_MINUTES` | Idle client sessions expire after 30 minutes by default. The shared hub connection and drafts have separate lifetimes. |

## Rust CLI

The npm release workflow stages native binaries for Linux x64, Linux ARM64 and Windows x64. Use `oh-my-sage-mcp --native --http` or set `OH_MY_SAGE_RUNTIME=native`. To use your own build, point `OH_MY_SAGE_NATIVE_BIN` at an absolute path to a matching version. Optionally set `OH_MY_SAGE_NATIVE_SHA256`. Explicit native mode exits if verification fails.

Build from the repository root with `cargo build --locked --release --bin mijia-geek-mcp`. The native server starts offline by default. A live writable connection needs `GATEWAY_URL`, `MIJIA_LIVE_GATEWAY=1` and `MIJIA_TRUSTED_HUB_DID`.

For rule files, configure `OH_MY_SAGE_URL` and `OH_MY_SAGE_TOKEN` to reuse the running HTTP service. These examples check connectivity, fetch local files and preview a change.

```bash
target/release/mijia-geek-mcp rules call mijia_status '{"verify":true}'
target/release/mijia-geek-mcp rules pull
target/release/mijia-geek-mcp rules status
target/release/mijia-geek-mcp rules push "<rule-file>" --dry-run
```

Review changes before removing `--dry-run`. Keep the original rule revision (`baseHash`) and include `baseLayoutHash` for layout edits. On conflict, fetch the latest rule and reconcile the edits. If a write times out, read the saved state before retrying.

Keep the state directory private. Set `OH_MY_SAGE_STATE_DIR` to select a dedicated location for drafts and recovery records. Defaults are `%LOCALAPPDATA%\oh-my-sage` on Windows and `$XDG_STATE_HOME/oh-my-sage` or `~/.local/state/oh-my-sage` elsewhere.

## Troubleshooting

Keep the state directory (`OH_MY_SAGE_STATE_DIR`) private and local to one host. Rust keeps drafts in `graph-drafts.json`. TypeScript writes new drafts to `graph-drafts-ts.json` and never modifies the old file. Finish older drafts with their original service before upgrading or create them again. Drafts expire after 30 minutes.

| Symptom | Check |
| --- | --- |
| `/healthz` says `ok:true` but the hub does not respond | This checks the server process. Use `mijia_status` with `verify:true` to test a real hub response. |
| HTTP 401 | Match the bearer token to `MCP_AUTH_TOKEN`. Use the separate web token for the web app. |
| HTTP 403 | Match the client’s hostname to the relevant allowed-host list. Check the web request origin if using a reverse proxy. |
| Port already in use | Pick another port with `-p`, `-Port` or `MCP_PORT`, then update the client URL. |
| Hub code rejected | Check the selected home and hub, then get a fresh code. Use an existing healthy session when available. |
| Local service fails to start | Check `~/Library/Logs/oh-my-sage-mcp.log` on macOS, `journalctl --user -u oh-my-sage-mcp` on Linux, or the scheduled task’s last result on Windows. |
| Container fails to start | Run `docker compose logs oh-my-sage-mcp` or `docker compose --profile web logs web`. Remove secrets before sharing logs. |
