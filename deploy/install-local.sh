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
  bash install-local.sh [-g http://<hub IP>] [-p port] [-t token] [-n service-name]
  bash install-local.sh -u [-n service-name]   # uninstall
Use OH_MY_SAGE_LANG=zh or en to override the system language.
HELP
  else
    cat <<'HELP'
为当前用户安装 oh-my-sage 本机常驻服务，仅监听 127.0.0.1。
macOS 使用 launchd，Linux 使用 systemd --user。
  bash install-local.sh [-g http://<网关 IP>] [-p 端口] [-t 访问密码] [-n 服务名]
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
    -h|--help) usage; exit 0 ;;
    *) say "未知参数: $1" "Unknown option: $1" >&2; exit 1 ;;
  esac
done

REPO="$(cd "$(dirname "$0")/.." && pwd)"
ENTRY="$REPO/dist/mcp/mcp/cli.js"
OS="$(uname -s)"
LABEL="com.oh-my-sage.$NAME"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
UNIT="$HOME/.config/systemd/user/$NAME.service"

# ==================== 卸载 ====================
if [ "$UNINSTALL" = 1 ]; then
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
[ -f "$ENTRY" ] || { say "未找到 $ENTRY。从仓库安装时请先执行 npm run build:mcp；也可以 npm install -g oh-my-sage-mcp 后运行包里的这个脚本" "Cannot find $ENTRY. Run npm run build:mcp at the repository root or install oh-my-sage-mcp globally with npm and run its bundled installer." >&2; exit 1; }
NODE="$(command -v node)" || { say "未找到 node" "Node.js not found" >&2; exit 1; }
[ -n "$GATEWAY_URL" ] || say "提示：未设置 -g 网关地址，首次调用 mijia_auth 时需要传 gateway_url" "No -g address provided. Pass gateway_url when calling mijia_auth for the first time." >&2

# ==================== 注册服务 ====================
if [ "$OS" = Darwin ]; then
  mkdir -p "$(dirname "$PLIST")" "$HOME/Library/Logs"
  cat > "$PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array><string>$NODE</string><string>$ENTRY</string><string>--http</string></array>
  <key>WorkingDirectory</key><string>$REPO</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>MCP_HTTP_HOST</key><string>127.0.0.1</string>
    <key>MCP_HTTP_PORT</key><string>$PORT</string>
    <key>GATEWAY_URL</key><string>$GATEWAY_URL</string>
    <key>MCP_AUTH_TOKEN</key><string>$TOKEN</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardErrorPath</key><string>$HOME/Library/Logs/$NAME.log</string>
</dict>
</plist>
EOF
  chmod 600 "$PLIST"
  launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
  # bootout 是异步的，旧服务尚未完全卸下时 bootstrap 会失败；最多等 10 秒
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1 || break
    sleep 0.5
  done
  launchctl bootstrap "gui/$(id -u)" "$PLIST"
else
  mkdir -p "$(dirname "$UNIT")"
  cat > "$UNIT" <<EOF
[Unit]
Description=oh-my-sage MCP Server (HTTP, 127.0.0.1)
After=network-online.target

[Service]
WorkingDirectory=$REPO
ExecStart="$NODE" "$ENTRY" --http
Environment=MCP_HTTP_HOST=127.0.0.1
Environment=MCP_HTTP_PORT=$PORT
Environment="GATEWAY_URL=$GATEWAY_URL"
Environment="MCP_AUTH_TOKEN=$TOKEN"
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
  chmod 600 "$UNIT"
  systemctl --user daemon-reload
  systemctl --user enable "$NAME.service"
  systemctl --user restart "$NAME.service"
  say "提示：如需未登录时也运行，执行 loginctl enable-linger $USER" "To run the service while signed out, use loginctl enable-linger $USER"
fi

# ==================== 健康检查 ====================
URL="http://127.0.0.1:$PORT"
for _ in $(seq 1 20); do
  if curl -fsS "$URL/healthz" >/dev/null 2>&1; then OK=1; break; fi
  sleep 0.5
done
[ "${OK:-0}" = 1 ] || { say "服务未在 $URL/healthz 响应，请查看日志" "The service did not respond at $URL/healthz. Check the logs." >&2; exit 1; }
say "已启动：$URL/mcp" "Started $URL/mcp"

# ==================== 客户端配置 ====================
HEADERS=""
[ -n "$TOKEN" ] && HEADERS=",
      \"headers\": { \"Authorization\": \"Bearer $TOKEN\" }"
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
