<#
.SYNOPSIS
  Install or remove the local MCP service. Run with -Help for localized usage.
  将 oh-my-sage MCP Server 安装为本机常驻服务（Windows，HTTP 模式，仅监听 127.0.0.1）。

.DESCRIPTION
  注册一个当前用户登录时启动的计划任务，后台无窗口运行（无需管理员权限）：
    node <安装目录>/dist/mcp/mcp/cli.js --http
  安装目录是 npm 全局安装的 oh-my-sage-mcp 包，或者自己构建的仓库目录。
  进程退出后一分钟内自动重新拉起。网关登录一次后，客户端重启无需重新输入登录码。
  配置（GATEWAY_URL、MCP_AUTH_TOKEN 等）写入 %LOCALAPPDATA%\oh-my-sage\<TaskName>.env，
  由 node --env-file 读取（需要 Node.js 20.6+）。

.EXAMPLE
  npm install -g oh-my-sage-mcp
  powershell -ExecutionPolicy Bypass -File "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.ps1" -GatewayUrl "http://<网关 IP>"
.EXAMPLE
  npm run build:mcp
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -GatewayUrl "http://<网关 IP>"
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -GatewayUrl "http://<网关 IP>" -Port 3791 -Token "<访问密码>"
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -Uninstall
#>
[CmdletBinding()]
param(
  [string]$GatewayUrl = $env:GATEWAY_URL,
  [string]$Token = '',
  [ValidateRange(1, 65535)][int]$Port = 3790,
  [string]$TaskName = 'oh-my-sage-mcp',
  [switch]$Uninstall,
  [switch]$Help
)

$ErrorActionPreference = 'Stop'
# Keep the Windows PowerShell 5.1 entry point self-contained, including -Help.
function Get-SageInstallerLanguage {
  $language = ([string]$env:OH_MY_SAGE_LANG).Trim() -split '[-_.@]'
  if ($language[0] -in 'zh','en') { return $language[0] }
  $preferred = ([string]$env:LANGUAGE -split ':')[0]
  foreach ($value in @($env:LC_ALL, $env:LC_MESSAGES, $preferred, $env:LANG, [Globalization.CultureInfo]::CurrentUICulture.Name)) {
    if (-not $value) { continue }
    $code = ($value.Trim() -split '[-_.@]')[0]
    if ($code -eq 'zh' -or $code -notmatch '^[a-z]{2,3}$') { return 'zh' }
    return 'en'
  }
  return 'zh'
}

$language = Get-SageInstallerLanguage
function Get-SageInstallerText([string]$Chinese, [string]$English) {
  if ($language -eq 'en') { return $English }
  return $Chinese
}

if ($Help) {
  if ($language -eq 'en') {
    Write-Host @"
Install the local oh-my-sage MCP service for the current user.
Node.js 20.6 or later is required. The service listens only on 127.0.0.1.
  .\install-local.ps1 [-GatewayUrl http://<hub IP>] [-Port 3790] [-Token <token>] [-TaskName <name>]
  .\install-local.ps1 -Uninstall [-TaskName <name>]
Use OH_MY_SAGE_LANG=zh or en to override the system language.
"@
  } else {
    Write-Host @"
为当前用户安装 oh-my-sage 本机常驻服务。
需要 Node.js 20.6 或更高版本，服务仅监听 127.0.0.1。
  .\install-local.ps1 [-GatewayUrl http://<网关 IP>] [-Port 3790] [-Token <访问密码>] [-TaskName <任务名>]
  .\install-local.ps1 -Uninstall [-TaskName <任务名>]
默认跟随系统语言，也可将 OH_MY_SAGE_LANG 设为 zh 或 en。
"@
  }
  return
}

$envFile = Join-Path $env:LOCALAPPDATA "oh-my-sage\$TaskName.env"

# 停止计划任务并结束 node 进程（停止任务不会结束 conhost 启动的子进程，按配置文件路径识别）
function Stop-Server {
  if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) { Stop-ScheduledTask -TaskName $TaskName }
  Get-CimInstance Win32_Process -Filter "Name='node.exe'" |
    Where-Object { $_.CommandLine -and $_.CommandLine.Contains($envFile) } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

# ==================== 卸载 ====================
if ($Uninstall) {
  Stop-Server
  if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Host (Get-SageInstallerText "已删除计划任务 $TaskName" "Removed scheduled task $TaskName")
  } else {
    Write-Host (Get-SageInstallerText "未找到计划任务 $TaskName" "Scheduled task $TaskName not found")
  }
  Remove-Item -LiteralPath $envFile -ErrorAction SilentlyContinue
  return
}

# ==================== 前置检查 ====================
$repo = Split-Path -Parent $PSScriptRoot
$entry = Join-Path $repo 'dist\mcp\mcp\cli.js'
if (-not (Test-Path -LiteralPath $entry)) { throw (Get-SageInstallerText "未找到 $entry。从仓库安装时请先在仓库根目录执行 npm run build:mcp；也可以 npm install -g oh-my-sage-mcp 后运行包里的这个脚本" "Cannot find $entry. Run npm run build:mcp at the repository root or install oh-my-sage-mcp globally with npm and run its bundled installer.") }
$node = (Get-Command node -ErrorAction Stop).Source
$nodeVersion = [version]((& $node -v).TrimStart('v'))
if ($nodeVersion -lt [version]'20.6.0') { throw (Get-SageInstallerText "需要 Node.js 20.6 或更高版本（当前 $nodeVersion）" "Node.js 20.6 or later is required. Found $nodeVersion.") }
if (-not $GatewayUrl) { Write-Warning (Get-SageInstallerText '未设置 -GatewayUrl：首次调用 mijia_auth 时需要传 gateway_url' "No -GatewayUrl provided. Pass gateway_url when calling mijia_auth for the first time.") }

# ==================== 写入配置 ====================
$lines = @('MCP_HTTP_HOST=127.0.0.1', "MCP_HTTP_PORT=$Port")
if ($GatewayUrl) { $lines += "GATEWAY_URL=$GatewayUrl" }
if ($Token) { $lines += "MCP_AUTH_TOKEN=$Token" }
New-Item -ItemType Directory -Force -Path (Split-Path $envFile) | Out-Null
# 必须无 BOM，否则第一行变量名会带上 U+FEFF
[IO.File]::WriteAllText($envFile, ($lines -join "`n") + "`n", [Text.UTF8Encoding]::new($false))

# ==================== 注册计划任务 ====================
# conhost --headless：后台运行，不弹出控制台窗口，无需管理员权限。
# 每分钟重复触发 + IgnoreNew 充当看门狗：进程在运行时忽略，退出后一分钟内重新拉起。
$conhost = Join-Path $env:SystemRoot 'System32\conhost.exe'
$action = New-ScheduledTaskAction -Execute $conhost -WorkingDirectory $repo `
  -Argument "--headless `"$node`" --env-file=`"$envFile`" `"$entry`" --http"
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$triggers = @(
  New-ScheduledTaskTrigger -AtLogOn -User $user
  New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
)
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
  -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable

Stop-Server
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $triggers -Principal $principal `
  -Settings $settings -Description 'oh-my-sage MCP Server (HTTP, 127.0.0.1)' -Force | Out-Null
Start-ScheduledTask -TaskName $TaskName

# ==================== 健康检查 ====================
$url = "http://127.0.0.1:$Port"
$ok = $false
foreach ($i in 1..20) {
  Start-Sleep -Milliseconds 500
  try { Invoke-RestMethod "$url/healthz" -TimeoutSec 2 | Out-Null; $ok = $true; break } catch { }
}
if (-not $ok) { throw (Get-SageInstallerText "服务未在 $url/healthz 响应。可手动运行排查：node --env-file=`"$envFile`" `"$entry`" --http" "The service did not respond at $url/healthz. To diagnose, run node --env-file=`"$envFile`" `"$entry`" --http") }
Write-Host (Get-SageInstallerText "已启动：$url/mcp（计划任务 $TaskName，登录时自动运行）" "Started $url/mcp. Scheduled task $TaskName runs at sign-in.")

# ==================== 客户端配置 ====================
$headers = if ($Token) { ",`n      `"headers`": { `"Authorization`": `"Bearer $Token`" }" } else { '' }
Write-Host @"

$(Get-SageInstallerText '客户端配置（Streamable HTTP，通用 mcpServers 写法）：' 'Client configuration (Streamable HTTP, mcpServers format)')
{
  "mcpServers": {
    "oh-my-sage": {
      "url": "$url/mcp"$headers
    }
  }
}

$(Get-SageInstallerText '示例：OpenCode（opencode.json，使用自己的 mcp 键）：' 'OpenCode example (opencode.json, mcp key)')
{
  "mcp": {
    "oh-my-sage": {
      "type": "remote",
      "url": "$url/mcp",
      "oauth": false$headers
    }
  }
}
"@
