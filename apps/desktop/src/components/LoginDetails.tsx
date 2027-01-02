import { useRef, useState } from 'react'
import { Copy } from 'lucide-react'
import { native } from '@/lib/native'
import type { Service, Text } from '@/lib/model'
import { Button } from './ui/button'

export function hubProblem(s: Service, t: Text) {
  const d = s.loginDiagnostic
  if (d?.stage === 'persist' || d?.code === 'account-file-unavailable')
    return t(
      '无法保存米家授权。请检查服务的数据目录能否写入。',
      'Could not save authorization. Check write access to the service data folder.',
    )
  if (d?.code === 'identity-mismatch')
    return t(
      '中枢身份与所选设备不一致。请重新登录，选择能打开极客版的主中枢。',
      'The hub identity did not match. Sign in again and select the primary Geek Mode hub.',
    )
  if (d?.stage === 'grant')
    return d.code === 'authorization-unavailable'
      ? t('小米账号授权未通过，请重新登录米家。', 'Xiaomi authorization failed. Sign in again.')
      : t(
          '还没从小米取得中枢登录码，请检查服务的网络连接。',
          'Could not get a hub code from Xiaomi. Check the service’s internet connection.',
        )
  if (d?.stage === 'verify' || s.connected)
    return t(
      '中枢已连接，但没有通过响应检查。请稍后重新检查。',
      'Connected to the hub, but it did not respond to verification. Check again shortly.',
    )
  if (d?.code === 'code-rejected' || d?.code === 'gateway-rejected')
    return t(
      '中枢没有接受登录请求。请确认主中枢已开启极客版。',
      'The hub rejected sign-in. Check that Geek Mode is enabled on the primary hub.',
    )
  if (d?.stage === 'connect' && s.mode === 'local' && /Macintosh/.test(navigator.userAgent))
    return t(
      '请确认 Mac 和主中枢在同一局域网，并在「系统设置 → 隐私与安全性 → 本地网络」中允许 Oh My Sage 访问。',
      'Check that your Mac and primary hub share a network. Allow Oh My Sage in System Settings → Privacy & Security → Local Network.',
    )
  return t(
    '还没连上中枢。请确认服务与主中枢在同一局域网，并检查极客版是否已开启。',
    'Check that the service and primary hub share a network and Geek Mode is on.',
  )
}

export function LoginDetails({ t }: { t: Text }) {
  const record = useRef<HTMLPreElement>(null)
  const [log, show] = useState('')
  const [copied, setCopied] = useState(false)
  return (
    <details
      className="my-3 min-w-0 text-sm"
      onToggle={(e) => {
        if (e.currentTarget.open) {
          show('')
          setCopied(false)
          void native
            .loginDiagnostics()
            .then(show)
            .catch(() => show(t('暂时无法读取诊断信息。', 'Diagnostics unavailable.')))
        }
      }}
    >
      <summary className="cursor-pointer">{t('查看诊断', 'View diagnostics')}</summary>
      {log && (
        <>
          <pre
            ref={record}
            className="my-2 max-h-40 select-text overflow-auto whitespace-pre-wrap break-all rounded-lg bg-[var(--rail)] p-3 text-xs"
          >
            {log}
          </pre>
          <Button
            size="sm"
            variant="outline"
            onClick={async () => {
              try {
                await navigator.clipboard.writeText(log)
                setCopied(true)
              } catch {
                const pre = record.current
                if (pre) window.getSelection()?.selectAllChildren(pre)
              }
            }}
          >
            <Copy />
            {copied ? t('已复制', 'Copied') : t('复制诊断信息', 'Copy diagnostics')}
          </Button>
        </>
      )}
    </details>
  )
}
