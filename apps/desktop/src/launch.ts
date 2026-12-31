// Pixel scan adapted from nexu-io/open-design, apps/desktop/src/main/splash-pixel-scan.ts
// (Apache-2.0, see public/OpenDesign-LICENSE.txt). Render the diagonal sweep once
// over the existing DOM lettering. A small 2D mask replaces the WebGL pipeline.
const splash = document.getElementById('launch')
const reduced = () =>
  document.documentElement.classList.contains('quiet-motion') ||
  matchMedia('(prefers-reduced-motion: reduce)').matches
const started = performance.now()

export function paintLaunch() {
  if (!splash || reduced()) return
  const host = splash.querySelector<HTMLElement>('.launch-lockup')!
  const canvas = host.querySelector('canvas')!
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  const style = getComputedStyle(splash)
  const width = (canvas.width = host.offsetWidth)
  const height = (canvas.height = host.offsetHeight)
  const size = 4
  const hash = (x: number, y: number) => {
    const n = Math.sin(x * 4859 + y * 3985) * 3984
    return n - Math.floor(n)
  }
  const sweep = (now: number) => {
    const elapsed = Math.min(1, Math.max(0, (now - started) / 840))
    ctx.clearRect(0, 0, width, height)
    if (elapsed === 1 || !canvas.isConnected || reduced()) return
    const paper = style.getPropertyValue('--surface')
    const accent = style.getPropertyValue('--accent')
    const time = 0.16 + 0.84 * (1 - (1 - elapsed) ** 2)
    for (let y = 0; y < height; y += size)
      for (let x = 0; x < width; x += size) {
        const noise = hash(x / size, y / size)
        const edge = ((x + height - y) / (width + height)) * 0.74 + noise * 0.19 - time
        if (edge < -0.06) continue
        ctx.fillStyle = edge < 0.035 && noise > 0.36 ? accent : paper
        ctx.globalAlpha = Math.min(1, (edge + 0.06) * 10)
        ctx.fillRect(x, y, size, size)
      }
    requestAnimationFrame(sweep)
  }
  requestAnimationFrame(sweep)
}

export function launchStage(stage: 'restore' | 'discover' | 'ready', label: string) {
  if (!splash?.isConnected || splash.dataset.stage === 'ready') return
  const root = document.getElementById('root')!
  root.inert = true
  splash.dataset.stage = stage
  splash.querySelector('[role=status]')!.textContent = label
  if (stage !== 'ready') return
  const dismiss = () => {
    root.inert = false
    splash.classList.add('leaving')
    if (reduced()) splash.remove()
    else setTimeout(() => splash.remove(), 200)
  }
  if (reduced()) dismiss()
  else setTimeout(dismiss, Math.max(180, 910 - (performance.now() - started)))
}
