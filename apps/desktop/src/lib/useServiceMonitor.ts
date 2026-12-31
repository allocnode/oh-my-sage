import { useEffect, useRef, type Dispatch, type SetStateAction } from 'react'
import { native } from './native'
import type { Service } from './model'

// Use the same probe for resume, service errors and quiet periods. A probe
// started before switching services must never overwrite the new selection.
export function useServiceMonitor(
  service: Service,
  update: Dispatch<SetStateAction<Service>>,
  paused: boolean,
) {
  const check = useRef<() => void>(() => {})
  useEffect(() => {
    if (paused || service.recovery || service.restoring || service.mode === 'offline') return
    let alive = true
    let busy = false
    let timer: number | undefined
    function schedule() {
      window.clearTimeout(timer)
      if (!alive || document.hidden) return
      const seconds = service.responsive && service.connected ? 20 : (service.retryAfterSeconds ?? 8)
      timer = window.setTimeout(probe, Math.max(4, Math.min(60, seconds)) * 1000)
    }
    async function probe() {
      if (!alive || busy || document.hidden) return
      busy = true
      window.clearTimeout(timer)
      try {
        const status = await native.status(true)
        if (!alive) return
        update((current) => {
          if (current !== service) return current
          // A transport failure leaves an open drawing in memory.
          if (status.mode === 'offline' && current.editorSession)
            return current.unavailable ? current : { ...current, responsive: false, unavailable: true }
          const next: Service = {
            ...status,
            platform: status.platform ?? current.platform,
          }
          const fields = Object.keys({
            ...current,
            ...next,
          }) as (keyof Service)[]
          return fields.every((k) => k === 'latencyMs' || current[k] === next[k]) ? current : next
        })
      } catch {
        if (alive)
          update((current) =>
            current === service && !current.unavailable
              ? { ...current, unavailable: true, responsive: false }
              : current,
          )
      } finally {
        busy = false
        schedule()
      }
    }
    check.current = probe
    schedule()
    document.addEventListener('visibilitychange', probe)
    return () => {
      alive = false
      check.current = () => {}
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', probe)
    }
  }, [service, paused, update])
  return check
}
