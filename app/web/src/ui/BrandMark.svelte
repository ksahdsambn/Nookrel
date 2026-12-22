<script lang="ts">
  let {
    size = 32,
  }: {
    size?: number;
  } = $props();

  const uid = $props.id();
</script>

<svg
  xmlns="http://www.w3.org/2000/svg"
  width={size}
  height={size}
  viewBox="0 0 68 68"
  aria-hidden="true"
  focusable="false"
  style="flex-shrink: 0; display: block; border-radius: {Math.round(size * 0.24)}px; box-shadow: 0 4px 14px rgba(45, 212, 191, 0.28), inset 0 1px 0 rgba(255, 255, 255, 0.5);"
>
  <defs>
    <linearGradient id={`nk-brand-grad-${uid}`} x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#38bdf8" />
      <stop offset="100%" stop-color="#2dd4bf" />
    </linearGradient>
  </defs>
  <rect width="68" height="68" rx="16" fill={`url(#nk-brand-grad-${uid})`} />
  <rect
    x="0.75"
    y="0.75"
    width="66.5"
    height="66.5"
    rx="15.25"
    fill="none"
    stroke="#ffffff"
    stroke-opacity="0.32"
    stroke-width="1.5"
  />
  <path d="M21 49V19h8l18 22V19h8v30h-8L29 27v22h-8z" fill="#0b1220" />
</svg>
