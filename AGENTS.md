# AGENTS.md - oh-my-sage

## Project Overview

Xiaomi Mijia smart home AI Agent with dual-mode architecture:
- **Web Mode**: Next.js 14 + TypeScript + Ant Design + Vercel AI SDK
- **MCP Mode**: Model Context Protocol server for AI coding assistants

Communicates with Xiaomi gateway via WebSocket+ECJPAKE. Uses LLM tool-calling for smart home automation.

## Key Commands

```bash
# Web development
npm run dev              # Start Next.js dev server (127.0.0.1 only; dev:lan / start:lan listen on 0.0.0.0)
npm run build            # Production build

# MCP development  
npm run build:mcp        # Build MCP server only
npm link                 # Link oh-my-sage-mcp globally to test a local build (users install from npm)
npm run build:npm        # Assemble the publishable oh-my-sage-mcp package in dist/npm

# Quality checks
npm run lint             # ESLint (next/core-web-vitals)
npx tsc --noEmit         # TypeScript strict mode check
npx tsc --noEmit -p tsconfig.mcp.json   # MCP build type check

# Testing
npm run test:unit        # node:test via tsx, runs tests/**/*.test.ts
npx tsx --test <file>    # Run a single test file
```

**Note**: No Jest/Vitest. Unit tests use the built-in `node:test` runner through `tsx` and never touch a real gateway. There is no plain `npm test` script; use `test:unit`.

## Native runtime

- The npm bin is `scripts/launch-mcp.mjs`. The default remains TypeScript. Use `--native` or `OH_MY_SAGE_RUNTIME=native` to opt into the Rust workspace under `crates/`.
- Keep the tool contract in `tests/fixtures/mcp/catalog.json` aligned with the Web bridge and both MCP transports. Never pass Xiaomi account grants through tools, the model or logs.
- Offline checks: `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `cargo test --locked --workspace`, `node --test tests/native-install/launcher.test.mjs`. Keep the Cargo workspace version and the npm version in sync.

## Web and TypeScript MCP

### Web Mode (`src/`)
- `src/app/` - Next.js App Router, API routes, pages
- `src/components/` - React UI (Chat, DevicePanel, etc.)
- `src/server/` - Backend: AI/LLM integration, Agent core, shared gateway singleton, Session store, Skill loader

### MCP Mode (`src/core/` + `src/mcp/`)
- `src/core/` - Shared Core library (tools, gateway client, types), also used by Web mode
- `src/mcp/` - MCP Server implementation
- `dist/mcp/` - Build output for MCP

## MCP Development

**Building**: `npm run build:mcp` outputs to `dist/mcp/`. `dist/mcp/mcp/cli.js` is the TypeScript entry (npm launcher, Docker `CMD`, `deploy/install-local.*`); `dist/mcp/mcp/index.js` only exports `createServer` and friends and starts nothing when imported (run directly it still forwards to `cli.js` so services installed by older versions keep working)

**Global command**: users get `oh-my-sage-mcp` from npm (`npx -y oh-my-sage-mcp` or `npm install -g`); `npm link` is only for testing a local build

**Local testing**: `oh-my-sage-mcp` (stdio mode, default)

**HTTP mode**: `oh-my-sage-mcp --http` (or `MCP_TRANSPORT=http`) serves Streamable HTTP at `/mcp` plus `GET /healthz`. One long-lived process shares a single gateway login and draft store across all client sessions, so the one-time passcode survives client restarts. Env: `MCP_HTTP_HOST` (default `127.0.0.1`), `MCP_HTTP_PORT` (default `3790`), `MCP_AUTH_TOKEN` (required when not bound to loopback), `MCP_ALLOWED_HOSTS`, `MCP_SESSION_TTL_MINUTES`. Implementation in `src/mcp/http.ts`.

**Deployment modes** (user picks one at install; details in `deploy/README.md`):
- stdio: client spawns the process (default; heavy concurrency spams `MaxListenersExceededWarning` because of the MCP SDK stdio client's per-request `drain` listeners — log noise only, tools still succeed)
- Local PC service: `deploy/install-local.ps1` (Windows Scheduled Task) or `deploy/install-local.sh` (launchd / systemd --user), loopback only
- Private server: `Dockerfile` + `deploy/docker-compose.yml` + `deploy/.env.example`

**Docs layout**: `README.md` is the landing page: what it does, then a two-command install (`npx add-mcp ...` for the MCP config, `npx skills add ...` for the Skill), one short section for the persistent service, upgrade/uninstall, and the web version folded in `<details>`. Keep it short. `deploy/README.md` holds the reference material: script parameters, Docker steps, every client config shape, env vars and troubleshooting. Do not move parameter tables, Docker steps or env var references back into the root README. `add-mcp` (third-party) was verified 2026-11-02 to write stdio `env` and HTTP `headers` correctly for Claude Code, Cursor and OpenCode, preserving JSONC comments; it needs an interactive terminal unless `-a <agent> -y` is given.

**User-specific values in docs**: never write a concrete gateway IP, server IP, token, API key or passcode into anything a user copies (config blocks, commands, prompts to paste into an AI Agent, `.env.example`). Use placeholders such as `http://<网关 IP>`, `<服务器 IP>`, `<访问密码>`, `<登录码>`; a concrete value may appear only in prose as "例如 …". `.env.example` files leave required values empty so a forgotten field fails loudly instead of pointing at someone else's network.

**npm package**: the root `package.json` is the private web app and is never published. `scripts/build-npm-package.mjs` assembles `dist/npm/` as the standalone `oh-my-sage-mcp` package: version from the root `package.json`, dependencies limited to what `dist/mcp` actually requires (shared with the Docker image via `deploy/mcp-runtime-package.mjs`), plus `deploy/install-local.*`, README with absolute image URLs, and LICENSE. `scripts/smoke-npm-package.mjs` installs-and-runs the packed tarball (stdio handshake with 32 tools, HTTP `/healthz` + initialize). CI (`.github/workflows/ci.yml`) runs lint, both typechecks, unit tests, that smoke test on ubuntu/windows × Node 20/22/24, and a Docker build. The smoke test lives in the reusable `.github/workflows/package-smoke.yml` (builds and packs once on ubuntu, uploads the tarball as an artifact, then installs and runs it on each OS × Node without a repo `npm ci`); the install-and-run steps are the composite action `.github/actions/package-smoke`, which `release.yml` also uses. macOS is deliberately not in the PR/main CI: hosted macOS runners are often never acquired and the job is cancelled after 15 minutes, failing the run with no code fault. `.github/workflows/macos.yml` runs the same smoke test on macOS × Node 20/22/24 daily (03:00 Beijing) and on manual dispatch; trigger it before a release. Release: bump `version` in the root `package.json`, merge, push tag `v<version>`; `.github/workflows/release.yml` publishes via npm trusted publishing (OIDC, no token) and creates the GitHub release. The MCP server reports the package version (`SERVER_VERSION` reads `package.json`), so never hard-code it.

**Configuration** (stdio; users run the published npm package through `npx`):
```json
{
  "mcpServers": {
    "oh-my-sage": {
      "command": "npx",
      "args": ["-y", "oh-my-sage-mcp"],
      "env": { "GATEWAY_URL": "http://<网关 IP>" }
    }
  }
}
```

Client config shapes differ. `mcpServers` (`command` string + `env`) is the primary form shown in the docs; HTTP clients take `{"url": "http://127.0.0.1:3790/mcp", "headers": {"Authorization": "Bearer <token>"}}`. Some clients nest under their own key instead — for example OpenCode uses `mcp` with `"type": "local"`/`"command": [...]`/`"environment"`, and `"type": "remote"` with `"oauth": false` for HTTP.

**Client-agnostic docs**: this project targets any MCP host, not one client. Never make a single client the default voice or assume its config schema; a concrete client is fine only as a short labelled example alongside the generic form.

**Tool count**: 32 tools registered in `src/mcp/tools/` (auth 3, device 3, graph 13 + graph draft 6, variable 6, misc 1). Keep the README tool table in sync when adding or removing one.

**Output size**: tools return compact output by default. `mijia_get_graph` and `mijia_get_device` default to `detail="summary"`; pass `detail="full"` or `node_ids` for full objects. Prefer the compact rule text format (`.agents/skills/mijia-automation/references/rule-text-format.md`, shipped with the Skill; `docs/rule-text-format.md` is only a pointer; parser in `src/core/tools/ruleText.ts`): `mijia_get_graph format="text"` or `focus` to read, `mijia_patch_graph` with `add`/`replace`/`note`/`variables` to edit in one call, `mijia_put_graph_text` for whole-file sync (`scripts/rules.mjs`). Any change to the text format must keep the JSON -> text -> JSON round trip lossless; `nodesToText` falls back to a per-node `+{diff}` or `raw` line rather than dropping data. `mijia_update_graph` (full replace) is kept for compatibility. Card layout lives in `src/core/tools/layout.ts` (`arrangeNodes`: layered layout for new rules, incremental placement that never moves existing cards, collision re-check; `layoutReport` for overlap/edge-through-card/crossing estimates). `graphHash` ignores `cfg.pos` by design; position changes are tracked separately by `layoutHash` / `positionChangedIds` (`src/core/tools/graphHash.ts`), so a position-only patch is saved and guarded by `baseLayoutHash`. Never make `graphHash` include coordinates. Gateway reads go through `src/core/tools/gatewayCache.ts`: device list cached 30 s (forced refresh when a did/name is missing), rule scans cached by `getGraphList` `lastUpdateTime`; call `invalidateGraph` after any write/delete, and use `scanGraphs({fresh:true})` for safety checks such as variable deletion. Independent gateway requests should be issued with `Promise.all`; the gateway handles concurrent requests. Both validators accept a saved rule `id`; `mijia_validate_graph_capabilities` reports problems via `valid=false`, not `isError`.

## Skill System

Progressive disclosure in `.agents/skills/`:
- Layer 1: Catalog (name + description, ~50 tokens)
- Layer 2: Instructions (full SKILL.md via `activate_skill` tool)  
- Layer 3: Resources (files in `references/` via `read_skill_file` tool)

**Critical Skill**: `mijia-automation` - Required for creating automation rules via MCP. Located at `.agents/skills/mijia-automation/SKILL.md`.

## Code Conventions

### Imports
```typescript
// External libs first, then internal
import { streamText } from 'ai';
import { z } from 'zod';
import { GatewayClient } from '../gateway/client';
import { createGatewayManager } from '@/core/gateway/manager';  // Use @/ alias (maps to src/) for cross-module
```

### TypeScript
- Strict mode enabled - handle nulls explicitly
- Prefer `interface` over `type` for objects
- Explicit return types on exported functions
- `any` acceptable for gateway API responses (pragmatic)

### Tool Definitions (`server/ai/tools-adapter.ts` or `mcp/tools/`)
- Use `zod` schemas with `.describe()` for LLM
- Tools never throw: Core functions return `{ success: boolean, ... }`; MCP tools convert failures into an `isError` result
- Wrap gateway calls in try/catch, return `{ success: false, error: string }`

### API Routes
- Use `export const runtime = 'nodejs'`
- SSE format: `data: ...

`, end with `data: [DONE]

`

### Naming
- Files: camelCase for utils, PascalCase for React components
- Interfaces: PascalCase
- Constants: UPPER_SNAKE_CASE  
- Tool names: snake_case strings

## State Management

- **No Redux/Zustand on server**
- Gateway: shared singleton via `server/gateway/shared.ts`
- Session: JSON file-based store (`server/session/store.ts`, data in `.sessionstore/`)
- Client: React hooks with prop drilling

## Environment

Copy `.env.example` to `.env` and fill in the empty values:
```env
LLM_BASE_URL=https://api.openai.com/v1
LLM_MODEL=gpt-6.1-terra
LLM_API_KEY=                     # required
# LLM_TEMPERATURE=0.7            # optional
GATEWAY_URL=                     # required, e.g. http://192.168.0.5; there is no built-in default
# WEB_ALLOWED_HOSTS=             # extra Host names accepted by src/middleware.ts (loopback always allowed)
# WEB_AUTH_TOKEN=                # optional; when set every /api/* call needs Bearer or the cookie from POST /api/web-auth
# LLM_CONTEXT_TOKENS=100000      # context budget that triggers history compression
# OH_MY_SAGE_HOME=               # root for .sessionstore/ and .agents/skills/ (default cwd)
```

`src/middleware.ts` guards `/api/*` (decision logic in `src/server/security/requestGuard.ts`, pure and edge-safe): non-loopback Host must be in `WEB_ALLOWED_HOSTS` (DNS rebinding), a present Origin must match Host, POST/PUT/PATCH must send `application/json` (bodyless DELETE may omit it), and `WEB_AUTH_TOKEN` if set. Not-connected API answers carry `code: "GATEWAY_NOT_CONNECTED"`; the page returns to login on it. Route handlers that only export `GET()` need `export const dynamic = 'force-dynamic'`, otherwise Next prerenders their response at build time.

## Comments

Chinese comments are used throughout - match existing style.
Use section dividers: `// ==================== Section Name ====================`
