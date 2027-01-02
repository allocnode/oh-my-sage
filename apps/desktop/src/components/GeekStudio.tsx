import { useCallback, useEffect, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { LoaderCircle, Maximize2, Minimize2, Play, RefreshCw } from 'lucide-react'
import { toast } from 'sonner'
import { native } from '@/lib/native'
import { draftFrom, type Draft, type Text } from '@/lib/model'
import { hubDraft } from '@/lib/rehearsal'
import { Button } from './ui/button'
import { devicePhotos } from './DeviceArt'
import { DeviceCards } from './DeviceCards'
import './studio.css'

const preferences = ['setting-mode', 'setting-color', 'setting-arrow', 'setting-line']
const key = (item: string) => 'sage.editor.' + item
export function studioUrl() {
  const query = new URLSearchParams()
  for (const k of preferences) {
    const value = localStorage.getItem(key(k))
    if (value && /^[0-9]$/.test(value)) query.set(k, value)
  }
  if (!query.has('setting-mode'))
    query.set('setting-mode', document.documentElement.classList.contains('dark') ? '2' : '1')
  return convertFileSrc('index.html', 'sage-geek') + '#' + query
}
type Props = {
  t: Text
  session: string
  open: (draft: Draft) => void
  fallback: () => void
  visible: boolean
  online?: boolean
  checkService?: () => void
}

function studioMessage(t: Text, action: string) {
  switch (action) {
    case 'export':
      return t(
        '当前连接只能读取部分数据，无法导出完整备份。',
        'The service needs to provide the full data for an export.',
      )
    case 'legacy':
      return t(
        '当前服务可以编辑规则。管理标签、修改变量名和恢复备份需要升级家庭服务。',
        'Rules are editable. Tags, variable renaming and backup management need a newer home service.',
      )
    case 'read-only':
      return t('当前连接只能查看规则和设备清单。', 'This connection only supports viewing rules and devices.')
    case 'copy-tags':
      return t(
        '副本已保存。当前服务不支持复制标签。',
        'Copy saved without tags. This service cannot copy tags.',
      )
    case 'saved-reload':
      return t(
        '已保存，但没读到最新内容。从列表重新打开后再编辑。',
        'Saved. Reopen the rule from the list to keep editing.',
      )
    case 'blocked':
      return t(
        '请先在列表核对这条规则是否已保存，以免重复创建。',
        'Check the rule list before creating another copy.',
      )
    case 'help':
      return t(
        '打不开这篇米家帮助，请检查默认浏览器。',
        'Could not open Xiaomi help. Check the default browser.',
      )
    default:
      return t('升级家庭服务后就能恢复本地备份。', 'Update the home service to restore a local backup.')
  }
}

export function GeekStudio({ t, session, open, fallback, visible, online = true, checkService }: Props) {
  const [source, reloadSource] = useState(studioUrl)
  const [attempt, retry] = useState(0)
  const [state, setState] = useState<'starting' | 'ready' | 'error'>('starting')
  const [wide, expand] = useState(false)
  const [loading, busy] = useState(false)
  const [picking, pick] = useState(false)
  const [graph, setGraph] = useState('')
  const [onCanvas, showPreview] = useState(false)
  const [limited, restrict] = useState<'read-only' | 'legacy' | undefined>()
  const communication = useRef<MessagePort | null>(null)
  const props = useRef({ t, open, checkService })
  props.current = { t, open, checkService }

  useEffect(() => {
    const timer = window.setTimeout(() => setState((v) => (v === 'starting' ? 'error' : v)), 45000)
    return () => {
      window.clearTimeout(timer)
      communication.current?.close()
      communication.current = null
    }
  }, [attempt, session])
  useEffect(() => {
    if (!visible) expand(false)
  }, [visible])

  const connect = useCallback(
    (frame: HTMLIFrameElement) => {
      communication.current?.close()
      const { port1: port, port2 } = new MessageChannel()
      communication.current = port
      const attached = () => communication.current === port
      busy(false)
      showPreview(false)
      port.onmessage = async ({ data }) => {
        if (!attached() || !data) return
        const { t, open, checkService } = props.current
        switch (data.kind) {
          case 'mounted':
            setState('ready')
            return
          case 'unavailable':
            setState('error')
            return
          case 'inserted':
            if (data.ok) {
              pick(false)
              toast.success(
                t('卡片已添加，请在画布上设置数值并连线。', 'Card added. Configure it and connect the pins.'),
              )
            } else toast.error(t('当前画布或设备不可用，请重新选择。', 'Check the canvas and device.'))
            return
          case 'canvas':
            setGraph(typeof data.graph === 'string' ? data.graph : '')
            if (!data.open) pick(false)
            showPreview(!!data.open)
            return
          case 'exit':
            expand(false)
            return
          case 'update':
            toast.info(studioMessage(t, data.action))
            return
          case 'appearance':
            reloadSource(studioUrl())
            setState('starting')
            retry((v) => v + 1)
            return
          case 'setting':
            if (preferences.includes(data.key) && /^[0-9]$/.test(data.value))
              localStorage.setItem(key(data.key), data.value)
            return
          case 'conflict':
            toast.error(
              t('这条自动化刚被改过。请重新打开再编辑。', 'Reopen the rule to pick up the latest changes.'),
            )
            return
          case 'graph':
            busy(false)
            try {
              const draft = draftFrom(data.value, t('未命名自动化', 'Untitled automation'))
              // A new or imported canvas can contain device IDs supplied by a file.
              // Only graphs actually read through this session get live input sampling.
              if (data.original?.nodes?.length && data.original.id === data.value?.id) {
                draft.before = draftFrom(data.original, draft.title).before
                open(hubDraft(draft))
              } else open(draft)
            } catch {
              toast.info(
                t('先打开一条自动化，或在画布上添加卡片。', 'Open a rule or add a card to the canvas.'),
              )
            }
            return
          case 'request': {
            if (!Number.isSafeInteger(data.id) || typeof data.method !== 'string') return
            try {
              const value = await native.editor(session, data.method, data.params)
              if (!attached()) return
              if (data.method === 'getDevList')
                restrict(
                  value && typeof value === 'object'
                    ? 'catalogOnly' in value && value.catalogOnly === true
                      ? 'read-only'
                      : 'legacyEditor' in value && value.legacyEditor === true
                        ? 'legacy'
                        : undefined
                    : undefined,
                )
              port.postMessage({
                id: data.id,
                value: data.method === 'getDevList' ? devicePhotos(value, frame.src) : value,
              })
            } catch (error) {
              if (!attached()) return
              const issue = String(error)
              if (
                !['help', 'spec'].includes(data.method) &&
                [
                  'unavailable',
                  'invalid_response',
                  'offline',
                  'editor_expired',
                  'editor_log_incomplete',
                  'write_unknown',
                ].includes(issue)
              )
                checkService?.()
              if (issue === 'editor_expired') setState((v) => (v === 'starting' ? 'error' : v))
              if (issue === 'editor_update' && !['getBackupConfig', 'getVarScopeList'].includes(data.method))
                toast.error(
                  t('家庭服务版本较早，暂不支持这项操作。', 'Update the home service for this action.'),
                )
              if (issue === 'rule_history_storage')
                toast.error(
                  t(
                    '无法保存修改前的版本，未写入中枢。请检查本机磁盘空间和文件权限。',
                    'Could not save the previous version. Check local storage and permissions. Nothing was sent.',
                  ),
                )
              if (issue === 'editor_conflict')
                toast.error(
                  t(
                    '这条自动化刚被改过。请重新打开再编辑。',
                    'The rule has changed. Reopen it before editing.',
                  ),
                )
              if (issue === 'write_unknown')
                toast.error(
                  t(
                    '中枢没有返回保存结果，请先核对自动化列表。',
                    'Check the rule list for the result before saving again.',
                  ),
                )
              port.postMessage({ id: data.id, error: issue })
            }
            return
          }
        }
      }
      frame.contentWindow?.postMessage('sage:editor', '*', [port2])
    },
    [session],
  )
  return (
    <section className="geek-studio" data-focus={wide} aria-label={t('米家自动化极客版', 'Geek editor')}>
      {picking && onCanvas && visible && (
        <DeviceCards
          key={graph}
          graph={graph}
          insertPreset={(variable, label) =>
            communication.current?.postMessage({
              kind: 'insert',
              role: 'vrfPreset',
              graph,
              variable,
              label,
            })
          }
          t={t}
          close={() => pick(false)}
          add={(did, role, p) =>
            communication.current?.postMessage({
              kind: 'insert',
              did,
              role,
              siid: p.siid,
              piid: p.piid,
              aiid: p.aiid,
              eiid: p.eiid,
            })
          }
        />
      )}
      <div className="studio-controls">
        {state === 'ready' && onCanvas && limited !== 'read-only' && (
          <Button size="sm" variant="ghost" onClick={() => pick(true)}>
            {t('设备卡片', 'Device cards')}
          </Button>
        )}
        {limited && (
          <button
            className="studio-readonly"
            title={studioMessage(t, limited)}
            onClick={() => toast.info(studioMessage(t, limited))}
          >
            {limited === 'read-only' ? t('只读', 'Read only') : t('兼容模式', 'Compatibility')}
          </button>
        )}
        {state === 'ready' && onCanvas && (
          <Button
            size="sm"
            variant="ghost"
            disabled={loading}
            onClick={() => {
              busy(true)
              communication.current?.postMessage({ kind: 'preview' })
            }}
          >
            <Play />
            {t('预演', 'Preview')}
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={wide ? t('退出全屏', 'Exit full screen') : t('全屏编辑', 'Edit full screen')}
          aria-pressed={wide}
          onClick={() => expand((v) => !v)}
        >
          {wide ? <Minimize2 /> : <Maximize2 />}
        </Button>
      </div>
      {!online && state === 'ready' && (
        <div className="studio-offline" role="status">
          {t(
            '连接中断。已打开的内容还在，恢复连接后再保存。',
            'Connection lost. Your work is still here. Reconnect before saving.',
          )}
          <Button variant="ghost" size="sm" onClick={checkService}>
            <RefreshCw />
            {t('检查连接', 'Check connection')}
          </Button>
        </div>
      )}
      <div className="studio-frame">
        <iframe
          key={attempt}
          title={t('米家自动化极客版', 'Xiaomi automation editor')}
          src={source}
          sandbox="allow-scripts allow-downloads allow-modals allow-forms"
          referrerPolicy="no-referrer"
          onLoad={(e) => connect(e.currentTarget)}
          onError={() => setState('error')}
        />
      </div>
      {state !== 'ready' && (
        <div className="studio-pending" role="status">
          {state === 'starting' ? (
            <>
              <LoaderCircle className="animate-spin" />
              {t('正在打开米家极客版…', 'Opening the Geek editor…')}
            </>
          ) : (
            <>
              <strong>{t('暂时打不开极客版', 'Could not open the editor')}</strong>
              <p>
                {t(
                  '请检查家庭服务。第一次打开还需要联网加载编辑器。',
                  'Check the home service. The first launch also needs internet access.',
                )}
              </p>
              <div className="actions">
                <Button
                  onClick={() => {
                    setState('starting')
                    retry((v) => v + 1)
                  }}
                >
                  <RefreshCw />
                  {t('重试', 'Retry')}
                </Button>
                <Button
                  variant="outline"
                  onClick={() => {
                    expand(false)
                    fallback()
                  }}
                >
                  {t('查看规则清单', 'Open the rule list')}
                </Button>
              </div>
            </>
          )}
        </div>
      )}
    </section>
  )
}
