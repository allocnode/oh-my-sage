export function HostArt({ local = false }: { local?: boolean }) {
  return (
    <svg
      className="host-art"
      width="120"
      height="76"
      viewBox="0 0 120 76"
      aria-hidden
      fill="none"
      strokeLinecap="round"
    >
      <ellipse cx={local ? 59 : 50} cy="67" rx={local ? 55 : 41} ry="4" fill="#7b938a" opacity=".15" />
      {local ? (
        <>
          <path d="m43 64 3-16h15l3 16" fill="#a5b2b6" />
          <path d="M35 65h37" stroke="#c2cdd0" strokeWidth="3" />
          <rect x="8" y="4" width="91" height="55" rx="5" fill="#b5bfc2" stroke="#9ca7a7" />
          <rect x="9" y="4" width="89" height="51" rx="4" fill="#394443" />
          <rect x="12" y="7" width="83" height="45" rx="2" fill="#bcdfd6" />
          <circle cx="75" cy="20" r="7" fill="#fef0ca" />
          <path d="M12 43q10-23 34-14t49-10v33H12" fill="#72ae9e" />
          <path d="M12 43q15 3 32-3t51-2v14H12" fill="#498c7a" />
          <path d="M17 63h48l4 5H13Z" fill="#ecefed" stroke="#b6bfbd" />
          <rect x="79" y="31" width="24" height="36" rx="4" fill="#e1e8e5" stroke="#99a3a3" />
          <rect x="80" y="31" width="17" height="36" rx="3" fill="#f3f6f4" />
          <circle cx="88" cy="40" r="3" fill="#455457" />
          <path d="M85 58h6m-6 3h6" stroke="#aab6b8" />
          <circle cx="88" cy="49" r="1.3" fill="#2d9c78" />
        </>
      ) : (
        <>
          <path d="m15 16 19-9h46l9 8v43l-17 9H20l-5-4Z" fill="#c8d3d4" stroke="#a7b3b4" />
          <path d="M70 17 88 14v44l-18 8" fill="#a3b3b6" />
          <rect x="14" y="14" width="60" height="53" rx="6" fill="#edf2f1" stroke="#a5b3b3" />
          <rect x="19" y="19" width="39" height="43" rx="4" fill="#4a5758" />
          {[21, 39].map((x) => (
            <g key={x}>
              <rect x={x} y="21" width="16" height="39" rx="2" fill="#617071" />
              <rect x={x + 2} y="24" width="12" height="3" rx="1.5" fill="#384443" />
              <path d={'M' + (x + 5) + ' 54h6'} stroke="#7be0b1" strokeWidth="1.8" />
            </g>
          ))}
          <circle cx="66" cy="53" r="3.5" stroke="#acb9ba" strokeWidth="1.6" />
          {[23, 29, 35].map((y) => (
            <circle key={y} cx="66" cy={y} r="1.7" fill="#10a37f" />
          ))}
          <circle cx="99" cy="45" r="3" fill="var(--green)" />
          <path d="M93 38q6-6 13 0m-17-5q10-10 21 0m-25-5q14-14 29 0" stroke="var(--green)" strokeWidth="2" />
        </>
      )}
    </svg>
  )
}
