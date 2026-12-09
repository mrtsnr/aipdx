/**
 * Every row the smoke page shows, in table order. The page starts with each of them not run, and
 * a row only changes once a step that declares its id has answered for it. A step that never
 * runs, throws, hangs or returns too few rows therefore leaves rows that cannot read as passed.
 */
export const CHECK_IDS = [
  'identity',
  'webkit-version',
  'ipc-custom-protocol',
  'css-supports',
  'markdown-highlight',
  'markdown-startup-languages',
  'markdown-lazy-language',
  'markdown-large-block',
  'markdown-first-highlight',
  'markdown-language-budgets',
  'markdown-2000-lines',
  'markdown-highlight-limit',
  'markdown-ready-once',
  'markdown-cancel',
  'markdown-reports',
  'markdown-long-block-fallback',
  'page-fetch',
  'page-xhr',
  'page-websocket',
  'page-eventsource',
  'page-import',
  'page-beacon',
  'page-image',
  'page-stylesheet',
  'page-font',
  'worker-fetch',
  'worker-xhr',
  'worker-websocket',
  'worker-eventsource',
  'worker-import',
  'inline-script',
  'inline-handler',
  'eval',
  'function-constructor',
  'sanitizer-mxss',
  'sanitizer-links',
  'virtual-list-fps',
  'worker-budget-restart',
  'window-open',
  'cross-origin-navigation',
] as const

export type CheckId = (typeof CHECK_IDS)[number]
