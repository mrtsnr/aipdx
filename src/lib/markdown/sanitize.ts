/**
 * The only way Markdown HTML reaches the page: worker output is cleaned here,
 * on the main thread, right before it is inserted with `{@html}`.
 *
 * Tags are an allow list of what markdown-it, its plugins and Shiki emit. An attribute stays only on the
 * elements its rule names, and only with the value the rule gives back, never the value it was
 * checked from. The exception is `is`, which DOMPurify empties instead of removing it.
 * Links keep a `#fragment` (in-page jump) or a normalized `https:` URL; anything else
 * loses its `href`, app addresses (`#/...`) among them. The only attribute that carries free text of
 * the source is `href`. The only form control is the closed check box of a task list.
 *
 * No image gets through: each becomes text that says what stood there, and the bytes of one that
 * may be shown are handed out next to the HTML. So nothing in the output can make the page load a
 * resource, and an image the hook missed would be missing, not requested.
 */
import DOMPurify, { type Config } from 'dompurify'
import { t } from '../i18n/messages'
import { classifyImage, type EmbeddedImage, type ImageVerdict } from './images'

const purifier = DOMPurify()

// Without a DOM, DOMPurify returns its input unchanged; refuse to run like that.
if (!purifier.isSupported) {
  throw new Error('Markdown sanitizer needs a DOM; refusing to load without one')
}

declare const sanitized: unique symbol

/** HTML that went through {@link sanitizeMarkdown}. */
export type SanitizedHtml = string & { readonly [sanitized]: true }

export interface SanitizedMarkdown {
  readonly html: SanitizedHtml
  /** The images that may be shown: the nth belongs to the nth `.markdown-image-embedded` in `html`. */
  readonly images: readonly EmbeddedImage[]
}

// Base for resolving link targets; relative ones resolve to the app scheme and are dropped.
const APP_BASE_URL = 'tauri://localhost'
// Schemes a link may keep. The hook decides; DOMPurify's own URL filter behind it is only a backstop.
const LINK_PROTOCOLS: readonly string[] = ['https:']
const FRAGMENT_PREFIX = '#'
// Addresses of the app's own pages; a link in a transcript must not lead to one.
const ROUTE_PREFIX = '#/'
// The URL parser drops these anywhere in an address: to the engine '#<tab>/settings' is '#/settings'.
const IGNORED_IN_URLS = /[\t\n\r]/gu

const ALLOWED_TAGS = [
  'a', 'blockquote', 'br', 'code', 'div', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'input',
  'label', 'li', 'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead',
  'tr', 'ul',
]

// Extra insurance: refused even if the allow list ever grows.
const FORBID_TAGS = [
  'style', 'link', 'meta', 'iframe', 'form', 'button', 'video', 'audio', 'source', 'track',
  'picture', 'svg', 'math', 'textarea', 'select', 'details', 'dialog', 'img', 'object', 'embed',
  'base', 'script', 'template', 'noscript',
]
const FORBID_ATTR = ['style', 'background', 'srcset', 'poster', 'action', 'ping']

// Whole class names of Shiki, the task list and alert plugins and the table and heading rules; anything else is dropped.
const ALLOWED_CLASSES = [
  /^shiki$/u,
  /^shiki-themes$/u,
  /^github-(?:light|dark)$/u,
  /^__shiki_[0-9a-z]+$/u,
  /^line$/u,
  /^task-list-(?:container|item|item-checkbox|item-label)$/u,
  /^markdown-alert(?:-(?:note|tip|important|warning|caution|title))?$/u,
  /^markdown-align-(?:left|center|right)$/u,
  /^markdown-table$/u,
  /^markdown-heading-[1-6]$/u,
]

const IMAGE_CLASS = 'markdown-image'
const EMBEDDED_IMAGE_CLASS = 'markdown-image-embedded'
/** Only on elements made here: in the worker's HTML these names would pass for a placeholder of ours. */
const PLACEHOLDER_CLASSES = [/^markdown-image(?:-embedded)?$/u]

const LIST_START = /^\d{1,9}$/u
const TAB_INDEX = 'tabindex'
/** In the tab order at its place in the page. */
const TAB_STOP = '0'
/** Elements that may scroll sideways, so the keyboard has to reach them. */
const SCROLLABLE_SELECTOR = 'pre, div.markdown-table'
const IMAGE = 'img'
const INPUT = 'input'
const TYPE = 'type'
const CHECKBOX = 'checkbox'
const DISABLED = 'disabled'

interface AttributeRule {
  /** The elements that may carry the attribute. */
  readonly elements: readonly string[]
  /** The value to write for a raw one, or null to drop the attribute. */
  readonly clean: (raw: string, element: Element) => string | null
}

// Every attribute the output may have. One without a rule here is dropped, except `is`: DOMPurify leaves it, emptied.
const ATTRIBUTE_RULES: ReadonlyMap<string, AttributeRule> = new Map([
  ['class', { elements: ALLOWED_TAGS, clean: allowedClasses }],
  ['href', { elements: ['a'], clean: safeHref }],
  ['start', { elements: ['ol'], clean: listStart }],
  [TAB_INDEX, { elements: ['pre', 'div'], clean: (raw) => (raw === TAB_STOP ? TAB_STOP : null) }],
  [TYPE, { elements: [INPUT], clean: (raw) => (raw === CHECKBOX ? CHECKBOX : null) }],
  ['checked', { elements: [INPUT], clean: () => '' }],
  [DISABLED, { elements: [INPUT], clean: () => '' }],
])

// Settings that match a DOMPurify default are written out, so a changed default cannot loosen them.
const CONFIG: Config = {
  ALLOWED_TAGS,
  ALLOWED_ATTR: [...ATTRIBUTE_RULES.keys()],
  FORBID_TAGS,
  FORBID_ATTR,
  ALLOWED_NAMESPACES: ['http://www.w3.org/1999/xhtml'],
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
  ALLOW_UNKNOWN_PROTOCOLS: false,
  SANITIZE_DOM: true,
  SAFE_FOR_XML: true,
  KEEP_CONTENT: true,
}

const placeholders = new WeakSet<Element>()
/** The images that may be shown, of the HTML being cleaned. */
let embeddedImages: EmbeddedImage[] = []

purifier.addHook('uponSanitizeAttribute', (element, event) => {
  const rule = ATTRIBUTE_RULES.get(event.attrName)
  const value = rule?.elements.includes(element.localName) === true ? rule.clean(event.attrValue, element) : null
  if (value === null) {
    event.keepAttr = false
  } else {
    event.attrValue = value
  }
})

purifier.addHook('uponSanitizeElement', (node, { tagName }) => {
  const element = node as Element
  // An input without exactly this type is a text field or a button to the engine.
  if (tagName === INPUT && element.getAttribute(TYPE) !== CHECKBOX) element.remove()
  // This runs before the tag is checked against the lists; the walk goes on with the placeholder.
  if (tagName === IMAGE) element.replaceWith(imagePlaceholder(element))
})

// What the page relies on is written here, whatever the worker sent.
purifier.addHook('afterSanitizeAttributes', (element) => {
  if (element.matches(SCROLLABLE_SELECTOR)) {
    element.setAttribute(TAB_INDEX, TAB_STOP)
  } else {
    element.removeAttribute(TAB_INDEX)
  }
  if (element.localName === INPUT) element.setAttribute(DISABLED, '')
})

/** Cleans untrusted Markdown HTML for `{@html}` and collects the images that may be shown. */
export function sanitizeMarkdown(html: string): SanitizedMarkdown {
  embeddedImages = []
  const cleaned = purifier.sanitize(html, CONFIG) as SanitizedHtml
  return { html: cleaned, images: embeddedImages }
}

/** Only the HTML of {@link sanitizeMarkdown}. */
export function sanitizeMarkdownHtml(html: string): SanitizedHtml {
  return sanitizeMarkdown(html).html
}

/** A copy of the settings passed to DOMPurify, so tests can pin every list in them. */
export function sanitizerConfig(): Config {
  return structuredClone(CONFIG)
}

/** What the attribute hook keeps, as text, so tests can pin it too. */
export function sanitizerRules(): {
  classPatterns: string[]
  placeholderClassPatterns: string[]
  linkProtocols: string[]
  attributeElements: Record<string, string[]>
} {
  return {
    classPatterns: ALLOWED_CLASSES.map(String),
    placeholderClassPatterns: PLACEHOLDER_CLASSES.map(String),
    linkProtocols: [...LINK_PROTOCOLS],
    attributeElements: Object.fromEntries([...ATTRIBUTE_RULES].map(([name, { elements }]) => [name, [...elements]])),
  }
}

/** The `#fragment` as the engine reads it, or the normalized URL of an `https:` address without a user name; otherwise null. */
function safeHref(raw: string): string | null {
  // Checked before normalizing: resolving '#a' against the base yields a tauri: URL.
  const fragment = raw.replace(IGNORED_IN_URLS, '')
  if (fragment.startsWith(ROUTE_PREFIX)) return null
  if (fragment.startsWith(FRAGMENT_PREFIX)) return fragment
  let url: URL
  try {
    url = new URL(raw, APP_BASE_URL)
  } catch {
    return null
  }
  const hasUserInfo = url.username !== '' || url.password !== ''
  return LINK_PROTOCOLS.includes(url.protocol) && !hasUserInfo ? url.href : null
}

function allowedClasses(raw: string, element: Element): string | null {
  const patterns = placeholders.has(element) ? PLACEHOLDER_CLASSES : ALLOWED_CLASSES
  const kept = raw.split(/\s+/u).filter((name) => patterns.some((pattern) => pattern.test(name)))
  return kept.length > 0 ? kept.join(' ') : null
}

function listStart(raw: string): string | null {
  return LIST_START.test(raw) ? String(Number(raw)) : null
}

/** The text that stands for an image; nothing of its address but the host is in it. */
function imagePlaceholder(image: Element): Element {
  const verdict = classifyImage(image.getAttribute('src') ?? '')
  const placeholder = image.ownerDocument.createElement('span')
  placeholder.className = IMAGE_CLASS
  if (verdict.kind === 'embedded') {
    placeholder.classList.add(EMBEDDED_IMAGE_CLASS)
    if (!isInTemplate(image)) embeddedImages.push(verdict.image)
  }
  const status = imageStatus(verdict)
  const description = image.getAttribute('alt')?.trim() ?? ''
  placeholder.textContent = description === '' ? status : t('markdown.image.described', { status, description })
  placeholders.add(placeholder)
  return placeholder
}

/** DOMPurify also walks the content of a template it has removed; what stands there is not in the output. */
function isInTemplate(element: Element): boolean {
  return element.getRootNode().nodeType === Node.DOCUMENT_FRAGMENT_NODE
}

function imageStatus(verdict: ImageVerdict): string {
  switch (verdict.kind) {
    case 'embedded':
      return t('markdown.image.embedded')
    case 'remote':
      return t('markdown.image.remote', { host: verdict.host })
    case 'unsupported':
      return t('markdown.image.unsupported')
    case 'outside':
      return t('markdown.image.outside')
  }
}
