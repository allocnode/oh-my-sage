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
  默认由 node --env-file 读取。安装脚本需要 Node.js 20.6+。

.PARAMETER Native
  加 -Native 后直接运行 npm 包内通过校验的 Rust 程序，默认离线。
  要连接真实中枢，请在安装前设置 MIJIA_LIVE_GATEWAY=1 和 MIJIA_TRUSTED_HUB_DID（中枢数字 ID），并提供 -GatewayUrl。

.PARAMETER Replace
  加 -Replace 后覆盖本服务的已有任务和配置。请重新提供所有需要保留的参数，包括 -Native。

.EXAMPLE
  npm install -g oh-my-sage-mcp
  powershell -ExecutionPolicy Bypass -File "$(npm root -g)/oh-my-sage-mcp/deploy/install-local.ps1" -GatewayUrl "http://<网关 IP>"
.EXAMPLE
  npm run build:mcp
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -GatewayUrl "http://<网关 IP>"
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -Replace -GatewayUrl "http://<网关 IP>" -Port 3791 -Token "<访问密码>"
  powershell -ExecutionPolicy Bypass -File deploy/install-local.ps1 -Uninstall
#>
[CmdletBinding()]
param(
  [string]$GatewayUrl = $env:GATEWAY_URL,
  [string]$Token = '',
  [ValidateRange(1, 65535)][int]$Port = 3790,
  [string]$TaskName = 'oh-my-sage-mcp',
  [switch]$Native,
  [switch]$Replace,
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
  .\install-local.ps1 [-GatewayUrl http://<hub IP>] [-Port 3790] [-Token <token>] [-TaskName <name>] [-Native] [-Replace]
  .\install-local.ps1 -Uninstall [-TaskName <name>]
Use OH_MY_SAGE_LANG=zh or en to override the system language.
"@
  } else {
    Write-Host @"
为当前用户安装 oh-my-sage 本机常驻服务。
需要 Node.js 20.6 或更高版本，服务仅监听 127.0.0.1。
  .\install-local.ps1 [-GatewayUrl http://<网关 IP>] [-Port 3790] [-Token <访问密码>] [-TaskName <任务名>] [-Native] [-Replace]
  .\install-local.ps1 -Uninstall [-TaskName <任务名>]
默认跟随系统语言，也可将 OH_MY_SAGE_LANG 设为 zh 或 en。
"@
  }
  return
}

if ($TaskName -cnotmatch '\A[A-Za-z0-9][A-Za-z0-9_.-]{0,79}\z' -or $TaskName -match '^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\.|$)') {
  throw (Get-SageInstallerText '任务名无效' 'Invalid task name')
}
if ($Token -match '\p{Cc}' -or $GatewayUrl -match '\p{Cc}') {
  throw (Get-SageInstallerText '配置不能包含控制字符' 'Control characters are not permitted')
}
$envFile = Join-Path $env:LOCALAPPDATA "oh-my-sage\$TaskName.env"
$description = 'oh-my-sage MCP Server (HTTP, 127.0.0.1)'
$task = Get-ScheduledTask -TaskPath '\' -TaskName $TaskName -ErrorAction SilentlyContinue
$config = Get-Item -LiteralPath $envFile -Force -ErrorAction SilentlyContinue
if (($task -and ($task.Description -ne $description -or $task.Actions.Count -ne 1 -or
    -not ([string]$task.Actions[0].Arguments).Contains("`"$envFile`""))) -or
    ($config -and ($config.PSIsContainer -or ($config.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    (Get-Content -LiteralPath $envFile -TotalCount 1) -ne 'MCP_HTTP_HOST=127.0.0.1'))) {
  throw (Get-SageInstallerText '拒绝修改其他任务或配置' 'Refusing to modify an unrelated task or configuration')
}

# 停止计划任务并结束 node 进程（停止任务不会结束 conhost 启动的子进程，按配置文件路径识别）
function Stop-Server {
  if (-not $task) { return }
  Stop-ScheduledTask -TaskPath '\' -TaskName $TaskName
  Get-CimInstance Win32_Process -Filter "Name='node.exe' OR Name='mijia-geek-mcp.exe'" |
    Where-Object { $_.CommandLine -and ($_.CommandLine.Contains("--env-file=`"$envFile`"") -or $_.CommandLine.Contains("--env-file `"$envFile`"")) } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

# ==================== 卸载 ====================
if ($Uninstall) {
  Stop-Server
  if ($task) {
    Unregister-ScheduledTask -TaskPath '\' -TaskName $TaskName -Confirm:$false
    Write-Host (Get-SageInstallerText "已删除计划任务 $TaskName" "Removed scheduled task $TaskName")
  } else {
    Write-Host (Get-SageInstallerText "未找到计划任务 $TaskName" "Scheduled task $TaskName not found")
  }
  if ($task -and $config) { Remove-Item -LiteralPath $envFile }
  return
}

# ==================== 前置检查 ====================
$repo = Split-Path -Parent $PSScriptRoot
if (($task -or $config) -and -not $Replace) {
  throw (Get-SageInstallerText '已有配置，需要覆盖时显式传 -Replace' 'Configuration exists. Use -Replace to overwrite it.')
}
$entry = Join-Path $repo 'dist\mcp\mcp\cli.js'
$node = (Get-Command node -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$nodeVersion = [version]((& $node -v).TrimStart('v'))
if ($nodeVersion -lt [version]'20.6.0') { throw (Get-SageInstallerText "需要 Node.js 20.6 或更高版本（当前 $nodeVersion）" "Node.js 20.6 or later is required. Found $nodeVersion.") }
if ($Native) {
  Push-Location -LiteralPath $repo
  try {
    $entry = 'import {installedNative} from "./scripts/native-artifact.mjs"; process.stdout.write(installedNative());' | & $node --input-type=module -
    if ($LASTEXITCODE -ne 0 -or -not $entry -or -not (Test-Path -LiteralPath $entry -PathType Leaf)) {
      throw (Get-SageInstallerText '未找到有效的同版本原生程序' 'No valid matching native binary')
    }
  } finally { Pop-Location }
  $command = "`"$entry`" --env-file `"$envFile`" --http"
} else {
  if (-not (Test-Path -LiteralPath $entry -PathType Leaf)) { throw (Get-SageInstallerText '请先执行 npm run build:mcp 或全局安装 npm 包' 'Run npm run build:mcp or install the global package') }
  if (-not $GatewayUrl) { Write-Warning (Get-SageInstallerText '未设置 -GatewayUrl：首次调用 mijia_auth 时需要传 gateway_url' "No -GatewayUrl provided. Pass gateway_url when calling mijia_auth for the first time.") }
  $command = "`"$node`" --env-file=`"$envFile`" `"$entry`" --http"
}

# ==================== 写入配置 ====================
$lines = @('MCP_HTTP_HOST=127.0.0.1', "MCP_HTTP_PORT=$Port")
function Format-SageSetting([string]$value) {
  if ($Native) { return $value }
  # Node 的 .env 解析器会把未引用的 # 当成注释。
  if (-not $value.Contains("'")) { return "'$value'" }
  if (-not $value.Contains('"') -and -not $value.Contains('\n')) { return "`"$value`"" }
  throw (Get-SageInstallerText '值无法安全写入 Node 配置' 'Value cannot be safely represented in a Node env file')
}
if ($GatewayUrl) { $lines += "GATEWAY_URL=$(Format-SageSetting $GatewayUrl)" }
if ($Token) { $lines += "MCP_AUTH_TOKEN=$(Format-SageSetting $Token)" }
if ($Native -and $env:MIJIA_LIVE_GATEWAY -eq '1') {
  if (-not $GatewayUrl -or $env:MIJIA_TRUSTED_HUB_DID -notmatch '\A[0-9]+\z') {
    throw (Get-SageInstallerText '需指定网关地址及中枢 ID' 'Set the hub URL and trusted hub ID')
  }
  $lines += @('MIJIA_LIVE_GATEWAY=1', "MIJIA_TRUSTED_HUB_DID=$env:MIJIA_TRUSTED_HUB_DID")
} elseif ($Native) { Write-Warning (Get-SageInstallerText 'Rust 使用离线模式' 'Rust will run offline') }
New-Item -ItemType Directory -Force -Path (Split-Path $envFile) | Out-Null
# 必须无 BOM，否则第一行变量名会带上 U+FEFF
$tmp = "$envFile.$([guid]::NewGuid()).tmp"
try {
  [IO.File]::WriteAllText($tmp, ($lines -join "`n") + "`n", [Text.UTF8Encoding]::new($false))
  if ($config) { [IO.File]::Replace($tmp, $envFile, [NullString]::Value) } else { [IO.File]::Move($tmp, $envFile) }
} finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp } }

# ==================== 注册计划任务 ====================
# conhost --headless：后台运行，不弹出控制台窗口，无需管理员权限。
# 每分钟重复触发 + IgnoreNew 充当看门狗：进程在运行时忽略，退出后一分钟内重新拉起。
$conhost = Join-Path $env:SystemRoot 'System32\conhost.exe'
$action = New-ScheduledTaskAction -Execute $conhost -WorkingDirectory $repo `
  -Argument "--headless $command"
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$triggers = @(
  New-ScheduledTaskTrigger -AtLogOn -User $user
  New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
)
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
  -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable

Stop-Server
Register-ScheduledTask -TaskPath '\' -TaskName $TaskName -Action $action -Trigger $triggers -Principal $principal `
  -Settings $settings -Description $description -Force:([bool]$task) | Out-Null
Start-ScheduledTask -TaskPath '\' -TaskName $TaskName

# ==================== 健康检查 ====================
$url = "http://127.0.0.1:$Port"
$ok = $false
foreach ($i in 1..20) {
  Start-Sleep -Milliseconds 500
  try { Invoke-RestMethod "$url/healthz" -TimeoutSec 2 | Out-Null; $ok = $true; break } catch { }
}
if (-not $ok) { throw (Get-SageInstallerText "服务未在 $url/healthz 响应。可手动运行排查：$command" "The service did not respond at $url/healthz. To diagnose, run $command") }
Write-Host (Get-SageInstallerText "已启动：$url/mcp（计划任务 $TaskName，登录时自动运行）" "Started $url/mcp. Scheduled task $TaskName runs at sign-in.")

# ==================== 客户端配置 ====================
$headers = if ($Token) { ",`n      `"headers`": " + (@{ Authorization = "Bearer $Token" } | ConvertTo-Json -Compress) } else { '' }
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
