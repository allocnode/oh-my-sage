import { useEffect, useMemo, useState } from 'react'
import { Cloud, Copy, House, Plus, RefreshCw, Trash2, X } from 'lucide-react'
import { mobileError, type Change, type MobileList, type MobileScene } from '@/lib/mobileScenes'
import { useMobileSync, useSceneCatalog } from '@/lib/useMobileSync'
import type { Text } from '@/lib/model'
import { Choose, Sheet } from './Fields'
import { LibrarySearch } from './LibrarySearch'
import { MobileEditor } from './MobileEditor'
import { MobileLogin } from './MobileLogin'
import { Button } from './ui/button'
import { buildIndex, deviceCount, groupSteps, makeRows, stepLabel, type SceneIndex } from '@/lib/sceneCards'
import { AutomationRow } from './RuleMark'
import { Switch } from './ui/switch'

type Panel =
  { kind: 'edit' | 'copy'; scene?: MobileScene } | { kind: 'delete'; scene: MobileScene } | { kind: 'forget' }

function sceneSummary(s: MobileScene, t: Text, items: SceneIndex) {
  const first = s.triggers[0]
  const trigger = s.manual
    ? t('手动执行', 'Tap to run')
    : first
      ? [first.device, stepLabel(first, items, t, true)].filter(Boolean).join(' ')
      : t('自动化', 'Automation')
  const groups = groupSteps(makeRows(s.actions))
  if (!groups.length) return trigger
  const [firstGroup] = groups
  const devices = deviceCount(groups, t)
  const name = firstGroup.rows[0].step.device
  const describe = (group: typeof firstGroup) =>
    group.rows.map(({ step }) => stepLabel(step, items, t)).join(' · ')
  const labels = describe(firstGroup)
  // Use a setting as the summary of multiple devices only if all of them share it.
  if (devices && groups.length > 1 && groups.some((g) => g.did !== firstGroup.did)) {
    const same = groups.every((group) => describe(group) === labels)
    const who = name ? t(name + '等 ' + devices, devices + ' including ' + name) : devices
    return trigger + ' → ' + who + (same ? ' · ' + labels : '')
  }
  const rest = groups.length - 1
  return trigger + ' → ' + [name, labels].filter(Boolean).join(' ') + (rest ? ' +' + rest : '')
}

function selectScenes(list: MobileList, query: string, filter: string, items: SceneIndex, t: Text) {
  const term = query.trim().toLowerCase()
  return list.scenes.filter((scene) => {
    if (filter !== 'all' && scene.manual !== (filter === 'manual')) return false
    return (
      !term ||
      [
        scene.id,
        scene.name,
        ...[...scene.triggers, ...scene.conditions, ...scene.actions, ...scene.otherwise].flatMap((step) => [
          stepLabel(step, items, t),
          step.label,
          step.device,
          step.time,
          step.title,
          step.text,
        ]),
      ]
        .join(' ')
        .toLowerCase()
        .includes(term)
    )
  })
}

export function MobileCloud({ t }: { t: Text }) {
  const [panel, open] = useState<Panel>()
  const [query, search] = useState('')
  const [filter, pick] = useState('all')
  const [error, fail] = useState('')
  const [success, done] = useState('')
  const { list, updated, failure, loading, saving, refresh, change, notice, clearNotice } =
    useMobileSync(!!panel)
  const { catalog, reload } = useSceneCatalog(list)
  const items = useMemo(() => (list ? buildIndex(list, catalog, t) : new Map()), [list, catalog, t])
  const busy = saving || loading
  const target = list?.homes.find((h) => h.id === list.home)
  const name = target?.name || target?.id
  useEffect(() => {
    search('')
    pick('all')
    open(undefined)
    done('')
    fail('')
  }, [list?.scope, list?.source, list?.home])

  useEffect(() => {
    if (!success) return
    const timer = window.setTimeout(() => done(''), 3400)
    return () => window.clearTimeout(timer)
  }, [success])
  function show(next?: Panel) {
    if (saving) return
    done('')
    fail('')
    open(next)
  }
  function submit(edit: Change | { op: 'forget' }) {
    done('')
    fail('')
    void change(edit, (code) => {
      if (code && !['unconfirmed', 'login_required', 'source_changed'].includes(code)) {
        fail(code)
        return
      }
      open(undefined)
      if (!code && edit.op !== 'forget') {
        if (edit.op === 'create') {
          search('')
          pick('all')
        }
        done(
          edit.op === 'delete'
            ? t('已从米家删除', 'Deleted from Xiaomi Home')
            : t('已保存到米家', 'Saved to Xiaomi Home'),
        )
      }
    })
  }
  const retry = (
    <Button
      size="sm"
      variant="ghost"
      disabled={busy}
      onClick={() => {
        reload()
        void refresh()
      }}
    >
      <RefreshCw className={loading ? 'animate-spin' : ''} />
      {t('刷新', 'Refresh')}
    </Button>
  )
  const matches = list ? selectScenes(list, query, filter, items, t) : []
  const message = error ? mobileError(error, t) : ''
  const filters = [
    ['all', t('全部', 'All')],
    ['auto', t('自动化', 'Automations')],
    ['manual', t('手动场景', 'Tap-to-run')],
  ]
  return (
    <>
      {notice && (
        <div role="alert" className="warning flex items-center justify-between gap-2">
          {mobileError(notice, t)}
          <Button size="icon-sm" variant="ghost" onClick={clearNotice} aria-label={t('关闭提示', 'Dismiss')}>
            <X />
          </Button>
        </div>
      )}
      {failure === 'login_required' ? (
        <MobileLogin t={t} connected={() => void refresh()} />
      ) : (
        failure && (
          <div className="warning flex items-center justify-between gap-2" role="alert">
            <span>
              {mobileError(failure, t)}{' '}
              {list && t('当前显示上次同步的内容。', 'Showing the last synced list.')}
            </span>
            {!list && retry}
          </div>
        )
      )}
      {!list && !failure && (
        <div className="empty-state" role="status">
          <Cloud />
          {t('正在同步米家…', 'Syncing Xiaomi Home…')}
        </div>
      )}
      {list && (
        <>
          <div className="mobile-location">
            <House size={16} />
            {list.homes.length === 1 ? (
              <b className="min-w-0 truncate">{name}</b>
            ) : (
              <fieldset
                className="min-w-0 max-w-[65%] [&_button]:max-w-full [&_[data-slot=select-value]]:truncate"
                disabled={busy}
              >
                <Choose
                  label={t('家庭', 'Home')}
                  value={list.home}
                  options={list.homes.map((h) => [h.id, h.name || h.id])}
                  change={(id) => void refresh(id)}
                />
              </fieldset>
            )}
            <span className="spacer" />
            {success ? (
              <small className="success-text" role="status">
                {success}
              </small>
            ) : (
              <small
                className="subtle"
                title={t('打开页面时每 20 秒自动同步', 'Syncs every 20 seconds while visible')}
              >
                {t('上次同步 ', 'Last synced ')}
                {updated}
              </small>
            )}
            {retry}
          </div>
          <LibrarySearch
            t={t}
            query={query}
            search={search}
            matches={matches.length}
            total={list.scenes.length}
          >
            <span className="spacer" />
            <Button size="sm" disabled={busy} onClick={() => show({ kind: 'edit' })}>
              <Plus />
              {t('新建', 'Create')}
            </Button>
          </LibrarySearch>
          <div className="home-tabs mb-3" role="group" aria-label={t('类型', 'Type')}>
            {filters.map(([key, label]) => (
              <button key={key} aria-pressed={filter === key} onClick={() => pick(key)}>
                {label}
              </button>
            ))}
          </div>
          {message && !panel && (
            <p className="warning" role="alert">
              {message}
            </p>
          )}
          {!matches.length && (
            <div className="empty">
              {list.scenes.length
                ? t('没有找到匹配项', 'No matches')
                : t('这个家庭还没有自动化或手动场景。', 'This home has no automations or tap-to-run scenes.')}
            </div>
          )}
          {matches.map((s) => {
            const label = s.name || t('未命名', 'Untitled')
            const copy = t('复制', 'Duplicate') + ' ' + label
            const remove = t('删除', 'Delete') + ' ' + label
            return (
              <AutomationRow
                key={s.id}
                name={label}
                manual={s.manual}
                subtitle={sceneSummary(s, t, items)}
                onOpen={() => show({ kind: 'edit', scene: s })}
                disabled={busy}
              >
                <small className="row-count">
                  {s.actions.length} {t('个动作', s.actions.length === 1 ? 'action' : 'actions')}
                </small>
                {s.manual && <span className="type-note">{t('手动', 'Manual')}</span>}
                {!s.manual && (
                  <Switch
                    checked={s.enabled}
                    disabled={busy}
                    aria-label={label}
                    onCheckedChange={(enabled) =>
                      submit({ op: 'toggle', id: s.id, revision: s.revision, enabled })
                    }
                  />
                )}
                <Button
                  variant="ghost"
                  size="icon-sm"
                  title={copy}
                  aria-label={copy}
                  disabled={busy}
                  onClick={() => show({ kind: 'copy', scene: s })}
                >
                  <Copy />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  title={remove}
                  aria-label={remove}
                  disabled={busy}
                  onClick={() => show({ kind: 'delete', scene: s })}
                >
                  <Trash2 />
                </Button>
              </AutomationRow>
            )
          })}
          {list.source === 'desktop' && (
            <Button
              className="mt-5 subtle"
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => show({ kind: 'forget' })}
            >
              {t('退出本机的米家登录', 'Sign out of Xiaomi Home on this computer')}
            </Button>
          )}
          {(panel?.kind === 'edit' || panel?.kind === 'copy') && (
            <MobileEditor
              key={panel.kind + '-' + (panel.scene?.id || 'new')}
              list={list}
              catalog={catalog}
              reload={reload}
              scene={panel.scene}
              copy={panel.kind === 'copy'}
              t={t}
              busy={saving}
              error={message}
              close={() => show()}
              save={submit}
            />
          )}
          {(panel?.kind === 'delete' || panel?.kind === 'forget') && (
            <Sheet
              close={() => show()}
              title={
                panel.kind === 'delete'
                  ? t(
                      '从米家删除「' + (panel.scene.name || panel.scene.id) + '」？',
                      'Delete “' + (panel.scene.name || panel.scene.id) + '” from Xiaomi Home?',
                    )
                  : t('退出本机的米家登录？', 'Sign out on this computer?')
              }
              description={
                panel.kind === 'delete'
                  ? t(
                      '将从「' + name + '」中删除，手机上也会同时消失。',
                      'This will remove it from ' + name + ' and your phone.',
                    )
                  : t(
                      '只移除这台电脑上的独立登录，不会断开中枢。',
                      'Only this computer’s separate sign-in will be removed. Your hub stays connected.',
                    )
              }
            >
              {message && (
                <p className="warning" role="alert">
                  {message}
                </p>
              )}
              <div className="flex justify-end gap-2">
                <Button variant="outline" disabled={saving} onClick={() => show()}>
                  {t('取消', 'Cancel')}
                </Button>
                <Button
                  variant="destructive"
                  disabled={saving}
                  onClick={() =>
                    submit(
                      panel.kind === 'delete'
                        ? { op: 'delete', id: panel.scene.id, revision: panel.scene.revision }
                        : { op: 'forget' },
                    )
                  }
                >
                  {panel.kind === 'delete' ? t('删除', 'Delete') : t('退出登录', 'Sign out')}
                </Button>
              </div>
            </Sheet>
          )}
        </>
      )}
    </>
  )
}
