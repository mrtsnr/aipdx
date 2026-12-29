import MarkdownIt from 'markdown-it'
import { describe, expect, it } from 'vitest'
import { isFencePrefix, MIN_SOURCE_LIMIT } from './protocol'
import { createMarkdownRenderer } from './renderer'
import { addMarkdownRules } from './rules'
import { parsePiece, textPieceLength } from './split'

const md = new MarkdownIt()
addMarkdownRules(md)
const render = createMarkdownRenderer(null)

interface Cut {
  readonly shown: string
  readonly rest: string
  readonly prefix: string
}

/** The two parts of `source`; `rest` is without the prefix. */
function cut(source: string, limit: number): Cut {
  const { restStart, restPrefix } = parsePiece(md, source, limit, {})
  const end = restStart ?? source.length
  return { shown: source.slice(0, end), rest: source.slice(end), prefix: restPrefix }
}

/** The HTML of each part in turn, as it comes when the rest is asked for until nothing is left. */
function parts(source: string, sourceLimit: number): string[] {
  const htmls: string[] = []
  for (let markdown = source; ; ) {
    const { html, restStart, restPrefix } = render(markdown, undefined, { sourceLimit })
    htmls.push(html)
    if (restStart === null) return htmls
    const rest = restPrefix + markdown.slice(restStart)
    if (rest.length >= markdown.length) throw new Error('the rest does not get shorter')
    markdown = rest
  }
}

describe('a source is cut between blocks', () => {
  const SOURCE = 'one\n\ntwo\nmore\n\nthree\n'

  it('and only when it is longer than the limit', () => {
    expect(cut(SOURCE, SOURCE.length)).toEqual({ shown: SOURCE, rest: '', prefix: '' })
    expect(cut(SOURCE, SOURCE.length - 1)).toEqual({ shown: 'one\n\ntwo\nmore\n\n', rest: 'three\n', prefix: '' })
    expect(parsePiece(md, SOURCE, SOURCE.length, {}).restStart).toBeNull()
  })

  it('leaving a block for the rest that may go on past the limit', () => {
    // The limit is after `two`; its paragraph has one line more.
    expect(cut(SOURCE, 'one\n\ntwo\n'.length)).toMatchObject({ shown: 'one\n\n', rest: 'two\nmore\n\nthree\n' })
    expect(render(SOURCE, undefined, { sourceLimit: 9 }).html).toBe('<p>one</p>\n')
  })

  it('keeping a block that has ended before the limit', () => {
    expect(cut(SOURCE, 'one\n\n'.length)).toMatchObject({ shown: 'one\n\n' })
    expect(cut('[a]: https://example.com\n\n\n\ntext', 28)).toMatchObject({ shown: '[a]: https://example.com\n\n\n\n', rest: 'text' })
  })

  it.each([
    ['list', '- a\n- b\n\n  more\n', '- c\n'],
    ['table', '|a|\n|-|\n|1|\n', '|2|\n'],
    ['quote', '> a\n> b\n', '> c\n'],
    ['alert', '> [!NOTE]\n> a\n', '> b\n'],
    ['code block', '```ts\na\n', 'b\n```\n'],
    ['closed code block', '```ts\na\n```\n', 'b\n'],
    ['heading', 'a\n', '===\n'],
  ])('and never loses or doubles a line of a %s', (_name, start, more) => {
    const before = 'first paragraph\n\n'
    const result = cut(before + start + more, before.length + start.length)
    expect(result).toEqual({ shown: before, rest: start + more, prefix: '' })
  })
})

describe('line breaks', () => {
  it.each([
    ['\\n', '\n'],
    ['\\r\\n', '\r\n'],
    ['\\r', '\r'],
  ])('written as %s are counted as markdown-it counts them', (_name, eol) => {
    const source = ['one', '', 'two', 'more', '', 'three', 'more', 'last'].join(eol)
    const before = ['one', '', 'two', 'more', '', ''].join(eol)
    expect(cut(source, source.length - 1)).toEqual({ shown: before, rest: source.slice(before.length), prefix: '' })
  })

  it('are counted right when they are mixed', () => {
    expect(cut('a\r\rb\r\n\r\nc\n\nd\ne', 13)).toMatchObject({ shown: 'a\r\rb\r\n\r\nc\n\n', rest: 'd\ne' })
  })

  it('of two characters are never cut in two', () => {
    const source = 'aaaa\r\nbbbb\r\ncccc'
    expect(cut(source, 11).shown).toBe('aaaa\r\n')
    expect(textPieceLength(source, 11)).toBe(6)
    expect(textPieceLength(source, 12)).toBe(12)
    expect(textPieceLength('aaaaaaaa\r\nb', 9)).toBe(8)
    expect(textPieceLength('\r\nb', 2)).toBe(2)
    expect(textPieceLength('aaaa\rbbb', 7)).toBe(5)
    // A text as long as the limit is not cut at all.
    expect(textPieceLength('aaaa\nbb', 7)).toBe(7)
  })
})

describe('one block longer than the limit', () => {
  it('is cut at the last line that fits', () => {
    expect(cut('aaaa\nbbbb\ncccc\n', 12)).toEqual({ shown: 'aaaa\nbbbb\n', rest: 'cccc\n', prefix: '' })
    expect(cut('aaaa\nbbbb\ncccc\n', 10)).toMatchObject({ shown: 'aaaa\nbbbb\n' })
    expect(cut('aaaa\nbbbb\ncccc\n', 9)).toMatchObject({ shown: 'aaaa\n' })
  })

  it('stays whole around the part that is shown', () => {
    const table = '|a|\n|-|\n|1|\n|2|\n'
    const { html, restStart } = render(table, undefined, { sourceLimit: 12 })
    expect(restStart).toBe(12)
    expect(html).toBe(render(table.slice(0, 12)).html)
  })

  it('is cut inside a line that takes up more than half of the part', () => {
    expect(cut('a\nbbbbbbbbbbbb', 8)).toMatchObject({ shown: 'a\nbbbbbb', rest: 'bbbbbb' })
    expect(cut('aaaa\nbbbbbbbbb', 8)).toMatchObject({ shown: 'aaaa\n' })
    expect(cut('aaa\nbbbbbbbbbb', 8)).toMatchObject({ shown: 'aaa\nbbbb' })
  })

  it('is never cut inside a character', () => {
    expect(cut('aaa\u{1F600}b', 4)).toMatchObject({ shown: 'aaa', rest: '\u{1F600}b' })
    expect(cut('aaa\u{1F600}b', 5)).toMatchObject({ shown: 'aaa\u{1F600}', rest: 'b' })
    expect(cut('\u{1F600}\u{1F600}', 2)).toMatchObject({ shown: '\u{1F600}', rest: '\u{1F600}' })
    expect(textPieceLength('aaa\u{1F600}b', 4)).toBe(3)
    // Three bytes in UTF-8, but one code unit: the limit does not count bytes.
    expect(cut('şşş€€€', 5)).toMatchObject({ shown: 'şşş€€' })
    // The smallest limit a request may have still shows a whole one.
    expect(cut('\u{1F600}\u{1F600}', MIN_SOURCE_LIMIT)).toMatchObject({ shown: '\u{1F600}' })
    // Halves that belong to no pair are cut like any character.
    expect(cut('aaa\uD83Dbb', 4)).toMatchObject({ shown: 'aaa\uD83D' })
    expect(cut('aaa\uDE00bb', 4)).toMatchObject({ shown: 'aaa\uDE00' })
  })
})

describe('a code block cut in two', () => {
  const CODE = 'a\nb\nc\nd\ne\nf\n'

  it.each([
    ['```ts\n', '```ts\n'],
    ['```\n', '```\n'],
    ['~~~~ py\n', '~~~~py\n'],
    ['  ```ts title="x y"\n', '  ```ts\n'],
    ['~~~ a`b\n', '~~~\n'],
    [`~~~${'x'.repeat(101)}\n`, '~~~\n'],
  ])('that opens with %j goes on as code', (opening, prefix) => {
    const source = `${opening}${CODE}${opening.trim().slice(0, 4).replace(/[^`~]/gu, '')}\n\nafter`
    const result = cut(source, opening.length + CODE.length - 4)
    expect(result).toEqual({ shown: opening + CODE.slice(0, -4), rest: source.slice(opening.length + CODE.length - 4), prefix })
    expect(isFencePrefix(prefix)).toBe(true)
    const [rest] = parts(result.prefix + result.rest, source.length)
    expect(rest).toMatch(/^<pre><code[^>]*>e\nf\n<\/code><\/pre>\n<p>after<\/p>\n$/u)
  })

  it('with empty lines at the cut goes on as code', () => {
    expect(cut(`\`\`\`\na\n\n\n\n${CODE}`, 9)).toMatchObject({ shown: '```\na\n\n\n\n', prefix: '```\n' })
    expect(cut('```\n\n\n\n\n\n\nx', 8)).toMatchObject({ prefix: '```\n' })
  })

  it('that is closed right at the cut does not', () => {
    expect(cut('```ts\na\n```\nafter', 12)).toEqual({ shown: '```ts\na\n```\n', rest: 'after', prefix: '' })
    expect(cut('```\n```\nafter', 8)).toEqual({ shown: '```\n```\n', rest: 'after', prefix: '' })
  })

  it('after empty lines keeps its indent', () => {
    expect(cut('\n\n  ```ts\n  a\n  b\n  c\n', 18)).toMatchObject({ rest: '  c\n', prefix: '  ```ts\n' })
  })

  it('may be cut inside its line', () => {
    expect(cut(`\`\`\`ts\n${'x'.repeat(40)}`, 20)).toMatchObject({ shown: `\`\`\`ts\n${'x'.repeat(14)}`, prefix: '```ts\n' })
  })

  it('is no code block when it is a quote, a list or indented', () => {
    for (const line of ['> ```\n', '- a\n', '    code\n']) expect(cut(line.repeat(9), 5 * line.length)).toMatchObject({ prefix: '' })
  })

  it('gets no prefix as long as what is shown, which would never come to an end', () => {
    const opening = `${'`'.repeat(30)}\n`
    expect(cut(`${opening}${'x'.repeat(40)}`, 31)).toMatchObject({ shown: opening, prefix: '' })
    expect(cut(`${opening}\n${'x'.repeat(40)}`, 32)).toMatchObject({ shown: `${opening}\n`, prefix: opening })
    expect(parts('`'.repeat(200), 20)).toHaveLength(10)
  })
})

describe('the payloads of embedded images', () => {
  const PAYLOAD = 'iVBORw0KGgo'.repeat(20)
  const IMAGE = `![a](data:image/png;base64,${PAYLOAD}==)\n\n`
  const MARKUP = IMAGE.length - PAYLOAD.length - 2
  const ADDRESS = `data:image/png;base64,${PAYLOAD}==`

  it('do not count', () => {
    const source = `${IMAGE}one\n\ntwo\n\n${'x'.repeat(50)}`
    expect(cut(source, MARKUP + 5)).toMatchObject({ shown: `${IMAGE}one\n\n` })
    expect(cut(`${IMAGE}one`, MARKUP + 3)).toMatchObject({ rest: '' })
    expect(cut(`${IMAGE.toUpperCase()}one`, MARKUP + 3)).toMatchObject({ rest: '' })
    expect(cut(`${IMAGE}one`, MARKUP + 2).rest).not.toBe('')
  })

  it.each(['svg+xml', 'jp2', 'x-icon', 'vnd.microsoft.icon'])('do not count in an image of type %s either', (type) => {
    const image = `![a](data:image/${type};base64,${PAYLOAD})\n\n`
    expect(cut(`${image}one\n\ntwo`, image.length - PAYLOAD.length + 5)).toMatchObject({ shown: `${image}one\n\n`, rest: 'two' })
  })

  it('count when they are not of an image or in a text', () => {
    const source = `[a](data:text/plain;base64,${PAYLOAD})`
    expect(cut(source, 100).shown).toHaveLength(100)
    expect(textPieceLength(`${IMAGE}one`, 100)).toBe(100)
  })

  it('count when they are shown, in code or in a text', () => {
    for (const before of ['```html\n', '    ', '`', '', '<', '- ', '|a|\n|-|\n|', '![']) {
      expect(cut(before + ADDRESS, 100).shown, before).toHaveLength(100)
    }
  })

  it.each(['', '```\n', '|a|\n|-|\n|'])('that are shown after %j count from there on, not in an image before', (before) => {
    // The same address three times: only the first one is an image.
    const rest = `${before}${ADDRESS}\n\n${ADDRESS}`
    expect(cut(IMAGE + rest, MARKUP + 60)).toEqual({ shown: IMAGE, rest, prefix: '' })
  })

  it('that are shown do not make the payload of a later image count', () => {
    const shown = `${ADDRESS}\n\n![a](data:image/gif;base64,${PAYLOAD})\n\n`
    const text = 'x'.repeat(100)
    expect(cut(shown + text, 300)).toEqual({ shown, rest: text, prefix: '' })
  })

  it('that are shown count only when there is more text than the limit', () => {
    const LIMIT = 300
    const code = `\`\`\`\n${ADDRESS}\n\`\`\`\n\n`
    // Shown are the name of the image, the code with its line break and the text.
    const text = 'x'.repeat(LIMIT - 1 - ADDRESS.length - 1)
    const source = `${IMAGE}${code}${text}`
    expect(source.length).toBeGreaterThan(LIMIT + PAYLOAD.length + 2)
    expect(cut(source, LIMIT)).toMatchObject({ rest: '' })
    expect(cut(`${source}x`, LIMIT)).toMatchObject({ shown: IMAGE + code })
  })

  it('that only a shorter part has room for do not make it longer when they are shown', () => {
    const address = (length: number) => `data:image/png;base64,${'A'.repeat(length)}`
    const source = `\`\`\`\n${address(600)} ${address(1_048_576 - 1_300)}\n`
    expect(cut(source, 1_000)).toMatchObject({ shown: source.slice(0, 1_000), prefix: '```\n' })
  })

  it('that begin past the limit do not make the part longer', () => {
    const before = 'one\n\ntwo\n\n'
    expect(cut(before + IMAGE, before.length)).toMatchObject({ shown: before, rest: IMAGE })
    expect(cut(before + 'text\n\n'.repeat(50) + IMAGE, before.length)).toMatchObject({ shown: before })
    expect(cut(IMAGE, IMAGE.indexOf(PAYLOAD)).shown).toBe(IMAGE.slice(0, IMAGE.indexOf(PAYLOAD)))
    const payloadStart = before.length + IMAGE.indexOf(PAYLOAD)
    expect(cut(before + IMAGE, payloadStart)).toMatchObject({ shown: before, rest: IMAGE })
    expect(cut(before + IMAGE + before, payloadStart + 5)).toMatchObject({ shown: before + IMAGE })
  })

  it('that begin past the limit do not count when there is little text before them either', () => {
    // Links without a text show nothing, so here a longer part would not have too much text.
    const before = '[](x)'.repeat(60)
    const payloadStart = before.length + IMAGE.indexOf(PAYLOAD)
    for (const limit of [100, before.length + 5, payloadStart]) expect(cut(before + IMAGE, limit).shown).toHaveLength(limit)
    expect(cut(before + IMAGE, payloadStart + 5)).toMatchObject({ rest: '' })
  })

  it('never make a part longer than 1,048,576', () => {
    const LONGEST = 1_048_576
    const head = '![a](data:image/png;base64,'
    const image = (length: number) => `${head}${'A'.repeat(length)})\n\n`
    // One that fits is taken; the next, or one too long, is left for the rest.
    expect(cut(`${image(600_000)}${image(600_000)}`, 1000)).toMatchObject({ shown: image(600_000), rest: image(600_000) })
    expect(cut(`${image(LONGEST - 1000)}text`, 1000)).toMatchObject({ rest: '' })
    expect(cut(`${image(LONGEST - 999)}text`, 1000).shown).toHaveLength(1000)
    expect(cut(image(2 * LONGEST), 1000).shown).toHaveLength(1000)
  })
})

describe('any source', () => {
  const PIECES = [
    'text', ' ', '\n', '\n\n', '\r\n', '\r', '\r\n\r\n', '- ', '  - ', '1. ', '> ', '> [!NOTE]\n> ', '```', '```ts\n', '~~~\n',
    '    ', '\t', '# ', '===\n', '---\n', '|a|b|\n|-|:-|\n', '|1|2|\n', '\u{1F600}', '\uD83D', '\uDE00', '\0', 'ğ', '[a]: x\n', '[a]',
    '![i](data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP)', 'data:image/png;base64,iVBORw0KGgo=', '- [ ] ', '**', '`', '<b>', '\u2028', '\u0085',
  ]
  const ROUNDS = 3_000
  const MOST_PIECES = 30

  /** A fixed sequence of numbers from 0 to below 1, so a failure can be repeated. */
  function sequence(seed: number): () => number {
    let state = seed
    return () => {
      state = (state * 48_271) % 2_147_483_647
      return state / 2_147_483_647
    }
  }

  it('is cut into two parts that are the source again, without breaking a character, until nothing is left', () => {
    const next = sequence(20_261_228)
    const pick = (below: number) => Math.floor(next() * below)
    for (let round = 0; round < ROUNDS; round += 1) {
      const source = Array.from({ length: 1 + pick(MOST_PIECES) }, () => PIECES[pick(PIECES.length)]).join('')
      const limit = 2 + pick(source.length + 2)
      const { restStart, restPrefix } = parsePiece(md, source, limit, {})
      const context = JSON.stringify({ source, limit })
      if (restStart === null) {
        expect(restPrefix, context).toBe('')
        continue
      }
      expect(restStart, context).toBeGreaterThan(0)
      expect(restStart, context).toBeLessThan(source.length)
      expect(restPrefix === '' || isFencePrefix(restPrefix), context).toBe(true)
      expect(source.slice(restStart - 1, restStart + 1), context).not.toMatch(/^(?:\r\n|[\uD800-\uDBFF][\uDC00-\uDFFF])$/)
      // Asking for the rest comes to an end; `parts` throws when a rest is not shorter.
      expect(parts(source, limit).length, context).toBeGreaterThan(1)
    }
  })

  it('that is made of whole blocks looks the same in parts as in one', () => {
    const blocks = ['para\nmore', '# title', '- a\n- b\n\n  c', '> q\n> r', '> [!TIP]\n> t', '|a|\n|-|\n|1|', '```ts\nx\n\ny\n```', '- [x] done', '***']
    const source = `${blocks.join('\n\n')}\n`
    const whole = render(source).html
    for (let limit = 30; limit <= source.length; limit += 1) expect(parts(source, limit).join(''), String(limit)).toBe(whole)
  })
})
