import DOMPurify, {
  type Config,
  type DOMPurify as Purifier,
  type UponSanitizeAttributeHook,
  type UponSanitizeAttributeHookEvent,
} from 'dompurify'
import { describe, expect, it, vi } from 'vitest'
import { sanitizeMarkdownHtml, sanitizerConfig, sanitizerRules } from './sanitize'

// What the sanitizer hands its DOMPurify instance: the settings of every call and the attribute hook.
const seen = vi.hoisted(() => ({ configs: [] as unknown[], attributeHooks: [] as UponSanitizeAttributeHook[] }))

vi.mock('dompurify', async (importOriginal) => {
  const actual = await importOriginal<typeof import('dompurify')>()
  const recordingPurifier = (root?: Parameters<Purifier>[0]): Purifier => {
    const purifier = actual.default(root)
    const sanitize = purifier.sanitize
    const addHook = purifier.addHook
    purifier.sanitize = ((dirty: string, config: Config) => {
      seen.configs.push(structuredClone(config))
      return sanitize(dirty, config)
    }) as Purifier['sanitize']
    purifier.addHook = ((entryPoint: 'uponSanitizeAttribute', hook: UponSanitizeAttributeHook) => {
      if (entryPoint === 'uponSanitizeAttribute') seen.attributeHooks.push(hook)
      addHook(entryPoint, hook)
    }) as Purifier['addHook']
    return purifier
  }
  return { ...actual, default: recordingPurifier }
})

const EXPECTED_CONFIG = {
  ALLOWED_TAGS: [
    'a', 'blockquote', 'br', 'code', 'div', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'input',
    'label', 'li', 'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead',
    'tr', 'ul',
  ],
  ALLOWED_ATTR: ['class', 'href', 'start', 'tabindex', 'type', 'checked', 'disabled'],
  FORBID_TAGS: [
    'style', 'link', 'meta', 'iframe', 'form', 'button', 'video', 'audio', 'source', 'track',
    'picture', 'svg', 'math', 'textarea', 'select', 'details', 'dialog', 'img', 'object', 'embed',
    'base', 'script', 'template', 'noscript',
  ],
  FORBID_ATTR: ['style', 'background', 'srcset', 'poster', 'action', 'ping'],
  ALLOWED_NAMESPACES: ['http://www.w3.org/1999/xhtml'],
  ALLOW_DATA_ATTR: false,
  ALLOW_ARIA_ATTR: false,
  ALLOW_UNKNOWN_PROTOCOLS: false,
  SANITIZE_DOM: true,
  SAFE_FOR_XML: true,
  KEEP_CONTENT: true,
}

function parse(html: string): DocumentFragment {
  const template = document.createElement('template')
  template.innerHTML = html
  return template.content
}

/** The href the sanitizer's own hook keeps, without DOMPurify's URL filter behind it; null if dropped. */
function hrefKeptByHook(raw: string): string | null {
  expect(seen.attributeHooks).toHaveLength(1)
  const event: UponSanitizeAttributeHookEvent = {
    attrName: 'href',
    attrValue: raw,
    keepAttr: true,
    allowedAttributes: {},
    forceKeepAttr: undefined,
  }
  seen.attributeHooks[0].call(DOMPurify, document.createElement('a'), event, sanitizerConfig())
  return event.keepAttr ? event.attrValue : null
}

// Growing any of these lists is a security decision: change these tests on purpose, never to make them pass.
describe('sanitizer settings', () => {
  it('passes exactly these lists and switches to DOMPurify at every call', () => {
    sanitizeMarkdownHtml('<p>a</p>')
    expect(seen.configs.at(-1)).toEqual(EXPECTED_CONFIG)
    expect(sanitizerConfig()).toEqual(EXPECTED_CONFIG)
  })

  it('keeps exactly these class patterns, link schemes and elements of each attribute', () => {
    expect(sanitizerRules()).toEqual({
      classPatterns: [
        '/^shiki$/u',
        '/^shiki-themes$/u',
        '/^github-(?:light|dark)$/u',
        '/^__shiki_[0-9a-z]+$/u',
        '/^line$/u',
        '/^task-list-(?:container|item|item-checkbox|item-label)$/u',
        '/^markdown-alert(?:-(?:note|tip|important|warning|caution|title))?$/u',
        '/^markdown-align-(?:left|center|right)$/u',
        '/^markdown-table$/u',
        '/^markdown-heading-[1-6]$/u',
      ],
      placeholderClassPatterns: ['/^markdown-image(?:-embedded)?$/u'],
      linkProtocols: ['https:'],
      attributeElements: {
        class: EXPECTED_CONFIG.ALLOWED_TAGS,
        href: ['a'],
        start: ['ol'],
        tabindex: ['pre', 'div'],
        type: ['input'],
        checked: ['input'],
        disabled: ['input'],
      },
    })
  })

  it('hands out copies, so the settings in use cannot be changed from outside', () => {
    sanitizerConfig().ALLOWED_TAGS?.push('iframe')
    sanitizerRules().linkProtocols.push('tauri:')
    sanitizerRules().attributeElements.href.push('p')
    expect(sanitizerConfig().ALLOWED_TAGS).not.toContain('iframe')
    expect(sanitizerRules().linkProtocols).toEqual(['https:'])
    expect(sanitizerRules().attributeElements.href).toEqual(['a'])
    expect(sanitizeMarkdownHtml('<iframe src="https://evil.example/"></iframe><p>a</p>')).toBe('<p>a</p>')
  })

  it('keeps the forbid lists effective when the allow lists grow', () => {
    const config = sanitizerConfig()
    const forbiddenTags = config.FORBID_TAGS ?? []
    const forbiddenAttributes = config.FORBID_ATTR ?? []
    const grown = {
      ...config,
      ALLOWED_TAGS: [...(config.ALLOWED_TAGS ?? []), ...forbiddenTags],
      ALLOWED_ATTR: [...(config.ALLOWED_ATTR ?? []), ...forbiddenAttributes],
    }
    const html =
      forbiddenTags.map((tag) => `<${tag}>x</${tag}>`).join('') +
      `<p ${forbiddenAttributes.map((name) => `${name}="https://evil.example/"`).join(' ')}>a</p>`
    const output = DOMPurify().sanitize(html, grown)
    const fragment = parse(output)
    expect(fragment.querySelectorAll(forbiddenTags.join(','))).toHaveLength(0)
    for (const name of forbiddenAttributes) expect(fragment.querySelector(`[${name}]`)).toBeNull()
  })
})

describe('the settings on their own', () => {
  // Should the hook ever miss an image, it has to be gone, not requested.
  it('let no image through without the hook that replaces it', () => {
    const output = DOMPurify().sanitize('a<img src="https://evil.example/x" srcset="https://evil.example/y 2x" alt="b">c', sanitizerConfig())
    expect(output).toBe('ac')
  })
})

describe('the link rule on its own', () => {
  // DOMPurify drops some of these schemes by itself; the hook must not rely on that.
  it.each([
    'tauri://localhost/index.html',
    'tauri:x',
    'asset://localhost/x',
    'ipc://localhost/x',
    'file:///etc/passwd',
    'blob:https://example.com/1',
    'http://example.com/',
    'mailto:someone@example.com',
    'javascript:alert(1)',
    'data:text/html,x',
    'ftp://example.com/',
    'about:blank',
    '//evil.example/x',
    '/assets/index.js',
    'docs/readme.md',
    '#/settings',
    '#/',
    '#\t/settings',
    '\n#\r\n/settings',
    'https://user@example.com/',
    'https://user:pass@example.com/',
    'https://:pass@example.com/',
  ])('drops %s', (href) => {
    expect(hrefKeptByHook(href)).toBeNull()
  })

  it('keeps a #fragment and the normalized form of an https URL', () => {
    expect(hrefKeptByHook('#Section 2')).toBe('#Section 2')
    expect(hrefKeptByHook('https://EXAMPLE.com/a b')).toBe('https://example.com/a%20b')
  })
})
