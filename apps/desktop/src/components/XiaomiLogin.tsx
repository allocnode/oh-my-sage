import { useEffect, useEffectEvent, useState } from 'react'
import { QRCodeSVG } from 'qrcode.react'
import { ScanLine, Smartphone, UserRound } from 'lucide-react'
import type { Text, Login } from '@/lib/model'
import { Button } from './ui/button'

export type LoginMethod = 'qr' | 'sms'

export function XiaomiButtons({
  t,
  start,
  reuse,
}: {
  t: Text
  start: (method: LoginMethod) => void
  reuse?: () => void
}) {
  return (
    <>
      {reuse && (
        <Button className="h-auto whitespace-normal" onClick={reuse}>
          <UserRound />
          {t('用这台电脑已登录的米家账号连接', 'Use the Xiaomi account on this computer')}
        </Button>
      )}
      <Button variant={reuse ? 'outline' : 'default'} onClick={() => start('qr')}>
        <ScanLine />
        {t('米家 App 扫码', 'Scan with Xiaomi Home')}
      </Button>
      <Button variant="outline" onClick={() => start('sms')}>
        <Smartphone />
        {t('验证码登录', 'Sign in by SMS')}
      </Button>
    </>
  )
}

export function XiaomiChallenge({
  t,
  login,
  method,
  chooseMethod,
  cancel,
  expire,
}: {
  t: Text
  login: Login
  method: LoginMethod
  chooseMethod: (method: LoginMethod, link: string) => void
  cancel: () => void
  expire: () => void
}) {
  const [remaining, tick] = useState(login.expiresIn ?? 120)
  const expired = useEffectEvent(expire)
  const link = login.qr!
  useEffect(() => {
    const deadline = Date.now() + (login.expiresIn ?? 120) * 1000
    const timer = setInterval(() => {
      const seconds = Math.max(0, Math.ceil((deadline - Date.now()) / 1000))
      tick(seconds)
      if (!seconds) expired()
    }, 1000)
    return () => clearInterval(timer)
  }, [login])
  return (
    <div className="qr">
      {method === 'qr' ? (
        <div className="qr-paper">
          <QRCodeSVG value={link} size={216} marginSize={4} />
        </div>
      ) : (
        <Smartphone size={55} />
      )}
      <b>
        {method === 'qr'
          ? t('请打开手机上的米家 App，扫一扫并确认登录', 'Scan with Xiaomi Home and confirm')
          : t('在小米官网选择手机号登录，输入短信验证码', 'Complete verification on Xiaomi’s website')}
      </b>
      <small>
        {remaining} s · {t('正在等待确认', 'Waiting for confirmation')}
      </small>
      <div className="login-actions">
        <Button variant="outline" onClick={() => chooseMethod(method === 'qr' ? 'sms' : 'qr', link)}>
          {method === 'qr' ? (
            <>
              <Smartphone />
              {t('验证码登录', 'Sign in by SMS')}
            </>
          ) : (
            <>
              <ScanLine />
              {t('米家 App 扫码', 'Scan with Xiaomi Home')}
            </>
          )}
        </Button>
        <Button variant="ghost" onClick={cancel}>
          {t('取消登录', 'Cancel sign-in')}
        </Button>
      </div>
    </div>
  )
}
