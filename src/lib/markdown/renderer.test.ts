import { beforeAll, describe, expect, it } from 'vitest'
import { MAX_WORKER_HTML_LENGTH } from './client'
import { createShikiHighlighter, type CodeHighlighter } from './highlighter'
import { isLanguageName, MAX_LANGUAGES_PER_MESSAGE } from './protocol'
import { createMarkdownRenderer, type MarkdownRenderer } from './renderer'
import { sanitizeMarkdownHtml } from './sanitize'

const fence = (lang: string, code: string) => `\`\`\`${lang}\n${code}\n\`\`\`\n`

const PREPARED = ['ts', 'typescript', 'md', 'rust', 'json']

// Tests share this renderer but never its highlighter: a test that prepares a grammar builds a
// highlighter of its own, so no test sees a language another test prepared.
let render: MarkdownRenderer

beforeAll(async () => {
  const highlighter = await createShikiHighlighter()
  for (const name of PREPARED) await highlighter.prepareLanguage(name)
  render = createMarkdownRenderer(highlighter)
})

function recordingHighlighter(ready: Set<string>, calls: string[]): CodeHighlighter {
  return {
    languageStatus: (name) => (ready.has(name) ? 'ready' : name.startsWith('lazy') ? 'pending' : 'unknown'),
    prepareLanguage: async (name) => {
      calls.push(`prepare ${name}`)
      ready.add(name)
      return true
    },
    highlight: (code, name) => {
      calls.push(`highlight ${name}`)
      return { html: `<pre class="shiki"><code>${code}</code></pre>`, css: '' }
    },
  }
}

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

describe('the length of the source', () => {
  it('has no limit when the caller gives none', () => {
    const source = 'word '.repeat(30_000).trimEnd()
    expect(render(source)).toMatchObject({ html: `<p>${source}</p>\n`, restStart: null, restPrefix: '' })
  })
})

describe('single line breaks', () => {
  const lineBreaks = true

  it('are kept only in the render that asks for them', () => {
    expect(render('a\nb').html).toBe('<p>a\nb</p>\n')
    expect(render('a\nb', undefined, { lineBreaks }).html).toBe('<p>a<br>\nb</p>\n')
    expect(render('a\nb', undefined, { lineBreaks: false }).html).toBe('<p>a\nb</p>\n')
    expect(render('a\nb').html).toBe('<p>a\nb</p>\n')
  })

  it('are kept in lists and quotes, and change nothing in code or between blocks', () => {
    expect(render('- a\n  b\n\n> c\r\n> d', undefined, { lineBreaks }).html).toBe(
      '<ul>\n<li>a<br>\nb</li>\n</ul>\n<blockquote>\n<p>c<br>\nd</p>\n</blockquote>\n',
    )
    const other = `# t\n\n${fence('', 'a\nb')}\n|a|\n|-|\n|1|\n\n- x\n- y\n`
    expect(render(other, undefined, { lineBreaks }).html).toBe(render(other).html)
  })
})

describe('code blocks', () => {
  it('highlights a prepared language with classes, never inline styles', async () => {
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

  it('leaves a language that is not prepared plain and reports it missing', async () => {
    const output = await render(fence('zig', 'const x: u8 = 1;') + fence('cpp', 'int a;') + fence('ts', 'let a'))
    expect(output.html).toContain('<pre><code class="language-zig">const x: u8 = 1;\n</code></pre>')
    // A startup grammar is loaded, but compiling it is left to its own request too.
    expect(output.html).toContain('<pre><code class="language-cpp">int a;\n</code></pre>')
    expect(output.html).toContain('class="shiki')
    expect(output.missingLanguages).toEqual(['zig', 'cpp'])
    expect(output.errors).toEqual([])
  })

  it('highlights a language once it is prepared', async () => {
    const fresh = await createShikiHighlighter()
    await fresh.prepareLanguage('zig')
    const output = await createMarkdownRenderer(fresh)(fence('zig', 'const x: u8 = 1;'))
    expect(output.html).toMatch(/^<pre class="shiki /u)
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

describe('grammar preparation', () => {
  it('never prepares a grammar or highlights with one that is not prepared', async () => {
    const calls: string[] = []
    const many = Array.from({ length: 40 }, (_, index) => fence(`lazy${index}`, 'x')).join('')
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(), calls))(many)
    expect(calls).toEqual([])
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

  it('highlights the prepared languages of a block and reports only the others', async () => {
    const calls: string[] = []
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(['lazy-a']), calls))(
      fence('lazy-a', '1') + fence('lazy-b', '2'),
    )
    expect(calls).toEqual(['highlight lazy-a'])
    expect(output.missingLanguages).toEqual(['lazy-b'])
  })
})

describe('highlight limit', () => {
  const ts = (lines: number) => fence('ts', Array.from({ length: lines }, (_, index) => `let a${index} = ${index}`).join('\n'))
  const codeOf = (lines: number) => `${Array.from({ length: lines }, (_, index) => `let a${index} = ${index}`).join('\n')}\n`

  it('highlights code up to the limit and leaves the block past it plain, untokenized', async () => {
    const limit = { lines: 3, length: codeOf(3).length }
    const within = await render(ts(3), limit)
    expect(within.html).toMatch(/^<pre class="shiki /u)
    expect(within.oversizedCode).toBe(0)
    const past = await render(ts(4), limit)
    expect(past.html).toBe(`<pre><code class="language-ts">${codeOf(4)}</code></pre>\n`)
    expect(past.css).toBe('')
    expect(past.oversizedCode).toBe(1)
  })

  it('counts lines and length separately', async () => {
    expect((await render(ts(3), { lines: 2, length: Number.MAX_SAFE_INTEGER })).oversizedCode).toBe(1)
    expect((await render(ts(3), { lines: 99, length: codeOf(3).length - 1 })).oversizedCode).toBe(1)
  })

  it.each([
    ['lines', { lines: 4, length: Number.MAX_SAFE_INTEGER }],
    ['length', { lines: Number.MAX_SAFE_INTEGER, length: 2 * codeOf(2).length }],
  ])('sums the %s of all blocks in one render', async (_name, limit) => {
    const calls: string[] = []
    const two = codeOf(2).trimEnd()
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(['lazy-a']), calls))(
      fence('lazy-a', two) + fence('lazy-a', two) + fence('lazy-a', 'x'),
      limit,
    )
    expect(calls).toEqual(['highlight lazy-a', 'highlight lazy-a'])
    expect(output.oversizedCode).toBe(1)
  })

  it('counts code waiting for its grammar, so the render once it is prepared stops at the same block', async () => {
    const calls: string[] = []
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(['lazy-a']), calls))(
      fence('lazy-b', 'x') + fence('lazy-a', 'y'),
      { lines: 1, length: Number.MAX_SAFE_INTEGER },
    )
    expect(calls).toEqual([])
    expect(output.missingLanguages).toEqual(['lazy-b'])
    expect(output.oversizedCode).toBe(1)
  })

  it('does not report a language missing for a block past the limit', async () => {
    const calls: string[] = []
    const output = await createMarkdownRenderer(recordingHighlighter(new Set(), calls))(
      fence('lazy-a', 'x') + fence('lazy-b', 'y'),
      { lines: 1, length: Number.MAX_SAFE_INTEGER },
    )
    expect(output.missingLanguages).toEqual(['lazy-a'])
    expect(output.oversizedCode).toBe(1)
    expect(calls).toEqual([])
  })

  it('counts only code a grammar could highlight', async () => {
    const output = await render(fence('no-such-language', 'x') + fence('', 'y') + '\n    indented\n', { lines: 0, length: 0 })
    expect(output.oversizedCode).toBe(0)
    expect((await createMarkdownRenderer(null)(fence('ts', 'let a'), { lines: 0, length: 0 })).oversizedCode).toBe(0)
  })

  it('escapes markup in code past the limit, and the sanitizer keeps it text', async () => {
    const attack = '</code></pre><img src=x onerror="alert(1)"><script>alert(2)</script><a href="javascript:alert(3)">x</a>'
    const { html } = await render(fence('ts', attack), { lines: 0, length: 0 })
    expect(html).not.toMatch(/<(?:img|script|a)\b/u)
    const clean = sanitizeMarkdownHtml(html)
    expect(clean).toBe(
      '<pre tabindex="0"><code>&lt;/code&gt;&lt;/pre&gt;&lt;img src=x onerror="alert(1)"&gt;&lt;script&gt;alert(2)&lt;/script&gt;&lt;a href="javascript:alert(3)"&gt;x&lt;/a&gt;\n</code></pre>\n',
    )
  })
})

describe('highlighter failures', () => {
  const failing: CodeHighlighter = {
    languageStatus: (name) => (name === 'ts' ? 'ready' : 'pending'),
    prepareLanguage: async () => true,
    highlight: () => {
      throw new Error('tokenizer failed: secret transcript text')
    },
  }

  it('falls back to plain code and reports codes only', async () => {
    const output = await createMarkdownRenderer(failing)(fence('broken', 'a') + fence('ts', 'b'))
    expect(output.html).toBe(
      '<pre><code class="language-broken">a\n</code></pre>\n<pre><code class="language-ts">b\n</code></pre>\n',
    )
    expect(output.errors).toEqual(['highlight_failed'])
    expect(JSON.stringify(output)).not.toContain('secret')
  })
})

describe('worker output through the sanitizer', () => {
  it('keeps highlighted code intact', async () => {
    const { html } = await render(`# Title\n\n${fence('rust', 'fn main() {}')}\n[docs](https://example.com) [jump](#title)`)
    const output = sanitizeMarkdownHtml(html)
    expect(output).toContain('<h3 class="markdown-heading-1">Title</h3>')
    expect(output).toMatch(/<pre class="shiki shiki-themes github-light github-dark __shiki_[0-9a-z]+" tabindex="0"><code>/u)
    expect(output).toContain('<a href="https://example.com/">docs</a>')
    expect(output).toContain('<a href="#title">jump</a>')
  })

  it('cleans a highlighter that returns unescaped code', async () => {
    const unescaped: CodeHighlighter = {
      languageStatus: () => 'ready',
      prepareLanguage: async () => true,
      highlight: (code) => ({ html: `<pre class="shiki"><code>${code}</code></pre>`, css: '' }),
    }
    const { html } = await createMarkdownRenderer(unescaped)(
      fence('ts', '<img src="https://evil.example/x.png" onerror="alert(1)"><script>alert(2)</script><a href="javascript:alert(3)">x</a>'),
    )
    expect(html).toContain('onerror="alert(1)"')
    expect(sanitizeMarkdownHtml(html)).toBe(
      '<pre class="shiki" tabindex="0"><code><span class="markdown-image">Remote image blocked: evil.example</span><a>x</a>\n</code></pre>\n',
    )
  })
})

describe('output length', () => {
  const KIB = 1024
  const BLOCK_LENGTH = 64 * KIB
  const ORDINARY_CODE_GROWTH = 5
  const DENSE_CODE_GROWTH = 20
  const fill = (line: string) => line.repeat(Math.floor(BLOCK_LENGTH / line.length))

  // The main thread cleans at most MAX_WORKER_HTML_LENGTH of worker HTML; highlighting multiplies code.
  it('keeps 64 KB of ordinary code within the length the main thread cleans', async () => {
    const markdown = fence('typescript', fill('export function add(a: number, b: number): number { return a + b } // sum\n'))
    const { html } = await render(markdown)
    expect(html.length / markdown.length).toBeGreaterThan(ORDINARY_CODE_GROWTH)
    expect(html.length).toBeLessThan(MAX_WORKER_HTML_LENGTH)
  })

  it('makes 64 KB of dense short lines longer than the main thread cleans', async () => {
    const markdown = fence('typescript', fill('a = 1;\n'))
    const { html } = await render(markdown)
    expect(html.length / markdown.length).toBeGreaterThan(DENSE_CODE_GROWTH)
    expect(html.length).toBeGreaterThan(MAX_WORKER_HTML_LENGTH)
  })
})
