import { useEffect, useId, useState } from 'react'
import { Copy, Eye, EyeOff } from 'lucide-react'
import { toast } from 'sonner'
import { native } from '@/lib/native'
import type { Plan, Service, Text } from '@/lib/model'
import { Button } from './ui/button'
import { Input } from './ui/input'
import { Switch } from './ui/switch'

function serviceAddress(raw: string): string {
  const value = raw.trim()
  if (value.includes('://')) return value
  // Only the bare host shorthand implies Sage's port. A full URL may use a reverse proxy.
  const suffix = value.indexOf('/')
  const host = suffix < 0 ? value : value.slice(0, suffix)
  const port = host.includes(':') && !host.endsWith(']') ? '' : ':3790'
  return 'http://' + host + port + value.slice(host.length)
}

function isLoopback(address: string) {
  return /^https?:\/\/(?:localhost|127(?:\.\d{1,3}){3}|\[::1\])(?::\d+)?(?:\/|$)/i.test(address)
}

interface SecretProps {
  label: string
  value: string
  change: (value: string) => void
  t: Text
  required?: boolean
}
function Secret({ label, value, change, t, required = true }: SecretProps) {
  const [visible, reveal] = useState(false)
  const id = useId()
  return (
    <div>
      <label htmlFor={id}>{label}</label>
      <div className="secret-entry">
        <Input
          id={id}
          type={visible ? 'text' : 'password'}
          autoComplete="off"
          spellCheck={false}
          autoCapitalize="none"
          required={required}
          value={value}
          onChange={(e) => change(e.target.value)}
        />
        <Button
          variant="ghost"
          size="icon-sm"
          type="button"
          aria-label={
            visible
              ? t('隐藏' + label, 'Hide ' + label.toLowerCase())
              : t('显示' + label, 'Show ' + label.toLowerCase())
          }
          onClick={() => reveal(!visible)}
        >
          {visible ? <EyeOff /> : <Eye />}
        </Button>
      </div>
    </div>
  )
}

interface Props {
  t: Text
  initialAddress: string
  plan?: Plan
  error: string
  busy: boolean
  work: (f: () => Promise<void>) => void
  clearError: () => void
  connected: (s: Service, save: boolean) => Promise<void>
  back: () => void
}

export function ServiceAccess({
  t,
  initialAddress,
  plan,
  error,
  busy,
  work,
  clearError,
  connected,
  back,
}: Props) {
  const [endpoint, address] = useState(initialAddress)
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [pairing, setPairing] = useState(false)
  const [code, setCode] = useState('')
  const [persist, remember] = useState(true)
  const [canReconnect, allowReconnect] = useState(false)
  const loopback = isLoopback(serviceAddress(endpoint))

  async function submit(reconnect = false) {
    if (plan) {
      const length = Array.from(password).length
      if (password.trim() !== password || length < 8 || length > 128) throw Error('password_format')
      if (password !== confirm) throw Error('password_mismatch')
      // Initial pairing and password creation are one operation. A lost reply
      // may mean the invitation is spent, so offer a separate password login.
      let s: Service
      try {
        s = reconnect
          ? await native.connect(plan.endpoint, password)
          : await native.pair(plan.endpoint, plan.pairCode, password)
      } catch (e) {
        allowReconnect(true)
        throw e
      }
      await connected({ ...s, platform: plan.platform }, persist)
    } else {
      const url = serviceAddress(endpoint)
      try {
        const s = pairing ? await native.pair(url, code.trim()) : await native.connect(url, password)
        await connected(s, persist)
      } catch (e) {
        if (pairing && (e instanceof Error ? e.message : e) === 'setup_unsupported')
          throw Error('pairing_unsupported')
        throw e
      }
    }
  }
  return (
    <form
      className="wizard-form"
      onChange={clearError}
      onSubmit={(event) => {
        event.preventDefault()
        work(() => submit())
      }}
    >
      <h1>
        {plan
          ? t('设置访问密码', 'Set an access password')
          : t('连接已有的 Oh My Sage', 'Connect to Oh My Sage')}
      </h1>
      <p className="lead">
        {plan
          ? t(
              '以后从其他电脑连接这个服务时，使用此密码。请输入 8 到 128 个字符，首尾不能有空格。',
              'Use this password to connect from other computers. Enter 8 to 128 characters without leading or trailing spaces.',
            )
          : pairing
            ? t(
                '在已连接的电脑上点「服务与 Agent」→「配对新电脑」。如果服务不支持配对码，请改用访问密码。',
                'Choose Services & agents → Pair another computer on a connected computer. If codes are unavailable, use your access password.',
              )
            : t(
                '输入服务地址和访问密码。只填 IP 时，默认使用端口 3790。',
                'Enter the service address and access password. An IP alone uses port 3790.',
              )}
      </p>
      <fieldset className="stack" disabled={busy}>
        {plan ? (
          <p className="service-endpoint">{plan.endpoint}</p>
        ) : (
          <label>
            {t('电脑或 NAS 的地址', 'Computer or NAS address')}
            <Input
              required
              autoComplete="off"
              spellCheck={false}
              placeholder={t('IP 或完整地址', 'IP or full URL')}
              value={endpoint}
              onChange={(e) => address(e.target.value)}
            />
          </label>
        )}
        {pairing ? (
          <Secret key="code" t={t} label={t('一次性配对码', 'One-time code')} value={code} change={setCode} />
        ) : (
          <Secret
            key="password"
            t={t}
            label={t('访问密码', 'Access password')}
            value={password}
            change={setPassword}
            required={!!plan || !loopback}
          />
        )}
        {plan && (
          <Secret
            t={t}
            label={t('确认访问密码', 'Confirm access password')}
            value={confirm}
            change={setConfirm}
          />
        )}
        {loopback && !plan && !pairing && (
          <p className="subtle">
            {t('本机服务未设置密码时可以留空。', 'Leave blank if this local service has no password.')}
          </p>
        )}
        <label className="toggle">
          <span>
            {pairing ? t('记住连接', 'Remember connection') : t('记住密码', 'Remember password')}
            <small>
              {t(
                '连接凭据仅保存在这台电脑的系统凭据库中。',
                'Save credentials in this computer’s system credential store.',
              )}
            </small>
          </span>
          <Switch
            aria-label={pairing ? t('记住连接', 'Remember connection') : t('记住密码', 'Remember password')}
            checked={persist}
            onCheckedChange={remember}
          />
        </label>
        {!plan &&
          (pairing ? (
            <button
              type="button"
              className="text-link"
              onClick={() => {
                clearError()
                setPairing(false)
              }}
            >
              {t('改用访问密码', 'Use access password')}
            </button>
          ) : (
            <details className="access-options">
              <summary>{t('高级选项', 'Advanced options')}</summary>
              <p className="subtle">
                {t(
                  '旧版服务的访问令牌可以直接填入访问密码栏。',
                  'For older services, paste the access token in the password field.',
                )}
              </p>
              <button
                type="button"
                className="text-link"
                onClick={() => {
                  clearError()
                  setPairing(true)
                }}
              >
                {t('使用一次性配对码', 'Use a one-time code')}
              </button>
            </details>
          ))}
        {error && (
          <div role="alert" className="warning">
            {error}
          </div>
        )}
        {canReconnect && (
          <button className="text-link" type="button" onClick={() => work(() => submit(true))}>
            {t('如果已设置成功，用此密码重新连接', 'If setup succeeded, reconnect with this password')}
          </button>
        )}
        <div className="wizard-buttons">
          <Button type="button" variant="ghost" onClick={back}>
            {t('返回', 'Back')}
          </Button>
          <Button>
            {busy
              ? t('正在处理…', 'Working…')
              : plan
                ? t('设置密码并继续', 'Set password and continue')
                : t('连接', 'Connect')}
          </Button>
        </div>
      </fieldset>
    </form>
  )
}

type Pairing =
  | { state: 'closed' | 'pending' | 'expired' }
  | { state: 'failed'; reason: string }
  | { state: 'ready'; code: string; seconds: number }

function invitationMessage(reason: string, t: Text) {
  switch (reason) {
    case 'setup_unsupported':
      return t('这个服务不支持配对码，请用访问密码。', 'This service does not support pairing codes.')
    case 'invite_disabled':
      return t('这个服务未开启配对。', 'Pairing is turned off on this service.')
    case 'invite_unauthorized':
      return t('这台电脑没有生成配对码的权限。', 'This computer cannot issue pairing codes.')
    case 'invite_busy':
      return t('服务正忙，稍后可以重试。', 'The service is busy. Try again shortly.')
    default:
      return t('暂时无法获取配对码，请稍后重试。', 'Could not get a code. Try again later.')
  }
}

export function PairComputer({ endpoint, t }: { endpoint: string; t: Text }) {
  const [pair, setPair] = useState<Pairing>({ state: 'closed' })
  useEffect(() => {
    if (pair.state !== 'ready') return
    const timer = setTimeout(() => setPair({ state: 'expired' }), pair.seconds * 1000)
    return () => clearTimeout(timer)
  }, [pair])

  if (isLoopback(endpoint)) {
    return (
      <div className="subtle">
        {t(
          '这个地址只能在本机使用。其他电脑需要用服务的局域网地址连接。',
          'This address only works on this computer. Other computers need the service’s LAN address.',
        )}
      </div>
    )
  }
  // Only shorten a URL when the manual form would reconstruct the same endpoint.
  const short = endpoint.replace(/^http:\/\//, '').replace(/\/mcp$/, '')
  const address = serviceAddress(short) + '/mcp' === endpoint ? short : endpoint
  async function invite() {
    setPair({ state: 'pending' })
    try {
      const { code, expiresIn } = await native.login('invite')
      if (!code || !expiresIn) throw Error('invalid_response')
      setPair({ state: 'ready', code, seconds: expiresIn })
    } catch (e) {
      setPair({ state: 'failed', reason: String(e instanceof Error ? e.message : e) })
    }
  }
  async function copyAddress() {
    try {
      await navigator.clipboard.writeText(address)
      toast.success(t('已复制地址', 'Address copied'))
    } catch {
      toast.error(t('请选中地址手动复制。', 'Select and copy the address manually.'))
    }
  }

  if (pair.state === 'closed') {
    return (
      <Button variant="outline" onClick={invite}>
        {t('配对新电脑', 'Pair another computer')}
      </Button>
    )
  }
  const retry =
    pair.state === 'failed' &&
    !['setup_unsupported', 'invite_disabled', 'invite_unauthorized'].includes(pair.reason)
  return (
    <div className="details grid gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <code className="mr-auto">{address}</code>
        <Button size="sm" variant="outline" onClick={copyAddress}>
          <Copy />
          {t('复制地址', 'Copy address')}
        </Button>
      </div>
      <div role="status">
        {pair.state === 'pending' && t('正在获取配对码…', 'Requesting a pairing code…')}
        {pair.state === 'ready' && (
          <>
            <p>
              {t(
                '在新电脑上填好地址，点「高级选项」→「使用一次性配对码」。',
                'Enter the address on the new computer, then choose Advanced options → Use a one-time code.',
              )}
            </p>
            <code>{pair.code}</code>
            <small className="subtle">
              {pair.seconds === 300
                ? t(
                    '5 分钟内有效，只能用一次。重新生成后旧码会失效。',
                    'Valid once for five minutes. A new code replaces this one.',
                  )
                : t(
                    '有效期 ' + pair.seconds + ' 秒，只能用一次。',
                    'Valid once for ' + pair.seconds + ' seconds.',
                  )}
            </small>
          </>
        )}
        {pair.state === 'expired' && t('配对码已过期。', 'This pairing code has expired.')}
        {pair.state === 'failed' && (
          <>
            <p>{invitationMessage(pair.reason, t)}</p>
            <p className="subtle">
              {t(
                '在新电脑上选「已经安装过，手动连接」或「使用其他服务」，填入上面的地址和访问密码。',
                'On the new computer, choose Connect manually or Use another service. Enter the address above and your access password.',
              )}
            </p>
          </>
        )}
      </div>
      <div className="flex items-center gap-2">
        {(pair.state === 'ready' || pair.state === 'expired' || retry) && (
          <Button size="sm" variant="outline" onClick={invite}>
            {retry ? t('重试', 'Retry') : t('重新生成配对码', 'Get a new code')}
          </Button>
        )}
        <Button
          size="sm"
          variant="ghost"
          disabled={pair.state === 'pending'}
          onClick={() => setPair({ state: 'closed' })}
        >
          {t('收起', 'Hide')}
        </Button>
      </div>
    </div>
  )
}
