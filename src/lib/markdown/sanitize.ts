/**
 * The only way Markdown HTML reaches the page: worker output is cleaned here,
 * on the main thread, right before it is inserted with `{@html}`.
 *
 * Tags and attributes are an allow list of what markdown-it and Shiki emit.
 * Links keep a raw `#fragment` (in-page jump, never routed) or a normalized
 * `https:` URL; anything else loses its `href`. Images are not allowed yet, so
 * nothing in the output can make the page load a resource.
 */
import DOMPurify, { type Config, type UponSanitizeAttributeHookEvent } from 'dompurify'

const purifier = DOMPurify()

// Without a DOM, DOMPurify returns its input unchanged; refuse to run like that.
if (!purifier.isSupported) {
  throw new Error('Markdown sanitizer needs a DOM; refusing to load without one')
}

declare const sanitized: unique symbol

/** HTML that went through {@link sanitizeMarkdownHtml}. */
export type SanitizedHtml = string & { readonly [sanitized]: true }

// Base for resolving link targets; relative ones resolve to the app scheme and are dropped.
const APP_BASE_URL = 'tauri://localhost'
// Schemes a link may keep. The hook decides; DOMPurify's own URL filter behind it is only a backstop.
const LINK_PROTOCOLS: readonly string[] = ['https:']
const FRAGMENT_PREFIX = '#'

const ALLOWED_TAGS = [
  'a', 'blockquote', 'br', 'code', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'li',
  'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead', 'tr', 'ul',
]

// Extra insurance: refused even if the allow list ever grows.
const FORBID_TAGS = [
  'style', 'link', 'meta', 'iframe', 'form', 'button', 'video', 'audio', 'source', 'track',
  'picture', 'svg', 'math', 'textarea', 'select', 'details', 'dialog',
]
const FORBID_ATTR = ['style', 'background', 'srcset', 'poster', 'action', 'ping']

// Classes that Shiki and markdown-it put on code blocks; anything else is dropped.
const ALLOWED_CLASSES = [
  /^shiki$/u,
  /^shiki-themes$/u,
  /^github-(?:light|dark)$/u,
  /^__shiki_[0-9a-z]+$/u,
  /^line$/u,
  /^language-[\w#+.-]+$/u,
]

const CONFIG: Config = {
  ALLOWED_TAGS,
  ALLOWED_ATTR: ['class', 'href', 'start', 'title'],
  FORBID_TAGS,
  FORBID_ATTR,
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
}

purifier.addHook('uponSanitizeAttribute', (_node, event) => {
  if (event.attrName === 'href') keepValue(event, safeHref(event.attrValue))
  if (event.attrName === 'class') keepValue(event, allowedClasses(event.attrValue))
})

/** Cleans untrusted Markdown HTML for `{@html}`. */
export function sanitizeMarkdownHtml(html: string): SanitizedHtml {
  return purifier.sanitize(html, CONFIG) as SanitizedHtml
}

/** A copy of the settings passed to DOMPurify, so tests can pin every list in them. */
export function sanitizerConfig(): Config {
  return structuredClone(CONFIG)
}

/** The class patterns and link schemes the hook keeps, as text, so tests can pin them too. */
export function sanitizerRules(): { classPatterns: string[]; linkProtocols: string[] } {
  return { classPatterns: ALLOWED_CLASSES.map(String), linkProtocols: [...LINK_PROTOCOLS] }
}

function keepValue(event: UponSanitizeAttributeHookEvent, value: string | null): void {
  if (value === null) {
    event.keepAttr = false
  } else {
    event.attrValue = value
  }
}

/** Raw `#fragment`, or the normalized URL when it is `https:`; otherwise null. */
function safeHref(raw: string): string | null {
  // Checked before normalizing: resolving '#a' against the base yields a tauri: URL.
  if (raw.startsWith(FRAGMENT_PREFIX)) return raw
  let url: URL
  try {
    url = new URL(raw, APP_BASE_URL)
  } catch {
    return null
  }
  return LINK_PROTOCOLS.includes(url.protocol) ? url.href : null
}

function allowedClasses(raw: string): string | null {
  const kept = raw.split(/\s+/u).filter((name) => ALLOWED_CLASSES.some((pattern) => pattern.test(name)))
  return kept.length > 0 ? kept.join(' ') : null
}
