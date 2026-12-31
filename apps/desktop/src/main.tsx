import { createRoot } from 'react-dom/client'
import { preferences, localeFor } from './lib/preferences'
import { App } from './App'
import './style.css'
import { paintLaunch } from './launch'

const initial = preferences()
const root = document.documentElement
root.lang = localeFor(initial.language) === 'zh' ? 'zh-CN' : 'en'
if (initial.theme !== 'auto') root.classList.add(initial.theme)
root.classList.toggle('quiet-motion', initial.quietMotion)
paintLaunch()

createRoot(document.getElementById('root')!).render(<App />)
