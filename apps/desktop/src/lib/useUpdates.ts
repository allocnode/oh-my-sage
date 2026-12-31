import { useEffect, useRef, useState } from 'react'
import { native, type UpdateInfo } from './native'
import { toast } from 'sonner'
import type { Text } from './model'

type Action = 'check' | 'download' | 'restart' | 'cancel' | 'release'
const interval = 24 * 60 * 60 * 1000

export function updateError(reason: string, t: Text) {
  switch (reason) {
    case 'update_network':
      return t('暂时连不上 GitHub，请稍后再试。', 'GitHub is unreachable. Try again later.')
    case 'update_invalid':
      return t('安装包校验未通过，已停止更新。', 'The update could not be verified. Nothing was installed.')
    case 'update_unavailable':
      return t('当前没有可直接安装的版本。', 'No compatible installer is available.')
    case 'update_install':
      return t(
        '安装未完成，可以从发布页下载安装包。',
        'Installation failed. Get the installer from Releases.',
      )
    default:
      return t('操作未完成，请稍后重试。', 'Could not finish. Try again later.')
  }
}

// Keep a pending download visible across tab changes and dialog close/reopen.
export function useUpdates(enabled: boolean, t: Text) {
  const [busy, setBusy] = useState<Action>()
  const [error, setError] = useState('')
  const [info, setInfo] = useState<UpdateInfo>()
  const locked = useRef(false)
  const translate = useRef(t)
  translate.current = t

  async function run(action: Action, background = false) {
    if (locked.current) return false
    locked.current = true
    setBusy(action)
    setError('')
    try {
      if (action === 'release') await native.openReleases()
      else if (action === 'cancel') {
        await native.cancelUpdate()
        setInfo((prior) => (prior ? { ...prior, staged: false } : prior))
      } else if (action === 'check') {
        const result = await native.checkUpdate()
        setInfo(result)
        if (result.available && background && !result.staged) {
          if (result.canInstall) {
            setBusy('download')
            await native.installUpdate(result.version, false)
            setInfo({ ...result, staged: true })
            toast.success(
              translate.current(
                '新版已就绪，退出应用时安装。',
                'Update ready. It will install when you quit.',
              ),
            )
          } else {
            toast.info(
              translate.current(
                '有新版本，请在「软件更新」中查看。',
                'A new version is available in Software updates.',
              ),
            )
          }
        }
      } else if (info?.available && info.canInstall) {
        await native.installUpdate(info.version, true)
      }
      return true
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
      return false
    } finally {
      setBusy(undefined)
      locked.current = false
    }
  }
  useEffect(() => {
    if (!enabled) return
    const check = () => void run('check', true)
    const initial = setTimeout(check, 1200)
    const poll = setInterval(check, interval)
    return () => {
      clearTimeout(initial)
      clearInterval(poll)
    }
  }, [enabled])
  return { run, info, busy, error }
}

export type Updates = ReturnType<typeof useUpdates>
