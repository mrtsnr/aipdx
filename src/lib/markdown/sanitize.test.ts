import DOMPurify from 'dompurify'
import { describe, expect, it } from 'vitest'
import { sanitizeMarkdownHtml, sanitizerConfig } from './sanitize'

const ALLOWED_TAGS = new Set([
  'a', 'blockquote', 'br', 'code', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'li',
  'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead', 'tr', 'ul',
])
const ALLOWED_ATTRIBUTES = new Set(['class', 'href', 'start', 'title'])

function parse(html: string): DocumentFragment {
  const template = document.createElement('template')
  template.innerHTML = html
  return template.content
}

/** Everything a sanitized fragment may contain, checked on the re-parsed output. */
function expectInert(html: string): void {
  for (const element of parse(html).querySelectorAll('*')) {
    expect(ALLOWED_TAGS, element.outerHTML).toContain(element.localName)
    for (const attribute of element.attributes) {
      expect(ALLOWED_ATTRIBUTES, element.outerHTML).toContain(attribute.name)
    }
    const href = element.getAttribute('href')
    if (href !== null && !href.startsWith('#')) expect(new URL(href).protocol).toBe('https:')
  }
}

/** Sanitizes, checks the result is inert and stable when cleaned again (no mutation on re-parse). */
function clean(html: string): string {
  const output = sanitizeMarkdownHtml(html)
  expectInert(output)
  expect(sanitizeMarkdownHtml(output)).toBe(output)
  return output
}

describe('sanitizeMarkdownHtml: attack inputs', () => {
  const attacks: [string, string][] = [
    ['script element', '<p>a</p><script>alert(1)</script>'],
    ['onerror on img', '<img src="x" onerror="alert(1)">'],
    ['onclick on paragraph', '<p onclick="alert(1)">x</p>'],
    ['onclick on link', '<a href="#a" onclick="alert(1)">x</a>'],
    ['javascript: link', '<a href="javascript:alert(1)">x</a>'],
    ['mixed-case javascript: link', '<a href="JaVaScRiPt:alert(1)">x</a>'],
    ['javascript: with tab and entity', '<a href="java&#x09;script&colon;alert(1)">x</a>'],
    ['javascript: with leading space', '<a href=" javascript:alert(1)">x</a>'],
    ['data: link', '<a href="data:text/html,&lt;script&gt;alert(1)&lt;/script&gt;">x</a>'],
    ['vbscript: link', '<a href="vbscript:msgbox(1)">x</a>'],
    ['iframe', '<iframe src="https://evil.example/"></iframe>'],
    ['iframe srcdoc', '<iframe srcdoc="<script>alert(1)</script>"></iframe>'],
    ['object', '<object data="https://evil.example/x.swf"></object>'],
    ['embed', '<embed src="https://evil.example/x.swf">'],
    ['style element', '<style>@import url(https://evil.example/x.css);</style><p>a</p>'],
    ['style attribute', '<p style="background:url(https://evil.example/x.png)">a</p>'],
    ['svg script', '<svg><script>alert(1)</script></svg>'],
    ['svg onload', '<svg onload="alert(1)"><circle r="1"/></svg>'],
    ['svg foreignObject', '<svg><foreignObject><img src="x" onerror="alert(1)"></foreignObject></svg>'],
    ['svg xlink:href', '<svg><a xlink:href="javascript:alert(1)"><text>x</text></a></svg>'],
    ['math script', '<math><mtext><script>alert(1)</script></mtext></math>'],
    ['math href', '<math href="javascript:alert(1)"><mi>x</mi></math>'],
    ['base', '<base href="https://evil.example/"><a href="x">x</a>'],
    ['meta refresh', '<meta http-equiv="refresh" content="0;url=https://evil.example/">'],
    ['link stylesheet', '<link rel="stylesheet" href="https://evil.example/x.css">'],
    ['form with action', '<form action="https://evil.example/"><input name="q"></form>'],
    ['formaction', '<button formaction="https://evil.example/">x</button><input type="submit" formaction="javascript:alert(1)">'],
    ['background attribute', '<table background="https://evil.example/x.png"><tr><td>a</td></tr></table>'],
    ['ping attribute', '<a href="https://example.com/" ping="https://evil.example/">x</a>'],
    ['srcset', '<img srcset="https://evil.example/x.png 1x">'],
    ['video poster', '<video poster="https://evil.example/x.png"></video>'],
    ['audio source', '<audio><source src="https://evil.example/x.mp3"></audio>'],
    ['picture', '<picture><source srcset="https://evil.example/x.png"><img src="x"></picture>'],
    ['details toggle', '<details open ontoggle="alert(1)"><summary>x</summary></details>'],
    ['dialog', '<dialog open>x</dialog>'],
    ['textarea and select', '<textarea>x</textarea><select><option>x</option></select>'],
    ['data attribute', '<p data-x="1">a</p>'],
    ['aria attribute', '<p aria-label="x">a</p>'],
    ['nested noscript', '<noscript><p title="</noscript><img src=x onerror=alert(1)>"></noscript>'],
    ['template content', '<template><img src="x" onerror="alert(1)"></template>'],
    ['broken comment', '<!--><img src="x" onerror="alert(1)">-->'],
    ['comment closing in attribute', '<p title="--><img src=x onerror=alert(1)>">a</p>'],
    ['svg style mutation', '<svg></p><style><a id="</style><img src=1 onerror=alert(1)>">'],
    ['math mglyph mutation', '<math><mtext><table><mglyph><style><!--</style><img title="--&gt;&lt;img src=1 onerror=alert(1)&gt;">'],
    ['form math nesting', '<form><math><mtext></form><form><mglyph><style></math><img src onerror=alert(1)>'],
    ['textarea breakout', '<textarea><p title="</textarea><img src=x onerror=alert(1)>"></textarea>'],
  ]

  it.each(attacks)('%s leaves nothing active', (_name, attack) => {
    const output = clean(attack)
    expect(output).not.toMatch(/<(?:script|img|iframe|object|embed|style|svg|math|base|meta|link|form|button|input)\b/iu)
    expect(output).not.toMatch(/\son[a-z]+=/iu)
    expect(output).not.toMatch(/javascript:|vbscript:|data:text/iu)
  })

  it('keeps no resource URL anywhere in the output', () => {
    const output = clean(attacks.map(([, html]) => html).join(''))
    expect(output).not.toContain('evil.example')
  })
})

describe('sanitizeMarkdownHtml: remote images', () => {
  it('removes a remote image so it cannot be fetched', () => {
    const output = clean('<p>before<img src="https://tracker.example/pixel.png" alt="pixel">after</p>')
    expect(output).toBe('<p>beforeafter</p>')
    const fragment = parse(output)
    expect(fragment.querySelectorAll('img, [src], [srcset]')).toHaveLength(0)
  })
})

describe('sanitizeMarkdownHtml: DOM clobbering', () => {
  it('drops id and name so content cannot shadow document or window properties', () => {
    const output = clean(
      '<a id="cookie" name="cookie">a</a><form name="getElementById"></form><img name="body"><p id="location">x</p>',
    )
    expect(output).toBe('<a>a</a><p>x</p>')
    const host = document.createElement('div')
    host.innerHTML = output
    document.body.append(host)
    try {
      expect(typeof document.cookie).toBe('string')
      expect(typeof document.getElementById).toBe('function')
      expect(document.body).toBeInstanceOf(HTMLBodyElement)
      expect('location' in window && window.location instanceof Location).toBe(true)
    } finally {
      host.remove()
    }
  })
})

describe('sanitizer settings', () => {
  // Growing any of these lists is a security decision: change this test on purpose, never to make it pass.
  it('passes exactly these lists and switches to DOMPurify', () => {
    expect(sanitizerConfig()).toEqual({
      ALLOWED_TAGS: [
        'a', 'blockquote', 'br', 'code', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'li',
        'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead', 'tr', 'ul',
      ],
      ALLOWED_ATTR: ['class', 'href', 'start', 'title'],
      FORBID_TAGS: [
        'style', 'link', 'meta', 'iframe', 'form', 'button', 'video', 'audio', 'source', 'track',
        'picture', 'svg', 'math', 'textarea', 'select', 'details', 'dialog',
      ],
      FORBID_ATTR: ['style', 'background', 'srcset', 'poster', 'action', 'ping'],
      ALLOW_DATA_ATTR: false,
      ALLOW_ARIA_ATTR: false,
    })
  })

  it('hands out a copy, so the settings in use cannot be changed from outside', () => {
    sanitizerConfig().ALLOWED_TAGS?.push('iframe')
    expect(sanitizerConfig().ALLOWED_TAGS).not.toContain('iframe')
    expect(clean('<iframe src="https://evil.example/"></iframe><p>a</p>')).toBe('<p>a</p>')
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

describe('sanitizeMarkdownHtml: names the app uses', () => {
  // DOMPurify itself only drops ids that shadow a document or form property; these do not.
  it.each(['app', 'markdown', 'main', 'x'])('drops id and name "%s"', (name) => {
    expect(clean(`<p id="${name}">a</p><a name="${name}" href="#b">b</a><h2 id="${name}">c</h2>`)).toBe(
      '<p>a</p><a href="#b">b</a><h2>c</h2>',
    )
  })

  it('cannot shadow the element the app mounts on', () => {
    const mount = document.createElement('div')
    mount.id = 'app'
    const content = document.createElement('div')
    content.innerHTML = clean('<p id="app">fake</p><a name="app">fake</a>')
    document.body.append(mount, content)
    try {
      expect(document.getElementById('app')).toBe(mount)
      expect(document.querySelectorAll('#app, [name="app"]')).toHaveLength(1)
    } finally {
      mount.remove()
      content.remove()
    }
  })
})

describe('sanitizeMarkdownHtml: link targets', () => {
  it('drops target, rel and download so a link cannot open a new browsing context', () => {
    expect(
      clean('<a href="https://example.com/" target="_blank" rel="opener" download="x">x</a><a href="#a" target="_top">y</a>'),
    ).toBe('<a href="https://example.com/">x</a><a href="#a">y</a>')
  })
})

describe('sanitizeMarkdownHtml: links', () => {
  it('keeps a #fragment exactly as written', () => {
    expect(clean('<a href="#Section 2">x</a>')).toBe('<a href="#Section 2">x</a>')
    expect(clean('<a href="#/session/1">x</a>')).toBe('<a href="#/session/1">x</a>')
  })

  it('writes the normalized form of an https URL, not the raw value', () => {
    expect(clean('<a href="https://EXAMPLE.com/a b?q=1#f">x</a>')).toBe(
      '<a href="https://example.com/a%20b?q=1#f">x</a>',
    )
    expect(clean('<a href="https:example.com">x</a>')).toBe('<a href="https://example.com/">x</a>')
  })

  it.each([
    ['http', 'http://example.com/'],
    ['mailto', 'mailto:someone@example.com'],
    ['tel', 'tel:+100'],
    ['relative path', 'docs/readme.md'],
    ['root path', '/assets/index.js'],
    ['protocol-relative', '//evil.example/x'],
    ['app scheme', 'tauri://localhost/index.html'],
    ['file', 'file:///etc/passwd'],
    ['blob', 'blob:https://example.com/1'],
    ['unparsable', 'https://exa mple.com/'],
  ])('drops the href of a %s link but keeps the text', (_name, href) => {
    expect(clean(`<a href="${href}" title="t">x</a>`)).toBe('<a title="t">x</a>')
  })
})

describe('sanitizeMarkdownHtml: what markdown-it and Shiki emit', () => {
  it('keeps the Markdown structure', () => {
    const html =
      '<h2>T</h2><ol start="3"><li><strong>b</strong> <em>i</em> <s>s</s> <code>c</code></li></ol>' +
      '<blockquote><p>q<br></p></blockquote><hr><table><thead><tr><th>h</th></tr></thead>' +
      '<tbody><tr><td>d</td></tr></tbody></table><ul><li>u</li></ul>'
    expect(clean(html)).toBe(html)
  })

  it('keeps Shiki and language classes but no other class or style', () => {
    const html =
      '<pre class="shiki shiki-themes github-light github-dark __shiki_18d7xz app-shell" tabindex="0" style="color:red">' +
      '<code class="language-c++ hidden"><span class="line"><span class="__shiki_2zefwf">int</span></span></code></pre>'
    expect(clean(html)).toBe(
      '<pre class="shiki shiki-themes github-light github-dark __shiki_18d7xz">' +
        '<code class="language-c++"><span class="line"><span class="__shiki_2zefwf">int</span></span></code></pre>',
    )
  })

  it('drops a class attribute that has no allowed class left', () => {
    expect(clean('<p class="app-shell">x</p>')).toBe('<p>x</p>')
  })

  // Each allowed class shape must match the whole name: no prefix, no suffix.
  it.each([
    'xshiki', 'shikix', 'app-shiki', 'shiki-x',
    'xshiki-themes', 'shiki-themesx',
    'xgithub-light', 'github-lightx', 'app-github-dark', 'github-dark-x',
    'x__shiki_a1', '__shiki_a1-app', '__shiki_A1', '__shiki_',
    'xline', 'linex', 'app-line',
    'app-language-x', 'xlanguage-ts', 'language-ts/app', 'language-', 'language-ts!',
  ])('drops the class "%s"', (name) => {
    expect(clean(`<span class="${name}">x</span>`)).toBe('<span>x</span>')
    expect(clean(`<code class="${name} line">x</code>`)).toBe('<code class="line">x</code>')
  })
})
