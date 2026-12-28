import { describe, expect, it } from 'vitest'
import { classifyImage, embeddedImage, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, type ImageMimeType } from './images'

// Whole files of one pixel, as an encoder writes them.
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='
const GIF = 'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'

const word = (value: number) => [value >> 8, value & 0xff]
const wordLittle = (value: number) => [value & 0xff, value >> 8]
const text = (value: string) => [...value].map((character) => character.charCodeAt(0))

const PNG_START = [0x89, ...text('PNG\r\n\x1a\n'), 0, 0, 0, 13, ...text('IHDR')]
const JPEG_START = [0xff, 0xd8]
const WEBP_START = [...text('RIFF'), 0, 1, 0, 0, ...text('WEBPVP8 ')]

/** The start of a PNG with this size; sides may need all four bytes. */
function png(width: number, height: number): number[] {
  const long = (value: number) => [...word(Math.floor(value / 65_536)), ...word(value % 65_536)]
  return [...PNG_START, ...long(width), ...long(height)]
}

const segment = (marker: number, content: number[]) => [0xff, marker, ...word(content.length + 2), ...content]
const frame = (marker: number, width: number, height: number) =>
  segment(marker, [8, ...word(height), ...word(width), 1, 1, 0x11, 0])
const jpeg = (...segments: number[][]) => [...JPEG_START, ...segments.flat()]

interface GifParts {
  screen: [number, number]
  frame?: [number, number]
  flags?: number
  between?: number[]
}

function gif({ screen, frame: size, flags = 0, between = [] }: GifParts): number[] {
  const first = size === undefined ? [] : [...text(','), 0, 0, 0, 0, ...size.flatMap(wordLittle), 0]
  return [...text('GIF89a'), ...screen.flatMap(wordLittle), flags, 0, 0, ...between, ...first]
}

function base64(bytes: readonly number[]): string {
  return btoa(bytes.map((byte) => String.fromCharCode(byte)).join(''))
}

function address(type: string, bytes: readonly number[]): string {
  return `data:image/${type};base64,${base64(bytes)}`
}

/** `bytes` with zeros after them up to `length`. */
function padded(bytes: number[], length: number): number[] {
  return [...bytes, ...new Array<number>(length - bytes.length).fill(0)]
}

const kindOf = (src: string) => classifyImage(src).kind

describe('images on the web', () => {
  it.each([
    ['https://example.com/a.png', 'example.com'],
    ['http://example.com/a.png', 'example.com'],
    ['HTTPS://EXAMPLE.com/a.png?q=secret#f', 'example.com'],
    ['https://example.com:8443/a.png', 'example.com:8443'],
    ['https://example.com:443/a.png', 'example.com'],
    ['https://user:secret@example.com/a.png', 'example.com'],
    ['https://good.example@evil.example/a.png', 'evil.example'],
    ['https://\u0430pple.example/a.png', 'xn--pple-43d.example'],
    ['https:example.com/a.png', 'example.com'],
    ['https:\\\\example.com\\a.png', 'example.com'],
    ['\n ht\ttps://example.com/a.png', 'example.com'],
    ['//example.com/a.png', 'example.com'],
    ['//\u0430pple.example:81/a.png', 'xn--pple-43d.example:81'],
    ['https://[::1]:80/a.png', '[::1]:80'],
    ['https://127.1/a.png', '127.0.0.1'],
  ])('tells only the host of %j', (src, host) => {
    expect(classifyImage(src)).toEqual({ kind: 'remote', host })
  })
})

describe('images that are neither embedded nor on the web', () => {
  it.each([
    '', ' ', 'a.png', './a.png', '../a.png', '/a.png', '/home/me/a.png', 'C:\\a.png', '#a', '?a', '//', 'https://',
    'https://exa mple.com/a.png', 'file:///home/me/a.png', 'file://server/a.png', 'tauri://localhost/a.png',
    'asset://localhost/a.png', 'blob:https://example.com/1', 'javascript:alert(1)', 'vbscript:x', 'ftp://example.com/a.png',
    'about:blank', 'cid:a@example.com',
  ])('puts %j there', (src) => {
    expect(classifyImage(src)).toEqual({ kind: 'outside' })
  })
})

describe('embedded images', () => {
  it.each<[string, ImageMimeType, string]>([
    ['a PNG', 'image/png', PNG],
    ['a GIF', 'image/gif', GIF],
    ['a JPEG', 'image/jpeg', base64(jpeg(frame(0xc0, 1, 1)))],
  ])('may show %s and gives back its parts', (_name, mimeType, data) => {
    expect(classifyImage(`data:${mimeType};base64,${data}`)).toEqual({ kind: 'embedded', image: { mimeType, base64: data } })
  })

  it('reads the type in any case and writes it in lower case', () => {
    expect(classifyImage(`DATA:Image/PNG;Base64,${PNG}`)).toEqual({
      kind: 'embedded',
      image: { mimeType: 'image/png', base64: PNG },
    })
  })

  it('takes a payload without its padding', () => {
    expect(kindOf(`data:image/png;base64,${PNG.replace(/=+$/u, '')}`)).toBe('embedded')
  })

  it.each([
    ['WebP', `data:image/webp;base64,${base64(WEBP_START)}`],
    ['SVG', 'data:image/svg+xml;base64,PHN2Zy8+'],
    ['SVG as text', 'data:image/svg+xml,<svg onload="alert(1)"/>'],
    ['BMP', `data:image/bmp;base64,${PNG}`],
    ['AVIF', `data:image/avif;base64,${PNG}`],
    ['an unregistered name for JPEG', `data:image/jpg;base64,${base64(jpeg(frame(0xc0, 1, 1)))}`],
    ['a page', 'data:text/html,<script>alert(1)</script>'],
    ['a page in base64', `data:text/html;base64,${PNG}`],
    ['no type', `data:;base64,${PNG}`],
    ['nothing', 'data:'],
    ['two types', `data:image/png;image/svg+xml;base64,${PNG}`],
    ['a longer type', `data:image/pngx;base64,${PNG}`],
    ['a parameter', `data:image/png;charset=utf-8;base64,${PNG}`],
    ['a parameter after base64', `data:image/png;base64;x=y,${PNG}`],
    ['no base64', `data:image/png,${PNG}`],
    ['a letter that only looks like one of the prefix', `data:image/png;ba\u017fe64,${PNG}`],
    ['a space before the type', `data: image/png;base64,${PNG}`],
    ['a space before the address', ` data:image/png;base64,${PNG}`],
    ['a tab in the address', `da\tta:image/png;base64,${PNG}`],
  ])('refuses %s', (_name, src) => {
    expect(classifyImage(src)).toEqual({ kind: 'unsupported' })
  })

  it.each([
    ['no payload', ''],
    ['only padding', '=='],
    ['a space', `${PNG.slice(0, 40)} ${PNG.slice(40)}`],
    ['a line break', `${PNG.slice(0, 40)}\n${PNG.slice(40)}`],
    ['a line break at the end', `${PNG}\n`],
    ['a percent escape', PNG.replace('==', '%3D%3D')],
    ['the alphabet for addresses', PNG.replace('+', '-')],
    ['too much padding', `${PNG}=`],
    ['too little padding', PNG.slice(0, -1)],
    ['padding in the middle', `${PNG}${PNG}`],
    ['one character too many', `${PNG.slice(0, -2)}AAA`],
    ['a fragment', `${PNG}#a`],
  ])('refuses a payload with %s', (_name, data) => {
    expect(kindOf(`data:image/png;base64,${data}`)).toBe('unsupported')
  })
})

describe('the bytes of an embedded image', () => {
  const files: [string, number[]][] = [
    ['png', png(1, 1)],
    ['jpeg', jpeg(frame(0xc0, 1, 1))],
    ['gif', gif({ screen: [1, 1], frame: [1, 1] })],
    ['webp', padded(WEBP_START, 64)],
    ['svg', text('<svg xmlns="http://www.w3.org/2000/svg"/>')],
  ]

  it('have to be of the declared type', () => {
    for (const declared of ['png', 'jpeg', 'gif']) {
      for (const [actual, bytes] of files) {
        expect(kindOf(address(declared, bytes)), `${actual} as ${declared}`).toBe(actual === declared ? 'embedded' : 'unsupported')
      }
    }
  })

  // A size of one pixel can be read from both, so only their first bytes give them away.
  it('have to begin like the declared type even where a size can be read', () => {
    const webp = [...WEBP_START, 0, 0, 0, 1, 0, 0, 0, 1]
    const bitmap = [...text('BM'), ...frame(0xc0, 1, 1)]
    expect(kindOf(address('png', webp))).toBe('unsupported')
    expect(kindOf(address('jpeg', bitmap))).toBe('unsupported')
  })

  it('have to name the chunk with the size first in a PNG', () => {
    const [signature, size] = [PNG_START.slice(0, 12), png(1, 1).slice(16)]
    expect(kindOf(address('png', [...signature, ...text('IHDR'), ...size]))).toBe('embedded')
    expect(kindOf(address('png', [...signature, ...text('tEXt'), ...size]))).toBe('unsupported')
  })

  // Every shorter length is tried: a reader that takes a missing number for a position may never end.
  it.each([
    ['png', png(1, 1), 24],
    ['jpeg', jpeg(segment(0xe0, text('JFIF')), [0xff], segment(0xdb, [1]), frame(0xc0, 1, 1)), 25],
    ['gif', gif({ screen: [1, 1], frame: [1, 1], flags: 0x80, between: [0, 0, 0, 0, 0, 0, ...text('!'), 0xfe, 1, 9, 0] }), 33],
  ])('are refused when a %s ends before its size', (type, bytes, needed) => {
    expect(kindOf(address(type, bytes.slice(0, needed)))).toBe('embedded')
    for (let length = 1; length < needed; length += 1) {
      expect(kindOf(address(type, bytes.slice(0, length))), String(length)).toBe('unsupported')
    }
  })

  it('may be exactly as many as the limit', () => {
    const atLimit = address('png', padded(png(1, 1), MAX_IMAGE_BYTES))
    const overLimit = address('png', padded(png(1, 1), MAX_IMAGE_BYTES + 1))
    expect(MAX_IMAGE_BYTES).toBe(262_144)
    expect(kindOf(atLimit)).toBe('embedded')
    expect(kindOf(overLimit)).toBe('unsupported')
    // The payloads are equally long: only the padding tells them apart.
    expect(overLimit).toHaveLength(atLimit.length)
    expect(embeddedImage(atLimit)).not.toBeNull()
    expect(embeddedImage(overLimit)).toBeNull()
  })
})

describe('the size of an embedded image', () => {
  const SIDE = 4_096

  // Each builder makes a file that declares this size.
  const builders: [string, string, (width: number, height: number) => number[]][] = [
    ['a PNG', 'png', png],
    ['a JPEG', 'jpeg', (width, height) => jpeg(frame(0xc0, width, height))],
    ['a progressive JPEG', 'jpeg', (width, height) => jpeg(frame(0xc2, width, height))],
    ['the screen of a GIF', 'gif', (width, height) => gif({ screen: [width, height], frame: [1, 1] })],
    ['the first frame of a GIF', 'gif', (width, height) => gif({ screen: [1, 1], frame: [width, height] })],
  ]

  it.each(builders)('is limited in %s', (_name, type, build) => {
    expect(SIDE * SIDE).toBe(MAX_IMAGE_PIXELS)
    expect(kindOf(address(type, build(SIDE, SIDE)))).toBe('embedded')
    expect(kindOf(address(type, build(SIDE + 1, SIDE)))).toBe('unsupported')
    expect(kindOf(address(type, build(SIDE, SIDE + 1)))).toBe('unsupported')
    expect(kindOf(address(type, build(65_535, 65_535)))).toBe('unsupported')
    expect(kindOf(address(type, build(65_535, 256)))).toBe('embedded')
    expect(kindOf(address(type, build(256, 65_535)))).toBe('embedded')
  })

  it('counts all four bytes of the sides of a PNG', () => {
    expect(kindOf(address('png', png(65_536, 256)))).toBe('embedded')
    expect(kindOf(address('png', png(65_536, 257)))).toBe('unsupported')
    expect(kindOf(address('png', png(257, 65_536)))).toBe('unsupported')
    // The lower halves alone would be 257 by 1.
    expect(kindOf(address('png', png(257, 65_537)))).toBe('unsupported')
    expect(kindOf(address('png', png(0x7fff_ffff, 0x7fff_ffff)))).toBe('unsupported')
  })

  it.each([
    ['a PNG', address('png', png(0, 1))],
    ['a JPEG that gives its height later', address('jpeg', jpeg(frame(0xc0, 1, 0)))],
    ['a GIF', address('gif', gif({ screen: [0, 0], frame: [0, 0] }))],
  ])('may not be zero in %s', (_name, src) => {
    expect(kindOf(src)).toBe('unsupported')
  })

  it('takes the wider and the higher of the screen and the first frame of a GIF', () => {
    expect(kindOf(address('gif', gif({ screen: [65_535, 1], frame: [1, 257] })))).toBe('unsupported')
    expect(kindOf(address('gif', gif({ screen: [65_535, 1], frame: [1, 256] })))).toBe('embedded')
  })
})

describe('the way to the size of a JPEG', () => {
  const BIG = frame(0xc0, 65_535, 65_535)
  const SMALL = frame(0xc0, 1, 1)
  const verdictOf = (...segments: number[][]) => kindOf(address('jpeg', jpeg(...segments)))

  it('leads over other segments, tables and fill bytes', () => {
    const before = [segment(0xe0, text('JFIF\0')), segment(0xfe, text('note')), segment(0xc4, [1, 2]), segment(0xcc, [3]), segment(0xdb, [4])]
    expect(verdictOf(...before, [0xff, 0xff], SMALL)).toBe('embedded')
    expect(verdictOf(...before, [0xff, 0xff], BIG)).toBe('unsupported')
  })

  it('does not take a frame header inside another segment for the real one', () => {
    expect(verdictOf(segment(0xe1, SMALL), BIG)).toBe('unsupported')
    expect(verdictOf(segment(0xe1, BIG), SMALL)).toBe('embedded')
  })

  it.each([0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf])('ends at the first frame header, marker %i', (marker) => {
    expect(verdictOf(frame(marker, 65_535, 65_535), SMALL)).toBe('unsupported')
    expect(verdictOf(frame(marker, 1, 1), BIG)).toBe('embedded')
  })

  it.each([0xc4, 0xc8, 0xcc])('takes marker %i for a segment, not for a frame header', (marker) => {
    expect(verdictOf(frame(marker, 1, 1), BIG)).toBe('unsupported')
    expect(verdictOf(frame(marker, 65_535, 65_535), SMALL)).toBe('embedded')
  })

  // A decoder goes on right after these, so a length read there would lead past the frame header it finds.
  it.each([0x00, 0x01, 0x02, 0xbf, 0xd0, 0xd7, 0xd8, 0xd9, 0xda])('gives up at marker %i, which no length follows', (marker) => {
    expect(verdictOf(segment(marker, [0, 0]), SMALL)).toBe('unsupported')
  })

  it('gives up on bytes between segments and on lengths that lead nowhere', () => {
    expect(verdictOf(segment(0xe0, []), [0x00], SMALL)).toBe('unsupported')
    expect(verdictOf([0xff, 0xe0, 0, 0], SMALL)).toBe('unsupported')
    expect(verdictOf([0xff, 0xe0, 0, 1], SMALL)).toBe('unsupported')
    expect(verdictOf([0xff, 0xe0, 0xff, 0xff], SMALL)).toBe('unsupported')
  })
})

describe('the way to the first frame of a GIF', () => {
  const extension = (label: number, ...parts: number[][]) => [...text('!'), label, ...parts.flatMap((part) => [part.length, ...part]), 0]
  const colors = (bits: number) => ({ flags: 0x80 | bits, between: new Array<number>(3 * 2 ** (bits + 1)).fill(0x2c) })
  const verdictOf = (parts: Partial<GifParts>, size: [number, number]) =>
    kindOf(address('gif', gif({ screen: [1, 1], frame: size, ...parts })))

  it.each([0, 1, 6, 7])('leads over a color table of size %i', (bits) => {
    expect(verdictOf(colors(bits), [1, 1])).toBe('embedded')
    expect(verdictOf(colors(bits), [65_535, 65_535])).toBe('unsupported')
  })

  it('leads over extensions, whatever their parts hold', () => {
    const between = [...extension(0xf9, [0, 0, 0, 0]), ...extension(0xfe, text(',,,,,'), text('!!')), ...extension(0xff)]
    expect(verdictOf({ between }, [1, 1])).toBe('embedded')
    expect(verdictOf({ between }, [65_535, 65_535])).toBe('unsupported')
  })

  it('does not take a frame inside a later part of an extension for the real one', () => {
    const small = [...text(','), 0, 0, 0, 0, ...wordLittle(1), ...wordLittle(1), 0]
    expect(verdictOf({ between: extension(0xfe, [0], small) }, [65_535, 65_535])).toBe('unsupported')
  })

  // WebKit reads four bytes there even if the length is smaller, and then finds another first frame.
  // A longer one is refused as well: the format fixes the length.
  it.each([0, 1, 3, 5])('gives up at a control extension of length %i', (length) => {
    const between = [...text('!'), 0xf9, length, ...new Array<number>(length).fill(0), ...(length === 0 ? [] : [0])]
    expect(verdictOf({ between }, [1, 1])).toBe('unsupported')
  })

  // WebKit reads at least three bytes of every part of these two, also of a later one.
  it.each(['NETSCAPE2.0', 'ANIMEXTS1.0'])('gives up at a part of %s shorter than three bytes', (name) => {
    const loop = (...parts: number[][]) => verdictOf({ between: extension(0xff, text(name), ...parts) }, [1, 1])
    expect(loop([1, 0, 0])).toBe('embedded')
    expect(loop([1, 0])).toBe('unsupported')
    expect(loop([1])).toBe('unsupported')
    expect(loop([1, 0, 0], [1])).toBe('unsupported')
  })

  it('leads over short parts of other extensions', () => {
    const between = [...extension(0xff, text('EXAMPLE 1.0'), [1]), ...extension(0xfe, [1], [1, 2])]
    expect(verdictOf({ between }, [1, 1])).toBe('embedded')
  })

  it('has to end at a frame', () => {
    expect(kindOf(address('gif', gif({ screen: [1, 1] })))).toBe('unsupported')
    expect(verdictOf({ between: text(';') }, [1, 1])).toBe('unsupported')
    expect(verdictOf({ between: [0] }, [1, 1])).toBe('unsupported')
    expect(verdictOf({ between: [...text('!'), 0xfe, 200, 1] }, [1, 1])).toBe('unsupported')
  })

  it('reads the older version too', () => {
    const bytes = gif({ screen: [1, 1], frame: [1, 1] })
    expect(kindOf(address('gif', [...text('GIF87a'), ...bytes.slice(6)]))).toBe('embedded')
    expect(kindOf(address('gif', [...text('GIF88a'), ...bytes.slice(6)]))).toBe('unsupported')
  })
})
