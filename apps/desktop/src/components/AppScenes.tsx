import { useEffect, useRef, useState } from 'react'
import { ChevronRight, FolderOpen, X } from 'lucide-react'
import { stepLabel } from '@/lib/sceneCards'
import { RuleMark } from './RuleMark'
import { MobileCloud } from './MobileCloud'
import { Sheet, Table } from './Fields'
import { LibrarySearch } from './LibrarySearch'
import { Button } from './ui/button'
import { appScenes, type AppScene } from '@/lib/appScenes'
import { maxBundleBytes, type Text } from '@/lib/model'

export type SceneFile = { name: string; scenes: AppScene[] }

export function AppScenes({
  t,
  file,
  setFile,
}: {
  t: Text
  file?: SceneFile
  setFile: (file?: SceneFile) => void
}) {
  const picker = useRef<HTMLInputElement>(null)
  const [query, search] = useState('')
  const [selected, select] = useState<AppScene>()
  const [error, fail] = useState('')
  const [busy, wait] = useState(false)
  const generation = useRef(0)
  useEffect(
    () => () => {
      generation.current++
    },
    [],
  )
  async function load(f: File) {
    const request = ++generation.current
    fail('')
    wait(true)
    try {
      if (f.size > maxBundleBytes) throw Error('too_large')
      const content = await f.text()
      if (request !== generation.current) return
      const scenes = appScenes(JSON.parse(content.replace(/^\uFEFF/, '')))
      setFile({ name: f.name, scenes })
      search('')
    } catch (e) {
      if (request === generation.current)
        fail(
          e instanceof Error && e.message === 'too_large'
            ? t('文件超过 26 MiB。请分批打开。', 'This file exceeds 26 MiB. Split it into smaller lists.')
            : t(
                '请打开米家 App 的场景清单 JSON，极客版规则请在「规则预演」中导入。',
                'Choose a Xiaomi Home scene list in JSON format. Open Geek mode files in Rule preview.',
              ),
        )
    } finally {
      if (request === generation.current) wait(false)
    }
  }
  const open = (
    <Button disabled={busy} variant="outline" size="sm" onClick={() => picker.current?.click()}>
      {file && <FolderOpen />}
      {busy
        ? t('读取中…', 'Loading…')
        : file
          ? t('换个文件', 'Change file')
          : t('打开 JSON 清单', 'Open JSON list')}
    </Button>
  )
  const term = query.trim().toLowerCase()
  const matches =
    file?.scenes.filter((s) => [s.name, s.id, s.home, ...s.devices].join(' ').toLowerCase().includes(term)) ??
    []
  const identity = (s: AppScene) =>
    [s.home && t('家庭 ', 'Home ') + s.home, 'ID ' + s.id].filter(Boolean).join(' · ')
  const title = (s: AppScene) => s.name || t('未命名', 'Untitled')
  return (
    <>
      <input
        hidden
        aria-label={t('场景清单文件', 'Scene list file')}
        ref={picker}
        type="file"
        accept=".json,application/json"
        onChange={(e) => {
          const f = e.target.files?.[0]
          if (f) void load(f)
          e.target.value = ''
        }}
      />
      {error && (
        <p role="alert" className="warning">
          {error}
        </p>
      )}
      {!file ? (
        <>
          <MobileCloud t={t} />
          <details className="mt-8 text-sm">
            <summary className="subtle cursor-pointer">
              {t('离线查看本地清单', 'View an offline list')}
            </summary>
            <div className="mt-3 flex flex-wrap items-center gap-3">
              {open}
              <p className="subtle">
                {t(
                  '仅查看导出的文件，不会修改手机上的规则。',
                  'View an exported file without changing rules on your phone.',
                )}
              </p>
            </div>
          </details>
        </>
      ) : (
        <>
          <p className="subtle break-all">
            {t('本地清单 · ', 'Local list · ')}
            {file.name}
          </p>
          <LibrarySearch
            t={t}
            query={query}
            search={search}
            matches={matches.length}
            total={file.scenes.length}
          >
            {open}
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => {
                setFile(undefined)
                fail('')
                search('')
              }}
            >
              <X />
              {t('关闭清单', 'Close list')}
            </Button>
          </LibrarySearch>
          {!matches.length && (
            <div className="empty">
              {file.scenes.length
                ? t('没有找到匹配项', 'No matches')
                : t('这份清单里没有场景。', 'No scenes in this list.')}
            </div>
          )}
          {matches.map((scene, i) => (
            <button key={i} className="row-link" onClick={() => select(scene)}>
              <RuleMark name={title(scene)} />
              <span>
                {title(scene)}
                <small>{identity(scene)}</small>
              </span>
              <span className="spacer" />
              <span className="subtle shrink-0">
                {scene.enabled === undefined
                  ? null
                  : scene.enabled
                    ? t('已启用', 'Enabled')
                    : t('已停用', 'Disabled')}
              </span>
              <ChevronRight size={16} />
            </button>
          ))}
        </>
      )}
      {selected && (
        <Sheet close={() => select(undefined)} wide title={title(selected)} description={identity(selected)}>
          <div className="home-content">
            {!!selected.devices.length && (
              <p>
                {t('设备', 'Devices')} · {selected.devices.join(', ')}
              </p>
            )}
            {selected.actionCount > 0 && !selected.actions.length && (
              <p>
                {t('动作数', 'Action count')} · {selected.actionCount}
              </p>
            )}
            <Table
              t={t}
              headers={[
                t('类型', 'Type'),
                t('说明', 'Description'),
                t('设备', 'Device'),
                t('接口', 'Capability'),
              ]}
              items={[
                ...selected.conditions.map((s) => [
                  t('条件', 'Condition'),
                  stepLabel(s, new Map(), t, true),
                  s.device,
                  s.address,
                ]),
                ...selected.actions.map((s) => [
                  t('动作', 'Action'),
                  stepLabel(s, new Map(), t),
                  s.device,
                  s.address,
                ]),
              ]}
              empty={
                <p className="subtle">
                  {t(
                    '这份清单没有提供条件或动作详情。请在手机米家 App 中查看。',
                    'This file has no condition or action details. Check them in the Xiaomi Home app.',
                  )}
                </p>
              }
            />
          </div>
        </Sheet>
      )}
    </>
  )
}
