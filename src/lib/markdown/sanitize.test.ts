import { describe, expect, it } from 'vitest'
import { sanitizeMarkdownHtml } from './sanitize'

const ALLOWED_TAGS = new Set([
  'a', 'blockquote', 'br', 'code', 'div', 'em', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'hr', 'input',
  'label', 'li', 'ol', 'p', 'pre', 's', 'span', 'strong', 'table', 'tbody', 'td', 'th', 'thead',
  'tr', 'ul',
])
const IMAGE_CLASS = 'markdown-image'
const OUTSIDE_IMAGE = '<span class="markdown-image">Image not shown: it is not part of the transcript</span>'
const ALLOWED_ATTRIBUTES = new Set(['class', 'href', 'start', 'tabindex', 'type', 'checked', 'disabled'])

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

/** Sanitizes and checks that the result is inert and stays as it is when parsed or cleaned again. */
function clean(html: string): string {
  const output = sanitizeMarkdownHtml(html)
  expectInert(output)
  const reparsed = document.createElement('div')
  reparsed.innerHTML = output
  expect(reparsed.innerHTML).toBe(output)
  // The text in place of an image loses its class then: only an element made while cleaning may carry it.
  if (!output.includes(IMAGE_CLASS)) expect(sanitizeMarkdownHtml(output)).toBe(output)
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
  it('puts text in place of a remote image so it cannot be fetched', () => {
    const output = clean('<p>before<img src="https://tracker.example/pixel.png" alt="pixel">after</p>')
    expect(output).toBe('<p>before<span class="markdown-image">Remote image blocked: tracker.example: pixel</span>after</p>')
    const fragment = parse(output)
    expect(fragment.querySelectorAll('img, [src], [srcset]')).toHaveLength(0)
  })
})

describe('sanitizeMarkdownHtml: DOM clobbering', () => {
  it('drops id and name so content cannot shadow document or window properties', () => {
    const output = clean(
      '<a id="cookie" name="cookie">a</a><form name="getElementById"></form><img name="body"><p id="location">x</p>',
    )
    expect(output).toBe(`<a>a</a>${OUTSIDE_IMAGE}<p>x</p>`)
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
    expect(clean('<a href="#a/b">x</a>')).toBe('<a href="#a/b">x</a>')
  })

  // The router reads these as an address of the app; the engine drops tabs and line breaks from an address.
  it.each(['#/session/1', '#/', ' #/settings', '#&Tab;/settings', '&#10;#&NewLine;/settings', '&num;&sol;settings'])(
    'drops the app address "%s" but keeps the text',
    (href) => {
      expect(clean(`<a href="${href}">x</a>`)).toBe('<a>x</a>')
    },
  )

  it('writes a #fragment without the tabs and line breaks the engine ignores', () => {
    expect(clean('<a href="#a&Tab;b&NewLine;c">x</a>')).toBe('<a href="#abc">x</a>')
  })

  it.each(['https://user@example.com/', 'https://user:pass@example.com/', 'https://example.com:x@evil.example/'])(
    'drops the href of an address with a user name: %s',
    (href) => {
      expect(clean(`<a href="${href}">x</a>`)).toBe('<a>x</a>')
    },
  )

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
    expect(clean(`<a href="${href}" title="t">x</a>`)).toBe('<a>x</a>')
  })
})

describe('sanitizeMarkdownHtml: each attribute on its own element', () => {
  // [attribute, the element that may carry it, value given, value written]
  const kept: [string, string, string, string][] = [
    ['class', 'p', ' line \t app-shell shiki ', 'line shiki'],
    ['href', 'a', 'https://EXAMPLE.com', 'https://example.com/'],
    ['start', 'ol', '3', '3'],
    ['start', 'ol', ' 007 ', '7'],
    ['start', 'ol', '999999999', '999999999'],
    ['tabindex', 'pre', '0', '0'],
    ['class', 'label', 'task-list-item-label x', 'task-list-item-label'],
  ]

  it.each(kept)('keeps %s on %s: "%s" is written as "%s"', (name, tag, raw, written) => {
    expect(clean(`<${tag} ${name}="${raw}">x</${tag}>`)).toBe(`<${tag} ${name}="${written}">x</${tag}>`)
  })

  const owners: [string, string, string[]][] = [
    ['href', 'https://example.com/', ['a']],
    ['start', '3', ['ol']],
    ['tabindex', '0', ['pre']],
    ['type', 'checkbox', ['input']],
    ['checked', 'checked', ['input']],
    ['disabled', 'disabled', ['input']],
  ]
  // Table parts lose their tags outside a table, so they are tried inside one.
  const inTable = (part: string) => `<table>${part}</table>`

  it.each(owners)('drops %s from every other element', (name, value, elements) => {
    for (const tag of ALLOWED_TAGS) {
      if (elements.includes(tag)) continue
      const type = tag === 'input' ? ' type="checkbox"' : ''
      const element = `<${tag}${type} ${name}="${value}"></${tag}>`
      const output = clean(['tbody', 'td', 'th', 'thead', 'tr'].includes(tag) ? inTable(element) : element)
      expect(parse(output).querySelector(tag), tag).not.toBeNull()
      expect(parse(output).querySelector(`[${name}]:not(pre)`), tag).toBeNull()
    }
  })

  it.each([
    ['start', 'ol', ['', '-1', '1.5', '1e3', '0x10', '3 4', '1234567890', 'a', '&#x663;']],
    ['class', 'p', ['', ' ', 'app-shell', 'SHIKI']],
    ['href', 'a', ['', 'x', 'javascript:alert(1)']],
  ])('drops %s on %s when its value is not valid', (name, tag, values) => {
    for (const value of values) expect(clean(`<${tag} ${name}="${value}">x</${tag}>`), value).toBe(`<${tag}>x</${tag}>`)
  })

  // Free text belongs in text, not in a tooltip, a name or a hook for styles and scripts.
  it.each([
    'title', 'id', 'name', 'style', 'target', 'rel', 'download', 'role', 'for', 'type', 'src', 'srcset', 'alt',
    'lang', 'dir', 'hidden', 'accesskey', 'contenteditable', 'draggable', 'slot', 'part', 'nonce', 'popover',
    'data-x', 'aria-label', 'aria-hidden', 'onclick', 'ONCLICK', 'xlink:href', 'xml:base', 'xmlns',
  ])('drops %s from every element', (name) => {
    expect(clean(`<p ${name}="line">x</p><a ${name}="line">y</a><ol ${name}="line"></ol>`)).toBe(
      '<p>x</p><a>y</a><ol></ol>',
    )
  })

  it('empties "is", which DOMPurify keeps without a value so that serializing cannot bring the old one back', () => {
    expect(sanitizeMarkdownHtml('<p is="x-app">x</p>')).toBe('<p is="">x</p>')
  })

  it.each(['', ' tabindex="5"', ' tabindex="-1"', ' tabindex="x"', ' tabindex="0"', ' TABINDEX=" 0 "'])(
    'makes a code block a tab stop itself, given <pre%s>',
    (attribute) => {
      expect(clean(`<pre${attribute}>x</pre>`)).toBe('<pre tabindex="0">x</pre>')
    },
  )
})

describe('sanitizeMarkdownHtml: check boxes', () => {
  const CLOSED = '<input type="checkbox" disabled="">'

  it('closes a check box that the worker left open', () => {
    expect(clean('<input type="checkbox">')).toBe(CLOSED)
    expect(clean('<input type="checkbox" onchange="alert(1)" name="a" value="b" form="c" autofocus required>')).toBe(CLOSED)
  })

  it('writes checked and disabled without the value they came with', () => {
    expect(clean('<input type="checkbox" checked="evil" disabled="false">')).toBe('<input type="checkbox" checked="" disabled="">')
  })

  it.each([
    '', ' type=""', ' type="text"', ' type="image" src="https://evil.example/x"', ' type="submit" formaction="x"',
    ' type="password"', ' type="file"', ' type="hidden"', ' type="radio"', ' type="CHECKBOX"', ' type=" checkbox"',
    ' type="checkbox&#0;"', ' type="text" type="checkbox"',
  ])('removes <input%s> and still cleans what follows', (attributes) => {
    expect(clean(`a<input${attributes}><img src="x" onerror="alert(1)"><b onclick="alert(1)">b</b>`)).toBe(`a${OUTSIDE_IMAGE}b`)
  })
})

describe('sanitizeMarkdownHtml: elements that scroll', () => {
  it('makes only the element around a table a tab stop', () => {
    expect(clean('<div class="markdown-table"><table></table></div>')).toBe(
      '<div class="markdown-table" tabindex="0"><table></table></div>',
    )
    expect(clean('<div tabindex="0">a</div><div class="markdown-alert" tabindex="0">b</div>')).toBe(
      '<div>a</div><div class="markdown-alert">b</div>',
    )
    expect(clean('<p class="markdown-table" tabindex="0">a</p>')).toBe('<p class="markdown-table">a</p>')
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

  it('keeps Shiki classes but no other class or style', () => {
    const html =
      '<pre class="shiki shiki-themes github-light github-dark __shiki_18d7xz app-shell" tabindex="0" style="color:red">' +
      '<code class="language-c++ hidden"><span class="line"><span class="__shiki_2zefwf">int</span></span></code></pre>'
    expect(clean(html)).toBe(
      '<pre class="shiki shiki-themes github-light github-dark __shiki_18d7xz" tabindex="0">' +
        '<code><span class="line"><span class="__shiki_2zefwf">int</span></span></code></pre>',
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
    'app-language-x', 'xlanguage-ts', 'language-ts/app', 'language-', 'language-ts!', 'language-ts',
    'task-list', 'task-list-', 'task-list-item-', 'xtask-list-item', 'task-list-container-x',
    'markdown-alert-', 'markdown-alert-danger', 'markdown-alertx', 'xmarkdown-alert', 'markdown-alert-note-x',
    'markdown-align-', 'markdown-align-justify', 'markdown-align-leftx', 'markdown-tables', 'xmarkdown-table',
    'markdown-heading-', 'markdown-heading-0', 'markdown-heading-7', 'markdown-heading-12', 'xmarkdown-heading-1',
    'markdown-image', 'markdown-image-embedded', 'markdown-images', 'markdown-target',
  ])('drops the class "%s"', (name) => {
    expect(clean(`<span class="${name}">x</span>`)).toBe('<span>x</span>')
    expect(clean(`<code class="${name} line">x</code>`)).toBe('<code class="line">x</code>')
  })
})
