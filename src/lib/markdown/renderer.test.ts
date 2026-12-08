import { beforeAll, describe, expect, it } from 'vitest'
import { createShikiHighlighter, type CodeHighlighter } from './highlighter'
import { isLanguageName, MAX_LANGUAGES_PER_MESSAGE } from './protocol'
import { createMarkdownRenderer, type MarkdownRenderer } from './renderer'
import { sanitizeMarkdownHtml } from './sanitize'

const fence = (lang: string, code: string) => `\`\`\`${lang}\n${code}\n\`\`\`\n`

let render: MarkdownRenderer

beforeAll(async () => {
  render = createMarkdownRenderer(await createShikiHighlighter())
})

describe('markdown-it settings', () => {
  it('keeps raw HTML in the Markdown source as text', async () => {
    const { html } = await render('<script>alert(1)</script>\n\nhi <img src="x.png" onerror="alert(1)">')
    expect(html).not.toMatch(/<script|<img/u)
    expect(html).toContain('&lt;script&gt;alert(1)&lt;/script&gt;')
    expect(html).toContain('&lt;img src=&quot;x.png&quot; onerror=&quot;alert(1)&quot;&gt;')
  })

  it('turns bare https URLs into links but not bare e-mail addresses', async () => {
    const { html } = await render('see https://example.com/docs and someone@example.com')
    expect(html).toBe(
      '<p>see <a href="https://example.com/docs">https://example.com/docs</a> and someone@example.com</p>\n',
    )
  })

  it('does not link javascript: targets', async () => {
    const { html } = await render('[x](javascript:alert(1))')
    expect(html).not.toContain('href')
  })
})

describe('code blocks', () => {
  it('highlights a startup language with classes, never inline styles', async () => {
    const output = await render(fence('ts', 'const a = "<b>"'))
    expect(output.html).toMatch(/^<pre class="shiki shiki-themes github-light github-dark __shiki_[0-9a-z]+"/u)
    expect(output.html).not.toContain('style=')
    expect(output.html).toContain('&#x3C;b>')
    expect(output.css).toMatch(/^\.__shiki_[0-9a-z]+\{--shiki-light:#[0-9A-Fa-f]+;--shiki-dark:#[0-9A-Fa-f]+/u)
    expect(output.errors).toEqual([])
  })

  it('writes both themes as variables and no colour of its own', async () => {
    const output = await render(fence('md', '# h *i* **b**\n`x`') + fence('ts', 'let a = 1 // c'))
    const declarations = output.css.split(/[{};]/u).filter((part) => part.includes(':'))
    expect(declarations.length).toBeGreaterThan(0)
    for (const declaration of declarations) expect(declaration).toMatch(/^--shiki-(?:light|dark)/u)
    expect(output.css).toContain('--shiki-light-bg:')
    expect(output.css).toContain('--shiki-dark-bg:')
  })

  it('leaves a grammar outside the startup set plain and reports it missing', async () => {
    const output = await render(fence('zig', 'const x: u8 = 1;') + fence('ts', 'let a'))
    expect(output.html).toContain('<pre><code class="language-zig">const x: u8 = 1;\n</code></pre>')
    expect(output.html).toContain('class="shiki')
    expect(output.missingLanguages).toEqual(['zig'])
    expect(output.errors).toEqual([])
  })

  it('loads the requested grammars before rendering', async () => {
    const output = await render(fence('zig', 'const x: u8 = 1;'), { languages: ['zig'], plainLanguages: [] })
    expect(output.html).toMatch(/^<pre class="shiki /u)
    expect(output.missingLanguages).toEqual([])
    expect((await render(fence('zig', 'var y = 2;'))).missingLanguages).toEqual([])
  })

  it('does not report a language the caller keeps plain', async () => {
    const output = await render(fence('nim', 'echo 1'), { languages: [], plainLanguages: ['nim'] })
    expect(output.html).toBe('<pre><code class="language-nim">echo 1\n</code></pre>\n')
    expect(output.missingLanguages).toEqual([])
  })

  it.each(['no-such-language', 'constructor', '__proto__', 'toString'])(
    'leaves a %s block as escaped plain code',
    async (lang) => {
      const output = await render(fence(lang, '<b>x</b>'))
      expect(output.html).toBe(`<pre><code class="language-${lang}">&lt;b&gt;x&lt;/b&gt;\n</code></pre>\n`)
      expect(output.css).toBe('')
      expect(output.errors).toEqual([])
      expect(output.missingLanguages).toEqual([])
    },
  )

  it('renders plain code without a highlighter', async () => {
    const output = await createMarkdownRenderer(null)(fence('ts', 'let a'))
    expect(output.html).toBe('<pre><code class="language-ts">let a\n</code></pre>\n')
  })
})

describe('grammar loading', () => {
  function recordingHighlighter(loaded: Set<string>, loads: string[]): CodeHighlighter {
    return {
      languageStatus: (name) => (loaded.has(name) ? 'loaded' : name.startsWith('lazy') ? 'lazy' : 'unknown'),
      ensureLanguage: async (name) => {
        loads.push(name)
        loaded.add(name)
        return true
      },
      highlight: (code) => ({ html: `<pre class="shiki"><code>${code}</code></pre>`, css: '' }),
    }
  }

  it('never loads a grammar while rendering an ordinary block', async () => {
    const loads: string[] = []
    const many = Array.from({ length: 40 }, (_, index) => fence(`lazy${index}`, 'x')).join('')
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(), loads))(many)
    expect(loads).toEqual([])
    expect(output.html).not.toContain('class="shiki"')
    expect(output.missingLanguages).toHaveLength(MAX_LANGUAGES_PER_MESSAGE)
    expect(output.missingLanguages.every(isLanguageName)).toBe(true)
  })

  it('keeps a language name the messages cannot carry plain and unreported', async () => {
    const output = await render(fence('文言', '吾有一數'))
    expect(output.html).toBe('<pre><code class="language-文言">吾有一數\n</code></pre>\n')
    expect(output.missingLanguages).toEqual([])
  })

  it('reports each missing language once', async () => {
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(), []))(
      fence('lazy-a', '1') + fence('LAZY-A', '2') + fence('lazy-b', '3') + fence('other', '4'),
    )
    expect(output.missingLanguages).toEqual(['lazy-a', 'lazy-b'])
  })

  it('loads only the requested grammars and reports one that is still missing', async () => {
    const loads: string[] = []
    const highlighter = recordingHighlighter(new Set(), loads)
    highlighter.ensureLanguage = async (name) => {
      loads.push(name)
      return false
    }
    const output = await createMarkdownRenderer(highlighter)(fence('lazy-a', '1') + fence('lazy-b', '2'), {
      languages: ['lazy-a'],
      plainLanguages: ['lazy-b'],
    })
    expect(loads).toEqual(['lazy-a'])
    expect(output.missingLanguages).toEqual(['lazy-a'])
  })
})

describe('highlighter failures', () => {
  const failing: CodeHighlighter = {
    languageStatus: (name) => (name === 'ts' ? 'loaded' : 'lazy'),
    ensureLanguage: async (name) => {
      if (name === 'broken') throw new Error('grammar load failed: secret transcript text')
      return true
    },
    highlight: () => {
      throw new Error('tokenizer failed: secret transcript text')
    },
  }

  it('falls back to plain code and reports codes only', async () => {
    const output = await createMarkdownRenderer(failing)(fence('broken', 'a') + fence('ts', 'b'), {
      languages: ['broken'],
      plainLanguages: [],
    })
    expect(output.html).toBe(
      '<pre><code class="language-broken">a\n</code></pre>\n<pre><code class="language-ts">b\n</code></pre>\n',
    )
    expect(output.errors.sort()).toEqual(['highlight_failed', 'language_load_failed'])
    expect(JSON.stringify(output)).not.toContain('secret')
  })
})

describe('worker output through the sanitizer', () => {
  it('keeps highlighted code intact', async () => {
    const { html } = await render(`# Title\n\n${fence('rust', 'fn main() {}')}\n[docs](https://example.com) [jump](#title)`)
    const output = sanitizeMarkdownHtml(html)
    expect(output).toContain('<h1>Title</h1>')
    expect(output).toMatch(/<pre class="shiki shiki-themes github-light github-dark __shiki_[0-9a-z]+"><code>/u)
    expect(output).toContain('<a href="https://example.com/">docs</a>')
    expect(output).toContain('<a href="#title">jump</a>')
  })

  it('cleans a highlighter that returns unescaped code', async () => {
    const unescaped: CodeHighlighter = {
      languageStatus: () => 'loaded',
      ensureLanguage: async () => true,
      highlight: (code) => ({ html: `<pre class="shiki"><code>${code}</code></pre>`, css: '' }),
    }
    const { html } = await createMarkdownRenderer(unescaped)(
      fence('ts', '<img src="https://evil.example/x.png" onerror="alert(1)"><script>alert(2)</script><a href="javascript:alert(3)">x</a>'),
    )
    expect(html).toContain('onerror="alert(1)"')
    expect(sanitizeMarkdownHtml(html)).toBe('<pre class="shiki"><code><a>x</a>\n</code></pre>\n')
  })
})
