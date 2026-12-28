import { describe, expect, it } from 'vitest'
import { en } from '../i18n/messages'
import { MAX_IMAGE_BYTES } from './images'
import { createMarkdownRenderer } from './renderer'
import { MAX_EMBEDDED_LENGTH } from './rules'
import { sanitizeMarkdown, sanitizeMarkdownHtml } from './sanitize'

const EMBEDDED = en['markdown.image.embedded']
const UNSUPPORTED = en['markdown.image.unsupported']
const OUTSIDE = en['markdown.image.outside']
const SECRET = 'canary-7f3a'

const render = createMarkdownRenderer(null)

/** The payload of a small PNG that is `width` pixels wide, so images can be told apart. */
function pngOf(width: number, length = 24): string {
  const start = `\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0${String.fromCharCode(width >> 8, width & 0xff)}\0\0\0\x01`
  return btoa(start.padEnd(length, '\0'))
}

const widthOf = (base64: string) => atob(base64).charCodeAt(18) * 256 + atob(base64).charCodeAt(19)
const embedded = (width: number) => `data:image/png;base64,${pngOf(width)}`
const placeholder = (text: string) => `<span class="markdown-image">${text}</span>`
const shownPlaceholder = (text: string) => `<span class="markdown-image markdown-image-embedded">${text}</span>`

/** HTML parsed and put into the live page, as it will be shown. */
function inPage(html: string): HTMLElement {
  const host = document.createElement('div')
  host.innerHTML = html
  return host
}

/** Markdown through both halves of the pipeline. */
const show = (markdown: string) => sanitizeMarkdown(render(markdown).html)

const LOADING_TAGS = ['img', 'image', 'picture', 'source', 'svg', 'video', 'audio', 'object', 'embed', 'iframe', 'link', 'style']
const PLAIN_ATTRIBUTES = ['class', 'tabindex', 'type', 'checked', 'disabled']

/** Everything in the page that could load a resource or hold an address, apart from the target of a link. */
function loadingMarkup(host: HTMLElement): string[] {
  const found = [...host.querySelectorAll('*')].filter((element) => {
    const isLink = element.localName === 'a'
    const names = [...element.attributes].map(({ name }) => name)
    return LOADING_TAGS.includes(element.localName) || names.some((name) => !PLAIN_ATTRIBUTES.includes(name) && !(isLink && name === 'href'))
  })
  return found.map((element) => element.outerHTML)
}

describe('the text in place of an image', () => {
  it('says what stood there', () => {
    expect(sanitizeMarkdownHtml('<img src="https://example.com/a.png">')).toBe(placeholder('Remote image blocked: example.com'))
    expect(sanitizeMarkdownHtml(`<img src="${embedded(1)}">`)).toBe(shownPlaceholder('Embedded image'))
    expect(sanitizeMarkdownHtml('<img src="data:image/webp;base64,AAAA">')).toBe(
      placeholder('Embedded image not shown: unsupported type or too large'),
    )
    expect(sanitizeMarkdownHtml('<img src="a.png">')).toBe(placeholder('Image not shown: it is not part of the transcript'))
  })

  it('ends with the description, as text', () => {
    expect(sanitizeMarkdownHtml('<img src="https://example.com/a.png" alt=" A &amp; &lt;b onclick=x&gt;B&lt;/b&gt; ">')).toBe(
      placeholder('Remote image blocked: example.com: A &amp; &lt;b onclick=x&gt;B&lt;/b&gt;'),
    )
    expect(sanitizeMarkdownHtml(`<img src="${embedded(1)}" alt="chart">`)).toBe(shownPlaceholder('Embedded image: chart'))
  })

  it.each(['', ' alt', ' alt=""', ' alt=" \n "'])('has nothing after it without a description, given <img%s>', (attribute) => {
    expect(sanitizeMarkdownHtml(`<img src="a.png"${attribute}>`)).toBe(placeholder(OUTSIDE))
  })

  it('does not fill in names in braces that the description holds', () => {
    expect(sanitizeMarkdownHtml('<img src="https://example.com/" alt="{host} {status} {description} $& $1">')).toBe(
      placeholder('Remote image blocked: example.com: {host} {status} {description} $&amp; $1'),
    )
  })

  it('holds nothing of the address but the host, and nothing else of the image', () => {
    const address = `https://${SECRET}:${SECRET}@example.com/${SECRET}?q=${SECRET}#${SECRET}`
    const html = sanitizeMarkdownHtml(
      `<img src="${address}" srcset="${address} 2x" title="${SECRET}" id="${SECRET}" class="${SECRET} line" data-x="${SECRET}" onerror="${SECRET}">` +
        `<img src="/home/${SECRET}/a.png"><img src="data:image/svg+xml,${SECRET}"><img src="javascript:${SECRET}">`,
    )
    expect(html).toBe(
      placeholder('Remote image blocked: example.com') + placeholder(OUTSIDE) + placeholder(UNSUPPORTED) + placeholder(OUTSIDE),
    )
  })
})

describe('the classes of a placeholder', () => {
  // Otherwise content could pass for a placeholder and take the image of another.
  it.each(['markdown-image', 'markdown-image-embedded', 'markdown-image markdown-image-embedded'])('are dropped from other elements: %s', (name) => {
    expect(sanitizeMarkdown(`<span class="${name}">Embedded image</span><p class="${name} line">x</p>`)).toEqual({
      html: '<span>Embedded image</span><p class="line">x</p>',
      images: [],
    })
  })

  it('go when the output is cleaned again', () => {
    expect(sanitizeMarkdownHtml(sanitizeMarkdownHtml('<img src="a.png">'))).toBe(`<span>${OUTSIDE}</span>`)
  })

  it('stay on a placeholder whose surroundings are taken apart', () => {
    expect(sanitizeMarkdown(`<b><i>a<img src="${embedded(3)}">b</i></b>`)).toEqual({
      html: `a${shownPlaceholder(EMBEDDED)}b`,
      images: [{ mimeType: 'image/png', base64: pngOf(3) }],
    })
  })
})

describe('the images handed out', () => {
  /** The nth image and the nth placeholder have to be of the same source image; the description says which one that is. */
  function expectSameOrder({ html, images }: ReturnType<typeof sanitizeMarkdown>, widths: number[]): void {
    const texts = [...inPage(html).querySelectorAll('.markdown-image-embedded')].map((element) => element.textContent)
    expect(texts).toEqual(widths.map((width) => `${EMBEDDED}: ${width}`))
    expect(images.map(({ base64 }) => widthOf(base64))).toEqual(widths)
  }

  const image = (width: number) => `<img alt="${width}" src="${embedded(width)}">`

  it('are the ones that may be shown, in the order of their placeholders', () => {
    const refused = '<img src="https://example.com/a.png"><img src="a.png"><img src="data:image/webp;base64,AAAA">'
    expectSameOrder(sanitizeMarkdown(refused + image(1) + refused + image(2) + image(3) + refused), [1, 2, 3])
  })

  it.each([
    ['removed with an element', `${image(1)}<svg><desc>${image(2)}</desc></svg><template>${image(3)}</template><video>${image(4)}</video>${image(5)}`, [1, 5]],
    ['in elements that are taken apart', `<section>${image(1)}<b>${image(2)}<i>${image(3)}</i></b></section>${image(4)}`, [1, 2, 3, 4]],
    ['in a picture', `<picture><source srcset="x">${image(1)}</picture>${image(2)}`, [1, 2]],
    ['in links, lists and quotes', `<ul><li><a href="#a">${image(1)}</a></li></ul><blockquote>${image(2)}</blockquote>${image(3)}`, [1, 2, 3]],
    ['moved out of a table', `<table><tr><td>${image(1)}</td></tr>${image(2)}</table>${image(3)}`, [2, 1, 3]],
    ['after a removed input', `<input>${image(1)}<input type="checkbox">${image(2)}`, [1, 2]],
    ['twice the same', image(1) + image(1), [1, 1]],
  ])('keep their order when some are %s', (_name, html, widths) => {
    expectSameOrder(sanitizeMarkdown(html), widths)
  })

  it('are of one call only', () => {
    const first = sanitizeMarkdown(image(1))
    expect(sanitizeMarkdown('<p>a</p>').images).toEqual([])
    expect(sanitizeMarkdown('a').images).toEqual([])
    expectSameOrder(sanitizeMarkdown(image(2)), [2])
    expectSameOrder(first, [1])
  })
})

describe('images in Markdown', () => {
  it.each([
    ['on the web', '![a](https://example.com/a.png)', 'Remote image blocked: example.com: a'],
    ['on the web, with a title', '![a](https://example.com/a.png "secret title")', 'Remote image blocked: example.com: a'],
    ['on the web, in Unicode', '![a](https://\u0430pple.example/a.png)', 'Remote image blocked: xn--pple-43d.example: a'],
    ['on the host of a network path', '![](//example.com/a.png)', 'Remote image blocked: example.com'],
    ['given by reference', '![a][r]\n\n[r]: http://example.com:81/a.png', 'Remote image blocked: example.com:81: a'],
    ['given by its own name', '![r]\n\n[r]: http://example.com/', 'Remote image blocked: example.com: r'],
    ['in a file', '![a](docs/a.png)', `${OUTSIDE}: a`],
    ['without an address', '![a]()', `${OUTSIDE}: a`],
    ['with markup in its description', '![a **b** `c` ![d](x)](y)', `${OUTSIDE}: a b c d`],
    ['with HTML in its description', '![<img src=x onerror=alert(1)>](y)', `${OUTSIDE}: &lt;img src=x onerror=alert(1)&gt;`],
    ['of type WebP', '![a](data:image/webp;base64,AAAA)', `${UNSUPPORTED}: a`],
    ['of type SVG', '![a](data:image/svg+xml;base64,PHN2Zy8+)', `${UNSUPPORTED}: a`],
    ['of type SVG, in upper case', '![a](DATA:IMAGE/SVG+XML,x)', `${UNSUPPORTED}: a`],
    ['of type BMP, by reference', '![a][r]\n\n[r]: data:image/bmp;base64,AAAA', `${UNSUPPORTED}: a`],
    ['of a wrong type', `![a](data:image/gif;base64,${pngOf(1)})`, `${UNSUPPORTED}: a`],
  ])('become a placeholder when %s', (_name, markdown, text) => {
    expect(show(markdown)).toEqual({ html: `<p>${placeholder(text)}</p>\n`, images: [] })
  })

  it('become a placeholder and an image when they may be shown', () => {
    expect(show(`a ![b](${embedded(7)}) c`)).toEqual({
      html: `<p>a ${shownPlaceholder('Embedded image: b')} c</p>\n`,
      images: [{ mimeType: 'image/png', base64: pngOf(7) }],
    })
  })

  it('leave the link around them', () => {
    expect(show(`[![a](https://img.example/a.png)](https://example.com) [![b](${embedded(2)})](#b)`).html).toBe(
      `<p><a href="https://example.com/">${placeholder('Remote image blocked: img.example: a')}</a> ` +
        `<a href="#b">${shownPlaceholder('Embedded image: b')}</a></p>\n`,
    )
  })

  // markdown-it takes neither for an image, so they stay in the text as they were written.
  it.each(['![a](javascript:alert(1))', '![a](file:///home/me/a.png)', '![a](data:text/html,x)', '`![a](https://example.com/a.png)`'])(
    'stay text: %s',
    (markdown) => {
      expect(show(markdown).html).not.toContain('<span')
      expect(inPage(show(markdown).html).textContent.trim()).toBe(markdown.replaceAll('`', ''))
    },
  )

  it('stay text when they are HTML', () => {
    const markup = '<img src="https://example.com/a.png"><picture><source srcset="x"></picture><svg><image href="x"/></svg>'
    const host = inPage(show(markup).html)
    expect(host.textContent.trim()).toBe(markup)
    expect(host.querySelectorAll('span, img, picture, svg')).toHaveLength(0)
  })

  it('may be shown up to the size limit, through the worker too', () => {
    const atLimit = show(`![a](data:image/png;base64,${pngOf(1, MAX_IMAGE_BYTES)})`)
    expect(atLimit.images.map(({ base64 }) => atob(base64).length)).toEqual([262_144])
    expect(show(`![a](data:image/png;base64,${pngOf(1, MAX_IMAGE_BYTES + 1)})`)).toEqual({
      html: `<p>${placeholder(`${UNSUPPORTED}: a`)}</p>\n`,
      images: [],
    })
  })
})

describe('payloads in the output of the worker', () => {
  const addresses = (markdown: string) =>
    [...inPage(render(markdown).html).querySelectorAll('img')].map((image) => image.getAttribute('src') ?? '')

  it('are left out when the image would be refused for its type or size', () => {
    const refused = ['data:image/webp;base64,AAAA', 'data:image/svg+xml,x', `data:image/png;base64,${pngOf(1, MAX_IMAGE_BYTES + 1)}`]
    expect(addresses(refused.map((src) => `![a](${src})`).join('\n'))).toEqual(['data:', 'data:', 'data:'])
  })

  it('stay when the image may be shown, and so do other addresses', () => {
    const kept = [embedded(1), 'https://example.com/a.png', 'a.png', 'https://example.com/data:image/webp']
    expect(addresses(kept.map((src) => `![a](${src})`).join('\n\n'))).toEqual(kept)
  })

  it('are left out past the length for one block, and later ones that fit still stay', () => {
    const prefix = 'data:image/png;base64,'
    const half = prefix.padEnd(MAX_EMBEDDED_LENGTH / 2, 'A')
    // By reference, so the source is short however often a payload comes back.
    const references = `\n\n[half]: ${half}\n[more]: ${half}A\n[small]: ${embedded(1)}\n`
    const kept = (names: string[]) => addresses(names.map((name) => `![${name}]`).join(' ') + references).map((src) => src.length > 'data:'.length)
    expect(MAX_EMBEDDED_LENGTH).toBe(524_288)
    expect(kept(['half', 'half'])).toEqual([true, true])
    expect(kept(['half', 'half', 'small', 'half'])).toEqual([true, true, false, false])
    expect(kept(['half', 'more', 'small', 'more'])).toEqual([true, false, true, false])
  })
})

describe('any mix of images', () => {
  const seeds = Array.from({ length: 8 }, (_, index) => index + 1)

  /** A repeatable source of choices. */
  function choices(seed: number): <T>(from: readonly T[]) => T {
    let state = seed
    return (from) => {
      state = (state * 48_271) % 2_147_483_647
      return from[state % from.length]
    }
  }

  const sources = [
    `https://example.com/${SECRET}.png`, `http://${SECRET}@example.com/`, `//example.com/${SECRET}`, `/${SECRET}.png`, `${SECRET}.png`,
    `file:///${SECRET}`, `javascript:'${SECRET}'`, `data:image/svg+xml,${SECRET}`, `data:image/webp;base64,${SECRET}`, `data:text/html,${SECRET}`,
    `DATA:image/png;base64,${SECRET}`, `blob:https://example.com/${SECRET}`, '', 'data:', `\n https://example.com/${SECRET}`,
  ]
  const wrappers = [
    ['', ''], ['<p>', '</p>'], ['<a href="#a">', '</a>'], ['<a href="https://example.com/">', '</a>'], ['<b>', '</b>'], ['<picture>', '</picture>'],
    ['<picture><source srcset="https://example.com/x">', '</picture>'], ['<svg>', '</svg>'], ['<svg><foreignObject>', '</foreignObject></svg>'],
    ['<math><mtext>', '</mtext></math>'], ['<template>', '</template>'], ['<table><tr><td>', '</td></tr></table>'], ['<ul><li>', '</li></ul>'],
    ['<span class="markdown-image markdown-image-embedded">', '</span>'], ['<video poster="x">', '</video>'], ['<pre>', '</pre>'],
    ['<noscript>', '</noscript>'], ['<form><button>', '</button></form>'], ['<!--', '-->'], ['<x-app src="x">', '</x-app>'],
  ]
  const spellings = ['src', 'SRC', 'onerror="x" src', 'srcset="https://example.com/x 2x" src', 'loading=lazy src', 'src="a.png" src', 'data-src']

  it.each(seeds)('leaves nothing that loads and keeps images and placeholders together, seed %i', (seed) => {
    const pick = choices(seed)
    let embeddedCount = 0
    const element = (): string => {
      if (pick([0, 1, 2]) > 0) return `<img alt="x" ${pick(spellings)}="${pick(sources)}">`
      embeddedCount += 1
      return `<img alt="${embeddedCount}" src="${embedded(embeddedCount)}">`
    }
    const part = (depth: number): string => {
      const [open, close] = pick(wrappers)
      return open + (depth === 0 ? element() : part(depth - 1) + element() + part(depth - 1)) + close
    }
    let shown = 0
    for (let round = 0; round < 40; round += 1) {
      const input = part(pick([0, 1, 2]))
      const { html, images } = sanitizeMarkdown(input)
      const host = inPage(html)
      expect(loadingMarkup(host), input).toEqual([])
      expect(html, input).not.toContain(SECRET)
      const texts = [...host.querySelectorAll('.markdown-image-embedded')].map((item) => item.textContent)
      expect(texts, input).toEqual(images.map(({ base64 }) => `${EMBEDDED}: ${widthOf(base64)}`))
      shown += images.length
    }
    expect(shown).toBeGreaterThan(0)
  })

  it.each(seeds)('does the same for Markdown, seed %i', (seed) => {
    const pick = choices(seed)
    const allowed = sources.filter((src) => !/^(?:file:|javascript:|data:text|data:$)|\s/u.test(src))
    const shapes = [
      (src: string, alt: string) => `![${alt}](${src})`,
      (src: string, alt: string) => `[![${alt}](${src})](https://example.com/)`,
      (src: string, alt: string) => `- [ ] ![${alt}](<${src}>)\n`,
      (src: string, alt: string) => `> [!NOTE]\n> # ![${alt}](${src} "${SECRET}")\n`,
      (src: string, alt: string) => `\n\n|a|\n|-|\n|![${alt}](${src})|\n\n`,
    ]
    const images = Array.from({ length: 60 }, (_, index) => (pick([0, 1]) === 0 ? embedded(index + 1) : pick(allowed)))
    const result = show(images.map((src, index) => pick(shapes)(src, String(index + 1))).join('\n\n'))
    const host = inPage(result.html)
    expect(loadingMarkup(host)).toEqual([])
    expect(result.html).not.toContain(SECRET)
    expect(host.querySelectorAll('.markdown-image')).toHaveLength(images.length)
    const texts = [...host.querySelectorAll('.markdown-image-embedded')].map((item) => item.textContent)
    expect(texts).toEqual(result.images.map(({ base64 }) => `${EMBEDDED}: ${widthOf(base64)}`))
    expect(texts).toHaveLength(images.filter((src) => src.startsWith('data:image/png')).length)
  })
})
