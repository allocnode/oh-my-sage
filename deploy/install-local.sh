#!/usr/bin/env bash
# 将 oh-my-sage MCP Server 安装为本机常驻服务（HTTP 模式，仅监听 127.0.0.1）
#   macOS: launchd LaunchAgent（登录时启动，退出后自动重启）
#   Linux: systemd --user 服务（Restart=on-failure）
#
# 用法（npm install -g oh-my-sage-mcp 后运行包里的这个脚本，或在仓库根目录先 npm run build:mcp）：
#   bash "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.sh" [-g http://<网关 IP>] [-p 端口] [-t 访问密码] [-n 服务名]
#   bash "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.sh" -u   # 卸载
set -euo pipefail

GATEWAY_URL="${GATEWAY_URL:-}"
PORT=3790
TOKEN=""
NAME="oh-my-sage-mcp"
UNINSTALL=0
REPLACE=0
NATIVE=0
umask 077

# Use the same language precedence as the MCP launcher, including Bash 3.2 on macOS.
installer_language() {
  local override="${OH_MY_SAGE_LANG:-}" preferred="${LANGUAGE:-}" locale code
  case "${override%%[-_.@]*}" in
    [zZ][hH]) echo zh; return ;;
    [eE][nN]) echo en; return ;;
  esac
  locale="${LC_ALL:-${LC_MESSAGES:-${preferred%%:*}}}"
  locale="${locale:-${LANG:-}}"
  if [ -z "$locale" ] && [[ "${OSTYPE:-}" == darwin* ]]; then
    locale="$(defaults read -g AppleLocale 2>/dev/null || true)"
  fi
  code="${locale%%[-_.@]*}"
  case "$code" in
    [zZ][hH]) echo zh ;;
    [a-zA-Z][a-zA-Z]|[a-zA-Z][a-zA-Z][a-zA-Z]) echo en ;;
    *) echo zh ;;
  esac
}
LANGUAGE_CHOICE="$(installer_language)"
say() {
  if [ "$LANGUAGE_CHOICE" = en ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

usage() {
  if [ "$LANGUAGE_CHOICE" = en ]; then
    cat <<'HELP'
Install the local oh-my-sage MCP service for the current user.
Uses launchd on macOS or systemd --user on Linux. Listens only on 127.0.0.1.
  bash install-local.sh [-g http://<hub IP>] [-p port] [-t token] [-n service-name] [--native] [--replace]
  bash install-local.sh -u [-n service-name]   # uninstall
Use OH_MY_SAGE_LANG=zh or en to override the system language.
HELP
  else
    cat <<'HELP'
为当前用户安装 oh-my-sage 本机常驻服务，仅监听 127.0.0.1。
macOS 使用 launchd，Linux 使用 systemd --user。
  bash install-local.sh [-g http://<网关 IP>] [-p 端口] [-t 访问密码] [-n 服务名] [--native] [--replace]
  bash install-local.sh -u [-n 服务名]   # 卸载
默认跟随系统语言，也可将 OH_MY_SAGE_LANG 设为 zh 或 en。
HELP
  fi
}

while [ $# -gt 0 ]; do
  case "$1" in
    -g|--gateway) GATEWAY_URL="$2"; shift 2 ;;
    -p|--port) PORT="$2"; shift 2 ;;
    -t|--token) TOKEN="$2"; shift 2 ;;
    -n|--name) NAME="$2"; shift 2 ;;
    -u|--uninstall) UNINSTALL=1; shift ;;
    --replace) REPLACE=1; shift ;;
    --native) NATIVE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) say "未知参数: $1" "Unknown option: $1" >&2; exit 1 ;;
  esac
done

die() { say "$1" "$2" >&2; exit 1; }
[[ "$NAME" =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,79}$ ]] || die '服务名无效' 'Invalid service name'
[[ "$PORT" =~ ^[1-9][0-9]{0,4}$ ]] && [ "$PORT" -le 65535 ] || die '端口范围为 1–65535' 'Port must be 1–65535'
REPO="$(CDPATH= cd "$(dirname "$0")/.." && pwd -P)"
ENTRY="$REPO/dist/mcp/mcp/cli.js"
OS="$(uname -s)"
LABEL="com.oh-my-sage.$NAME"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
UNIT="$HOME/.config/systemd/user/$NAME.service"
case "$OS" in
  Darwin) DEST="$PLIST"; MARK='<key>Label</key><string>'"$LABEL"'</string>' ;;
  Linux) DEST="$UNIT"; MARK='Description=oh-my-sage MCP Server (HTTP, 127.0.0.1)' ;;
  *) die '仅适用于 macOS 或 Linux' 'This installer requires macOS or Linux' ;;
esac
if [ -L "$DEST" ] || { [ -e "$DEST" ] && { [ ! -f "$DEST" ] || ! grep -Fq "$MARK" "$DEST"; }; }; then
  die '同名配置不属于此服务' 'Refusing to modify an unrelated service'
fi

# ==================== 卸载 ====================
if [ "$UNINSTALL" = 1 ]; then
  [ -f "$DEST" ] || exit 0
  if [ "$OS" = Darwin ]; then
    launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
    rm -f "$PLIST"
  else
    systemctl --user disable --now "$NAME.service" 2>/dev/null || true
    rm -f "$UNIT"
    systemctl --user daemon-reload
  fi
  say "已卸载 $NAME" "Uninstalled $NAME"
  exit 0
fi

# ==================== 前置检查 ====================
[ ! -e "$DEST" ] || [ "$REPLACE" = 1 ] || die '已有配置，需要覆盖时显式传 --replace' 'Configuration exists. Use --replace to overwrite it.'
NODE="$(command -v node)" || { say "未找到 node" "Node.js not found" >&2; exit 1; }
LIVE=0
HUB=""
if [ "$NATIVE" = 1 ]; then
  ENTRY="$(cd "$REPO" && "$NODE" --input-type=module -e '
    import {installedNative} from "./scripts/native-artifact.mjs";
    process.stdout.write(installedNative());')"
  [ -x "$ENTRY" ] || die '原生程序不可执行' 'Native program is not executable'
  if [ "${MIJIA_LIVE_GATEWAY:-}" = 1 ]; then
    LIVE=1; HUB="${MIJIA_TRUSTED_HUB_DID:-}"
    [[ -n "$GATEWAY_URL" && "$HUB" =~ ^[0-9]+$ ]] || die '需指定网关地址及中枢 ID' 'Set the hub URL and trusted hub ID'
  else
    say 'Rust 使用离线模式' 'Rust will run offline' >&2
  fi
else
  [ -f "$ENTRY" ] || die '请先执行 npm run build:mcp 或全局安装 npm 包' 'Run npm run build:mcp or install the global package'
  [ -n "$GATEWAY_URL" ] || say "提示：未设置 -g 网关地址，首次调用 mijia_auth 时需要传 gateway_url" "No -g address provided. Pass gateway_url when calling mijia_auth for the first time." >&2
fi

for value in "$NODE" "$ENTRY" "$REPO" "$HOME" "$GATEWAY_URL" "$TOKEN"; do
  [[ ! "$value" =~ [[:cntrl:]] ]] || die '配置不能包含控制字符' 'Control characters are not permitted'
done
[[ "$NODE" = /* && "$HOME" = /* && "$REPO" != *'\' && "$REPO" != *' ' ]] || die '路径无效' 'Invalid path'
xml() { printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
unit_escape() {
  local v="${1//%/%%}"
  v="${v//\\/\\\\}"
  printf '%s' "${v//\"/\\\"}"
}
unit_arg() {
  local arg
  arg="$(unit_escape "$1")"
  printf '"%s"' "${arg//\$/\$\$}"
}
mkdir -p "$(dirname "$DEST")"
TEMP_FILE="$(mktemp "$DEST.XXXXXXXX")"
trap 'rm -f "$TEMP_FILE"' EXIT

# ==================== 注册服务 ====================
if [ "$OS" = Darwin ]; then
  mkdir -p "$HOME/Library/Logs"
  PROGRAM="<string>$(xml "$ENTRY")</string>"
  if [ "$NATIVE" = 0 ]; then PROGRAM="<string>$(xml "$NODE")</string>$PROGRAM"; fi
  cat > "$TEMP_FILE" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>$PROGRAM<string>--http</string></array>
  <key>WorkingDirectory</key><string>$(xml "$REPO")</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>MCP_HTTP_HOST</key><string>127.0.0.1</string>
    <key>MCP_HTTP_PORT</key><string>$PORT</string>
    <key>GATEWAY_URL</key><string>$(xml "$GATEWAY_URL")</string>
    <key>MCP_AUTH_TOKEN</key><string>$(xml "$TOKEN")</string>
    <key>MIJIA_LIVE_GATEWAY</key><string>$LIVE</string>
    <key>MIJIA_TRUSTED_HUB_DID</key><string>$HUB</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardErrorPath</key><string>$(xml "$HOME")/Library/Logs/$NAME.log</string>
</dict>
</plist>
EOF
  mv -f "$TEMP_FILE" "$PLIST"
  launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
  # bootout 是异步的，旧服务尚未完全卸下时 bootstrap 会失败；最多等 10 秒
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1 || break
    sleep 0.5
  done
  launchctl bootstrap "gui/$(id -u)" "$PLIST"
else
  PROGRAM="$(unit_arg "$ENTRY")"
  if [ "$NATIVE" = 0 ]; then PROGRAM="$(unit_arg "$NODE") $PROGRAM"; fi
  cat > "$TEMP_FILE" <<EOF
[Unit]
Description=oh-my-sage MCP Server (HTTP, 127.0.0.1)
After=network-online.target

[Service]
WorkingDirectory=${REPO//%/%%}
ExecStart=$PROGRAM --http
Environment=MCP_HTTP_HOST=127.0.0.1
Environment=MCP_HTTP_PORT=$PORT
Environment="GATEWAY_URL=$(unit_escape "$GATEWAY_URL")"
Environment="MCP_AUTH_TOKEN=$(unit_escape "$TOKEN")"
Environment=MIJIA_LIVE_GATEWAY=$LIVE
Environment=MIJIA_TRUSTED_HUB_DID=$HUB
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
  mv -f "$TEMP_FILE" "$UNIT"
  systemctl --user daemon-reload
  systemctl --user enable "$NAME.service"
  systemctl --user restart "$NAME.service"
  say "提示：如需未登录时也运行，执行 loginctl enable-linger $USER" "To run the service while signed out, use loginctl enable-linger $USER"
fi

# ==================== 健康检查 ====================
URL="http://127.0.0.1:$PORT"
OK=0
for _ in $(seq 1 20); do
  if curl -fsS --max-time 2 "$URL/healthz" >/dev/null 2>&1; then OK=1; break; fi
  sleep 0.5
done
[ "${OK:-0}" = 1 ] || { say "服务未在 $URL/healthz 响应，请查看日志" "The service did not respond at $URL/healthz. Check the logs." >&2; exit 1; }
say "已启动：$URL/mcp" "Started $URL/mcp"

# ==================== 客户端配置 ====================
HEADERS=""
if [ -n "$TOKEN" ]; then
  AUTH="$(printf '%s' "$TOKEN" | "$NODE" -e 'process.stdout.write(JSON.stringify("Bearer "+require("fs").readFileSync(0,"utf8")))')"
  HEADERS=",
      \"headers\": { \"Authorization\": $AUTH }"
fi
cat <<EOF

$(say '客户端配置（Streamable HTTP，通用 mcpServers 写法）：' 'Client configuration (Streamable HTTP, mcpServers format)')
{
  "mcpServers": {
    "oh-my-sage": {
      "url": "$URL/mcp"$HEADERS
    }
  }
}

$(say '示例：OpenCode（opencode.json，使用自己的 mcp 键）：' 'OpenCode example (opencode.json, mcp key)')
{
  "mcp": {
    "oh-my-sage": {
      "type": "remote",
      "url": "$URL/mcp",
      "oauth": false$HEADERS
    }
  }
}
EOF
