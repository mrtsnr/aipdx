import axe from 'axe-core'
import MarkdownIt from 'markdown-it'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { embeddedImage } from './images'
import { createMarkdownRenderer } from './renderer'
import { addMarkdownRules } from './rules'
import { sanitizeMarkdownHtml, sanitizerRules } from './sanitize'

// Counts how often a payload is read; the function itself stays as it is.
vi.mock('./images', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./images')>()
  return { ...actual, embeddedImage: vi.fn(actual.embeddedImage) }
})

const render = createMarkdownRenderer(null)

/** Markdown through both halves of the pipeline: rendered as in the worker, cleaned as on the main thread. */
function show(markdown: string): string {
  return sanitizeMarkdownHtml(render(markdown).html)
}

/** Every class name in `html`. */
function classNames(html: string): string[] {
  const template = document.createElement('template')
  template.innerHTML = html
  return [...template.content.querySelectorAll('[class]')].flatMap((element) => [...element.classList])
}

/** The accessibility rules `html` breaks once it is in the page; colours and page landmarks are not its business. */
async function brokenRules(html: string): Promise<string[]> {
  const host = document.createElement('main')
  host.innerHTML = html
  document.body.append(host)
  const { violations } = await axe.run(host, { rules: { 'color-contrast': { enabled: false }, region: { enabled: false } } })
  return violations.map(({ id }) => id)
}

afterEach(() => {
  document.body.replaceChildren()
})

describe('tables', () => {
  const ALIGNED = '|l|c|r|n|\n|:-|:-:|-:|-|\n|1|2|3|4|\n'

  it('aligns columns with classes and puts the table into an element that scrolls', () => {
    expect(render(ALIGNED).html).toBe(
      '<div class="markdown-table">\n<table>\n<thead>\n<tr>\n<th class="markdown-align-left">l</th>\n' +
        '<th class="markdown-align-center">c</th>\n<th class="markdown-align-right">r</th>\n<th>n</th>\n</tr>\n</thead>\n' +
        '<tbody>\n<tr>\n<td class="markdown-align-left">1</td>\n<td class="markdown-align-center">2</td>\n' +
        '<td class="markdown-align-right">3</td>\n<td>4</td>\n</tr>\n</tbody>\n</table>\n</div>\n',
    )
  })

  it('writes no inline style, and the sanitizer keeps the classes and adds only the tab stop', () => {
    const { html } = render(ALIGNED)
    expect(html).not.toContain('style')
    expect(show(ALIGNED)).toBe(html.replace('<div class="markdown-table">', '<div class="markdown-table" tabindex="0">'))
  })

  it('wraps every table of its own, also inside a list or a quote', () => {
    const html = show('|a|\n|-|\n\n- x\n\n  |b|\n  |-|\n\n> |c|\n> |-|\n')
    expect(html.match(/<div class="markdown-table" tabindex="0">\n<table>/gu)).toHaveLength(3)
    expect(html.match(/<\/table>\n<\/div>/gu)).toHaveLength(3)
  })

  // Whatever splits a document into blocks goes by the level and the lines of the tokens.
  it('gives the wrapper the level and lines of its table and moves only the table one level down', () => {
    const md = new MarkdownIt()
    addMarkdownRules(md)
    const tokens = md.parse('- |a|\n  |-|\n\nb\n\n|c|\n|-|\n', {})
    expect(tokens.map(({ type, level, map }) => `${level} ${type} ${map?.join('-') ?? ''}`.trimEnd())).toEqual([
      '0 bullet_list_open 0-3',
      '1 list_item_open 0-3',
      '2 table_wrapper_open 0-2',
      '3 table_open 0-2',
      '4 thead_open 0-1',
      '5 tr_open 0-1',
      '6 th_open',
      '7 inline',
      '6 th_close',
      '5 tr_close',
      '4 thead_close',
      '3 table_close',
      '2 table_wrapper_close',
      '1 list_item_close',
      '0 bullet_list_close',
      '0 paragraph_open 3-4',
      '1 inline 3-4',
      '0 paragraph_close',
      '0 table_wrapper_open 5-7',
      '1 table_open 5-7',
      '2 thead_open 5-6',
      '3 tr_open 5-6',
      '4 th_open',
      '5 inline',
      '4 th_close',
      '3 tr_close',
      '2 thead_close',
      '1 table_close',
      '0 table_wrapper_close',
    ])
  })

  it('leaves text that only looks like an alignment alone', () => {
    expect(show('text-align:left `style="text-align:left"`')).toBe('<p>text-align:left <code>style="text-align:left"</code></p>\n')
  })
})

describe('task lists', () => {
  const box = (attributes: string) => `<input type="checkbox" class="task-list-item-checkbox"${attributes}>`
  const item = (attributes: string, text: string) =>
    `<li class="task-list-item"><label class="task-list-item-label">${box(attributes)}${text}</label></li>\n`

  it('shows open and done items as check boxes that cannot be changed', () => {
    expect(show('- [ ] open\n- [x] done\n- [X] done too\n')).toBe(
      '<ul class="task-list-container">\n' +
        item(' disabled=""', 'open') +
        item(' checked="" disabled=""', 'done') +
        item(' checked="" disabled=""', 'done too') +
        '</ul>\n',
    )
  })

  // The sanitizer closes every box too; the worker's own output is checked here, before it.
  it('writes the box closed and in its label already in the worker', () => {
    expect(render('- [x] a').html).toBe(
      '<ul class="task-list-container">\n<li class="task-list-item"><label class="task-list-item-label">' +
        '<input type="checkbox" class="task-list-item-checkbox" checked="checked" disabled="disabled">a</label></li>\n</ul>\n',
    )
  })

  it('keeps nested items and numbered lists', () => {
    const html = show('1. [ ] a\n   - [x] b **c** [d](https://example.com)\n   - plain\n')
    expect(html).toContain('<ol class="task-list-container">')
    expect(html).toContain(item(' checked="" disabled=""', 'b <strong>c</strong> <a href="https://example.com/">d</a>'))
    expect(html).toContain('<li>plain</li>')
  })

  it.each(['- [y] a', '- [] a', '- [x]a', '- \\[x] a', '[x] a'])('leaves "%s" as text', (markdown) => {
    expect(show(markdown)).not.toContain('<input')
  })

  it('gives every box a name and passes the accessibility rules', async () => {
    const html = show('- [ ] open\n- [x] done\n  - [ ] nested\n\n1. [x] loose\n\n2. [ ] item\n')
    expect(await brokenRules(html)).toEqual([])
    const boxes = [...document.querySelectorAll('input')]
    expect(boxes.map((input) => input.labels?.[0]?.childNodes[1]?.textContent?.trim())).toEqual([
      'open', 'done', 'nested', 'loose', 'item',
    ])
    expect(boxes.every((input) => input.disabled)).toBe(true)
  })

  it('would break the accessibility rules without the label', async () => {
    expect(await brokenRules(show('- [ ] open').replace(/<\/?label[^>]*>/gu, ''))).toEqual(['label'])
  })
})

describe('alerts', () => {
  it.each(['note', 'tip', 'important', 'warning', 'caution'])('shows a %s with its title', (kind) => {
    const name = kind.toUpperCase()
    expect(show(`> [!${name}]\n> a **b**\n`)).toBe(
      `<div class="markdown-alert markdown-alert-${kind}">\n<p class="markdown-alert-title">${name}</p>\n<p>a <strong>b</strong></p>\n</div>\n`,
    )
  })

  it('takes the kind in any case', () => {
    expect(show('> [!warning]\n> a\n')).toBe(
      '<div class="markdown-alert markdown-alert-warning">\n<p class="markdown-alert-title">Warning</p>\n<p>a</p>\n</div>\n',
    )
  })

  it.each([
    ['an unknown kind', '> [!DANGER]\n> a\n', '[!DANGER]'],
    ['a prototype name', '> [!constructor]\n> a\n', '[!constructor]'],
    ['markup for a kind', '> [!<b>x</b>]\n> a\n', '[!&lt;b&gt;x&lt;/b&gt;]'],
    ['text after the kind', '> [!NOTE] b\n> a\n', '[!NOTE] b'],
  ])('leaves %s as a quote', (_name, markdown, text) => {
    expect(show(markdown)).toBe(`<blockquote>\n<p>${text}\na</p>\n</blockquote>\n`)
  })

  it('leaves an alert inside a list or a quote as a quote', () => {
    expect(show('- > [!NOTE]\n  > a\n')).not.toContain('markdown-alert')
    expect(show('> > [!NOTE]\n> > a\n')).not.toContain('markdown-alert')
  })

  it('keeps HTML inside an alert as text', () => {
    const html = show('> [!NOTE]\n> <img src=x onerror="alert(1)"><script>alert(1)</script>\n')
    expect(html).toContain('<p>&lt;img src=x onerror="alert(1)"&gt;&lt;script&gt;alert(1)&lt;/script&gt;</p>')
    expect(html).not.toMatch(/<(?:img|script)/u)
  })

  it('passes the accessibility rules', async () => {
    expect(await brokenRules(show('> [!NOTE]\n> a\n>\n> - [ ] b\n>\n> |c|\n> |-|\n> |d|\n'))).toEqual([])
  })
})

describe('headings', () => {
  it.each([
    ['#', 'h3', 1],
    ['##', 'h4', 2],
    ['###', 'h5', 3],
    ['####', 'h6', 4],
    ['#####', 'h6', 5],
    ['######', 'h6', 6],
  ])('shows %s as %s and keeps the written level in the class', (marks, tag, level) => {
    expect(show(`${marks} a *b*\n`)).toBe(`<${tag} class="markdown-heading-${level}">a <em>b</em></${tag}>\n`)
  })

  // A parser would repair a closing tag of another level, so the worker's own output is checked too.
  it('closes a heading with the tag that opened it', () => {
    expect(render('# a').html).toBe('<h3 class="markdown-heading-1">a</h3>\n')
  })

  it('shifts underlined headings and those in quotes, lists and alerts too', () => {
    const html = show('a\n===\n\nb\n---\n\n> # c\n\n- ## d\n\n> [!NOTE]\n> # e\n')
    expect(html.match(/<h\d class="markdown-heading-\d">\w/gu)).toEqual([
      '<h3 class="markdown-heading-1">a',
      '<h4 class="markdown-heading-2">b',
      '<h3 class="markdown-heading-1">c',
      '<h4 class="markdown-heading-2">d',
      '<h3 class="markdown-heading-1">e',
    ])
    expect(html).not.toMatch(/<h[12]/u)
  })

  it('leaves seven marks and marks in code as text', () => {
    expect(show('####### a\n\n`# b`\n')).toBe('<p>####### a</p>\n<p><code># b</code></p>\n')
  })

  it('keeps the heading order of the page', async () => {
    const page = '<h1>History</h1><h2>Session</h2>'
    expect(await brokenRules(`${page}${show('# a\n\n## b\n\n### c\n\n#### d\n\n##### e\n')}`)).toEqual([])
  })
})

describe('images', () => {
  // Reading takes time with the length of the payload, and a short source can name one payload thousands of times.
  it('reads a payload that many images share only once', () => {
    vi.mocked(embeddedImage).mockClear()
    const { html } = render(`${'![a] '.repeat(100)}![b]\n\n[a]: data:image/png;base64,AAAA!\n[b]: data:image/png;base64,AAAA\n`)
    expect(html.match(/<img src="data:" alt="a">/gu)).toHaveLength(100)
    expect(html).toContain('<img src="data:image/png;base64,AAAA" alt="b">')
    expect(embeddedImage).toHaveBeenCalledTimes(2)
  })
})

it('writes only class names that the sanitizer knows', () => {
  const kinds = ['NOTE', 'TIP', 'IMPORTANT', 'WARNING', 'CAUTION'].map((kind) => `> [!${kind}]\n> a\n`).join('\n')
  const names = new Set(classNames(render(`${kinds}\n- [ ] a\n- [x] b\n\n|l|c|r|\n|:-|:-:|-:|\n|1|2|3|\n\n# h\n\n###### i\n`).html))
  const patterns = sanitizerRules().classPatterns.map((text) => new RegExp(text.slice(1, -2), 'u'))
  expect(names.size).toBeGreaterThan(10)
  for (const name of names) expect(patterns.some((pattern) => pattern.test(name)), name).toBe(true)
})
