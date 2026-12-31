// The window and light follow the appearance selected in the desktop app.
export function LivingRoom() {
  return (
    <svg
      viewBox="0 0 332 151"
      fill="none"
      className="living-room"
      aria-hidden="true"
      strokeLinejoin="round"
      strokeLinecap="round"
    >
      <defs>
        <linearGradient id="daylight" x1="0" x2="0" y1="0" y2="1">
          <stop stopColor="var(--sky)" />
          <stop offset="1" stopColor="var(--cloud)" />
        </linearGradient>
        <linearGradient id="upholstery" x1="0" x2=".5" y1=".18" y2="1">
          <stop stopColor="#a0c6b7" />
          <stop offset="1" stopColor="#5a9283" />
        </linearGradient>
        <radialGradient id="lamp-ray">
          <stop stopColor="#f8c56b" stopOpacity=".55" />
          <stop offset="1" stopColor="#f7c367" stopOpacity="0" />
        </radialGradient>
        <clipPath id="pane">
          <rect x="147" y="8" width="116" height="105" rx="6" />
        </clipPath>
      </defs>
      <path d="M9 137h314" stroke="var(--floor)" strokeWidth="1" />
      <ellipse cx="162" cy="138" rx="146" ry="6" fill="var(--floor)" opacity=".32" />
      <g clipPath="url(#pane)">
        <path fill="url(#daylight)" d="M147 8h116v105H147z" />
        <circle fill="var(--sun)" r="12" cx="231" cy="32" />
        <path d="M220 38a12 12 0 0 0 16-17 12 12 0 0 0-16 17" className="moon-mask" fill="var(--sky)" />
        <g fill="#fff" className="sky-stars">
          <circle cx="174" cy="29" r="1.2" />
          <circle cx="252" cy="53" r="1.2" />
          <path d="m198 17 .7 3.1 3 .9-3 .8-.7 3-.8-3-3-.8 3-.9Z" />
        </g>
        <path d="M141 63q19-11 48 2 17 9 36 0 17-11 42-14v62H141" fill="#94b9b2" opacity=".48" />
        <path d="M134 94q45-30 77-15 39 10 56-8v44H134" fill="#598982" opacity=".59" />
        <path d="M186 6v104m38-104v104m-78-60h119" stroke="var(--paper)" strokeWidth="3.4" />
      </g>
      <rect x="145" y="6" width="120" height="109" rx="7" stroke="var(--floor)" strokeWidth="1.2" />
      <path d="M271 6v111c-13-12-1-38-9-52l-9-1 1-59" fill="var(--drape)" />
      <path d="M255 65h10m-7-5 1-50m4 59 4 40" stroke="var(--floor)" />
      <path d="M138 113h137" stroke="var(--floor)" strokeWidth="3" />
      <rect x="83" y="26" width="36" height="44" rx="2" fill="#eee3ce" stroke="#b19e85" />
      <rect x="86" y="29" width="30" height="38" fill="#fbf8f0" />
      <circle cx="104" cy="43" r="7" fill="#eca960" />
      <path d="M91 60V52q8-10 12-2l9 10" fill="#7ca596" />
      <path d="M91 61q7-10 20-12v12" fill="#48786d" />
      <g stroke="#3d5e53" strokeWidth="1.45">
        <path d="M43 119q1-27-12-40m13 34q-2-26 8-44m-8 45q4-12 14-17" />
      </g>
      <path
        d="M36 85Q17 88 18 71q14 1 18 14M48 80q-2-20 15-24-1 17-15 24M46 99q5-19 22-15-3 12-22 15"
        fill="#588d77"
      />
      <path
        d="M41 102Q19 101 15 88q17-1 26 14M44 90Q33 75 40 64q11 10 4 26m7 16q20 2 19-12-13 2-19 12"
        fill="#89b29b"
      />
      <path d="M28 109h31l-4 25q-12 4-23 0z" fill="#dba577" />
      <path d="M28 109h31v5H28z" fill="#edbf93" />
      <path d="M80 126v10m139-10v10" stroke="#695f50" strokeWidth="5" />
      <rect x="74" y="79" width="152" height="48" rx="13" fill="url(#upholstery)" stroke="#548b7b" />
      <path d="M150 81v30" stroke="#568776" strokeWidth="1.4" />
      <rect x="70" y="107" width="161" height="22" rx="7" fill="#548e7d" stroke="#437565" />
      <rect x="81" y="106" width="139" height="11" rx="5.5" fill="#b0cfc3" />
      <rect x="65" y="98" width="19" height="32" rx="7" fill="#7dae9f" stroke="#508270" />
      <rect x="217" y="98" width="18" height="32" rx="7" fill="#7dae9f" stroke="#508270" />
      <rect
        x="88"
        y="87"
        width="24"
        height="22"
        rx="4"
        transform="rotate(-13 88 87)"
        fill="#faf1d6"
        stroke="#b5baa5"
      />
      <path d="m98 86 10 16m-6-17 10 16" stroke="#d6b383" />
      <path d="M187 84q14 4 26 4l-4 21q-13-4-28-4Z" fill="#eca560" />
      <path d="m189 92 14 11m-6-10 7 5" stroke="#f8d4a5" strokeWidth="1.4" />
      <path
        d="M275 132V42q0-16-17-16h-15q-12 0-12 10v16"
        transform="translate(23 0)"
        stroke="#556960"
        strokeWidth="2.5"
      />
      <path d="M285 136h25q-1-6-13-6t-12 6" fill="#556960" />
      <circle cx="254" cy="64" r="43" fill="url(#lamp-ray)" />
      <path d="M235 61q0-18 19-18t19 18Z" fill="#e6a660" stroke="#d79b59" />
      <ellipse cx="254" cy="61" rx="19" ry="3.5" fill="#ffdf99" />
      <ellipse cx="254" cy="62" rx="6" ry="4" fill="#fff5d2" />
      <path d="M248 134v-16h30v16" stroke="#916e50" strokeWidth="3" />
      <rect x="241" y="114" width="44" height="5.5" rx="2.75" fill="#c9976c" />
      <rect x="253" y="96" width="20" height="18" rx="6" fill="#f2f3ec" stroke="#9ca9a3" />
      <ellipse cx="263" cy="99" rx="8" ry="1.7" fill="#5d786d" stroke="#11b28c" strokeWidth="1.4" />
      <path d="M258 89q5-4 10 0m-13-4q8-7 16 0" stroke="var(--green)" strokeWidth="1.4" />
      <path d="m123 126-3 12m77-12 3 12" stroke="#986944" strokeWidth="3.5" />
      <rect x="112" y="119" width="94" height="7" rx="3.5" fill="#daaa78" stroke="#b18f66" />
      <path d="M162 116h29m-25-4h22" stroke="#f6e8d7" strokeWidth="4" />
      <path d="M162 114h29m-25-4h22" stroke="#527568" strokeWidth="2" />
      <path d="M130 108h12v7q0 4-6 4t-6-4Z" fill="#f4f1e4" stroke="#b0b2a4" />
      <path d="M143 110q7 0 0 5" stroke="#efeee5" strokeWidth="2" />
    </svg>
  )
}
