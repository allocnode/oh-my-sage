import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { includeMobileProducts } from './products'
import { native } from './native'
import type { Catalog, Change, MobileList, MobileReply } from './mobileScenes'

const errorCode = (e: unknown) => (e instanceof Error ? e.message : String(e))

const lastHome = 'sage.mobile.home.v1'
function remember(id?: string) {
  try {
    if (id === '') window.localStorage.removeItem(lastHome)
    else if (id) window.localStorage.setItem(lastHome, id)
    return window.localStorage.getItem(lastHome) || undefined
  } catch {
    return undefined
  }
}

function asList(reply: MobileReply): MobileList {
  if (reply?.status !== 'ok') throw Error(reply?.error || 'network')
  const { home, homes, scenes, source, scope } = reply
  if (
    !home ||
    !scope ||
    !source ||
    !Array.isArray(homes) ||
    !Array.isArray(scenes) ||
    !homes.some((h) => h.id === home)
  )
    throw Error('network')
  return { home, homes, scenes, source, scope }
}

export function useMobileSync(paused: boolean) {
  const [list, setList] = useState<MobileList>()
  const [updated, setUpdated] = useState('')
  const [failure, fail] = useState('')
  const [notice, notify] = useState('')
  const [loading, wait] = useState(false)
  const [saving, save] = useState(false)
  const epoch = useRef(0)
  const lock = useRef<'read' | 'write' | undefined>(undefined)
  async function refresh(home = list?.home, background = false): Promise<void> {
    if (lock.current === 'write' || (background && lock.current)) return
    const id = ++epoch.current
    lock.current = 'read'
    wait(!background)
    if (!list && !background) fail('')
    try {
      const data = asList(await native.mobileScenes({ op: 'list', home: home || undefined }))
      if (id !== epoch.current) return
      if (home && !background) remember(data.home)
      setList(data)
      setUpdated(
        new Date().toLocaleTimeString([], {
          hour: '2-digit',
          minute: '2-digit',
          second: '2-digit',
          hour12: false,
        }),
      )
      fail('')
    } catch (e) {
      if (id !== epoch.current) return
      const code = errorCode(e)
      if (code === 'missing' && home) {
        // A removed home can't be the selector's permanent default.
        remember('')
        setList(undefined)
        return refresh('')
      }
      if (['login_required', 'source_changed', 'no_home', 'xiaomi_login'].includes(code)) setList(undefined)
      fail(code === 'xiaomi_login' ? 'login_required' : code)
    } finally {
      if (id === epoch.current) {
        lock.current = undefined
        wait(false)
      }
    }
  }
  const poll = useEffectEvent(() => {
    if (!paused && failure !== 'login_required' && !document.hidden) void refresh(list?.home, true)
  })
  useEffect(() => {
    void refresh(remember())
    const timer = window.setInterval(poll, 20_000)
    window.addEventListener('focus', poll)
    document.addEventListener('visibilitychange', poll)
    return () => {
      ++epoch.current
      lock.current = undefined
      window.clearInterval(timer)
      window.removeEventListener('focus', poll)
      document.removeEventListener('visibilitychange', poll)
    }
  }, [])

  async function change(edit: Change | { op: 'forget' }, finish: (error: string) => void) {
    if (!list || lock.current === 'write') return
    const id = ++epoch.current
    lock.current = 'write'
    save(true)
    wait(false)
    notify('')
    const { home, source, scope } = list
    let code = ''
    try {
      const result = await native.mobileScenes(edit.op === 'forget' ? edit : { ...edit, home, source, scope })
      if (result.status !== (edit.op === 'forget' ? 'cancelled' : 'ok')) code = result.error || 'unconfirmed'
    } catch (e) {
      const reason = errorCode(e)
      code = ['login_required', 'source_changed', 'credential_store', 'busy'].includes(reason)
        ? reason
        : 'unconfirmed'
    }
    if (epoch.current !== id) return
    lock.current = undefined
    save(false)
    if (code === 'unconfirmed' || code === 'source_changed' || code === 'login_required') notify(code)
    if (edit.op === 'forget' && !code) remember('')
    finish(code)
    if (!code || ['unconfirmed', 'source_changed', 'login_required', 'missing', 'conflict'].includes(code)) {
      if (edit.op === 'forget' || code === 'source_changed' || code === 'login_required') setList(undefined)
      void refresh(edit.op === 'forget' || code === 'source_changed' ? '' : home)
    }
  }
  return { list, updated, failure, loading, saving, refresh, change, notice, clearNotice: () => notify('') }
}

// Rule polling is cheap. The catalogue is paginated and only needs refreshing
// when the user changes homes or explicitly reloads it.
export function useSceneCatalog(list?: MobileList) {
  const { home, source, scope } = list ?? {}
  const [result, setResult] = useState<{ key: string; value: Catalog }>()
  const [tick, setTick] = useState(0)
  const key = JSON.stringify([home, source, scope, tick])
  useEffect(() => {
    if (!home || !source || !scope) {
      setResult(undefined)
      return
    }
    let active = true
    const fail = () => active && setResult({ key, value: { status: 'error', devices: [], partial: true } })
    async function load(input: Pick<MobileList, 'home' | 'source' | 'scope'>) {
      try {
        const value = await native.mobileCatalog(input)
        if (value?.status !== 'ok' || !Array.isArray(value.devices)) return fail()
        if (active) {
          includeMobileProducts(value.profiles)
          setResult({ key, value })
        }
      } catch {
        fail()
      }
    }
    void load({ home, source, scope })
    return () => {
      active = false
    }
  }, [home, source, scope, key])
  return { catalog: result?.key === key ? result.value : undefined, reload: () => setTick((v) => v + 1) }
}
