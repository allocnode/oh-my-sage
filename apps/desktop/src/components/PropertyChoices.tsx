export function PropertyChoices({
  labels,
  label,
  selected,
  change,
}: {
  label: string
  labels: string[]
  selected: number
  change: (index: number) => void
}) {
  return (
    <div role="group" aria-label={label} className="property-chips">
      {labels.map((item, i) => (
        <button key={i} type="button" aria-pressed={i === selected} onClick={() => change(i)}>
          {item}
        </button>
      ))}
    </div>
  )
}
