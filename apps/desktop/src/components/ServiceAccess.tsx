import { useId, useState } from 'react'
import { Eye, EyeOff } from 'lucide-react'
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
  const loopback = /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:\/|$)/i.test(
    serviceAddress(endpoint),
  )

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
                '在已连接的电脑上打开「服务与 Agent」，选择「配对新电脑」。',
                'Choose Pair another computer under Services & agents on a connected computer.',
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
