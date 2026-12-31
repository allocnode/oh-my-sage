import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { native } from '@/lib/native'
import type { Text } from '@/lib/model'
import { Switch } from './ui/switch'
import { Button } from './ui/button'

export function Startup({ t, detailed = false }: { t: Text; detailed?: boolean }) {
  const [options, setOptions] = useState<{ startup: boolean; silent: boolean }>()
  const [failed, fail] = useState(false)
  const [pending, setPending] = useState(false)
  const [attempt, retry] = useState(0)
  useEffect(() => {
    let live = true
    fail(false)
    void Promise.all([native.startup(), detailed ? native.silentStart() : false]).then(
      ([startup, silent]) => {
        if (live) setOptions({ startup, silent })
      },
      () => {
        if (live) fail(true)
      },
    )
    return () => {
      live = false
    }
  }, [detailed, attempt])
  async function change(key: 'startup' | 'silent', enabled: boolean) {
    if (!options || pending) return
    setPending(true)
    try {
      const value = await (key === 'startup' ? native.startup : native.silentStart)(enabled)
      setOptions({ ...options, [key]: value })
    } catch {
      toast.error(
        t('更改失败，请检查系统的启动项设置。', 'Could not change startup. Check your system settings.'),
      )
    } finally {
      setPending(false)
    }
  }
  if (failed)
    return (
      <div className="toggle">
        <span className="subtle">{t('无法读取启动设置。', 'Could not read startup settings.')}</span>
        <Button variant="outline" size="sm" type="button" onClick={() => retry(attempt + 1)}>
          {t('重试', 'Retry')}
        </Button>
      </div>
    )
  return (
    <>
      <label className="toggle">
        {t('开机自动启动', 'Launch at sign-in')}
        <Switch
          checked={options?.startup ?? false}
          disabled={pending || !options}
          onCheckedChange={(v) => void change('startup', v)}
        />
      </label>
      {detailed && (
        <label className="toggle" data-muted={!options?.startup}>
          <span>
            {t('静默启动', 'Start in the tray')}
            <small>
              {t(
                '开机后只在托盘运行。手动打开时照常显示窗口。',
                'Hide the window at sign-in. Opening the app yourself still shows it.',
              )}
            </small>
          </span>
          <Switch
            aria-label={t('静默启动', 'Start in the tray')}
            disabled={pending || !options?.startup}
            checked={options?.silent ?? false}
            onCheckedChange={(v) => void change('silent', v)}
          />
        </label>
      )}
    </>
  )
}
