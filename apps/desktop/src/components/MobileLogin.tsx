import { useEffect, useRef, useState } from 'react'
import { native } from '@/lib/native'
import { mobileError } from '@/lib/mobileScenes'
import type { Login, Text } from '@/lib/model'
import { XiaomiButtons, XiaomiChallenge, type LoginMethod } from './XiaomiLogin'

export function MobileLogin({ t, connected }: { t: Text; connected: () => void }) {
  const [login, setLogin] = useState<Login>()
  const [method, setMethod] = useState<LoginMethod>('qr')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const epoch = useRef(0)
  const pending = useRef<string>(undefined)
  function cancel() {
    ++epoch.current
    if (pending.current) void native.mobileScenes({ op: 'cancel', attempt: pending.current }).catch(() => {})
    pending.current = undefined
  }
  useEffect(() => cancel, [])
  function reset(message = '') {
    cancel()
    setLogin(undefined)
    setBusy(false)
    setError(message)
  }
  function chooseMethod(next: LoginMethod, link: string) {
    const id = epoch.current
    setError('')
    setMethod(next)
    if (next === 'sms')
      void native.xiaomi(link).catch(() => {
        if (epoch.current === id) {
          setMethod('qr')
          setError(t('打开浏览器失败，请改用扫码。', 'Browser unavailable. Try the QR code.'))
        }
      })
  }
  async function start(next: LoginMethod) {
    const id = ++epoch.current
    setBusy(true)
    setError('')
    try {
      const data = await native.mobileScenes({ op: 'begin' })
      const { attempt, qr } = data
      if (id !== epoch.current) {
        if (attempt) void native.mobileScenes({ op: 'cancel', attempt }).catch(() => {})
        return
      }
      if (data.status !== 'pending' || !attempt || !qr) throw Error(data.error || data.status)
      pending.current = attempt
      setLogin(data)
      chooseMethod(next, qr)
      const result = await native.mobileScenes({ op: 'wait', attempt })
      if (id !== epoch.current) return
      if (result.status !== 'authorized') throw Error(result.error || result.status)
      pending.current = undefined
      connected()
    } catch (e) {
      if (id === epoch.current) reset(mobileError(e instanceof Error ? e.message : String(e), t))
    }
  }
  return (
    <div className="mobile-login">
      <img src="/xiaomi-home.png" alt="" width={40} height={40} className="rounded-xl" />
      <div className="grid gap-2">
        <h2>{t('同步手机里的自动化', 'Sync your phone’s automations')}</h2>
        <p className="subtle">
          {t(
            '在这台电脑登录米家，就能看到手机里的自动化和手动场景。中枢会保持连接。',
            'No Xiaomi account is available here. Sign in once on this computer without disconnecting your hub.',
          )}
        </p>
      </div>
      {error && (
        <p role="alert" className="warning">
          {error}
        </p>
      )}
      {login?.qr ? (
        <XiaomiChallenge
          t={t}
          login={login}
          method={method}
          chooseMethod={chooseMethod}
          cancel={() => reset()}
          expire={() => reset(mobileError('expired', t))}
        />
      ) : (
        <fieldset className="flex flex-wrap justify-center gap-2" disabled={busy}>
          <XiaomiButtons t={t} start={start} />
        </fieldset>
      )}
    </div>
  )
}
