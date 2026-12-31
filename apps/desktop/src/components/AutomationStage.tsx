import type { ReactNode } from 'react'
import { Check, Clock3, Zap } from 'lucide-react'
import './scene.css'

export function AutomationStage({
  kind,
  title,
  tools,
  children,
}: {
  kind: 'triggers' | 'actions' | 'timing'
  title: string
  tools?: ReactNode
  children: ReactNode
}) {
  const Icon = kind === 'triggers' ? Zap : kind === 'timing' ? Clock3 : Check
  return (
    <section data-od-id={'scene-' + kind} className="scene-stage">
      <h2>
        <i aria-hidden>
          <Icon size={16} />
        </i>
        {title}
        {tools}
      </h2>
      {children}
    </section>
  )
}
