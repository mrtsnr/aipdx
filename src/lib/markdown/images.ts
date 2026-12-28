/**
 * What an image address in Markdown stands for. An image may be shown only when its bytes are in the
 * source itself, in one of three formats and of a bounded size; an address elsewhere is never
 * requested, and only its host is told. The sanitizer decides with this; the worker uses it only to
 * keep payloads out of its output that would be refused anyway.
 */

/** Largest embedded image that may be shown, in bytes. */
export const MAX_IMAGE_BYTES = 262_144
/** Most pixels an embedded image may have; a file of a few bytes can declare billions. */
export const MAX_IMAGE_PIXELS = 16_777_216

export type ImageMimeType = 'image/png' | 'image/jpeg' | 'image/gif'

/** The checked parts of a `data:` address; an address is built from these, never from the source. */
export interface EmbeddedImage {
  readonly mimeType: ImageMimeType
  readonly base64: string
}

export type ImageVerdict =
  | { readonly kind: 'embedded'; readonly image: EmbeddedImage }
  | { readonly kind: 'remote'; readonly host: string }
  /** Embedded, but of another type, damaged or too large. */
  | { readonly kind: 'unsupported' }
  /** A path, a local file or anything else that is neither embedded nor on the web. */
  | { readonly kind: 'outside' }

interface ImageFormat {
  readonly signature: RegExp
  /** The number of pixels the file declares; NaN when it cannot be read. */
  readonly pixels: (bytes: string) => number
}

// Without the `u` flag, or `i` would let a letter outside ASCII stand for one in the prefix.
const DATA_IMAGE = /^data:(image\/(?:png|jpeg|gif));base64,/i
const BASE64 = /^[0-9A-Za-z+/]+={0,2}$/u
const PADDING_OR_END = /=|$/u
const DATA_PROTOCOL = 'data:'
const REMOTE_PROTOCOLS: readonly string[] = ['http:', 'https:']
// An address that takes the scheme of the page; on the web it leads to another host.
const NETWORK_PATH_PREFIX = '//'

// The declared type is only a claim: the bytes have to begin like a file of that type.
const FORMATS: Readonly<Record<ImageMimeType, ImageFormat>> = {
  'image/png': { signature: /^\x89PNG\r\n\x1a\n\0\0\0\rIHDR/u, pixels: pngPixels },
  'image/jpeg': { signature: /^\xff\xd8\xff/u, pixels: jpegPixels },
  'image/gif': { signature: /^GIF8[79]a/u, pixels: gifPixels },
}

const WORD = 65_536
const BYTE = 256

const PNG_WIDTH_AT = 16
const PNG_HEIGHT_AT = 20

const JPEG_FIRST_MARKER_AT = 2
const JPEG_MARK = 0xff
/** From a marker to the length of its segment, and to height and width in a frame header. */
const JPEG_LENGTH_AT = 2
const JPEG_HEIGHT_AT = 5
const JPEG_WIDTH_AT = 7

const GIF_WIDTH_AT = 6
const GIF_HEIGHT_AT = 8
const GIF_FLAGS_AT = 10
const GIF_HEADER_LENGTH = 13
const GIF_COLOR_BYTES = 3
const GIF_EXTENSION = '!'
const GIF_FRAME = ','
/** From the start of an extension to the length of its first part. */
const GIF_EXTENSION_PARTS_AT = 2
/** The extension with the timing of a frame; the format fixes the length of its first part. */
const GIF_CONTROL = 0xf9
const GIF_CONTROL_LENGTH = 4
/** The start of an extension that says how often an animation repeats, and the shortest part it may have. */
const GIF_LOOP = /^!\xff\x0b(?:NETSCAPE2\.0|ANIMEXTS1\.0)$/u
const GIF_LOOP_START_LENGTH = 14
const GIF_LOOP_PART_LENGTH = 3
/** From the start of a frame to its width and height. */
const GIF_FRAME_WIDTH_AT = 5
const GIF_FRAME_HEIGHT_AT = 7

/** Tells what the `src` of an image leads to. */
export function classifyImage(src: string): ImageVerdict {
  const image = embeddedImage(src)
  if (image !== null && isShowable(image)) return { kind: 'embedded', image }
  const url = absoluteUrl(src)
  if (url === null) return { kind: 'outside' }
  if (REMOTE_PROTOCOLS.includes(url.protocol)) return { kind: 'remote', host: url.host }
  return { kind: url.protocol === DATA_PROTOCOL ? 'unsupported' : 'outside' }
}

/** The parts of a `data:` address of an allowed type and size, before its bytes are looked at; otherwise null. */
export function embeddedImage(src: string): EmbeddedImage | null {
  const prefix = DATA_IMAGE.exec(src)
  if (prefix === null) return null
  const base64 = src.slice(prefix[0].length)
  if (!BASE64.test(base64) || decodedLength(base64) > MAX_IMAGE_BYTES) return null
  return { mimeType: prefix[1].toLowerCase() as ImageMimeType, base64 }
}

function isShowable({ mimeType, base64 }: EmbeddedImage): boolean {
  const { signature, pixels } = FORMATS[mimeType]
  const bytes = decoded(base64)
  if (bytes === null || !signature.test(bytes)) return false
  const count = pixels(bytes)
  return count > 0 && count <= MAX_IMAGE_PIXELS
}

function absoluteUrl(src: string): URL | null {
  try {
    return new URL(src.startsWith(NETWORK_PATH_PREFIX) ? `https:${src}` : src)
  } catch {
    return null
  }
}

function decodedLength(base64: string): number {
  return Math.floor((base64.search(PADDING_OR_END) * 3) / 4)
}

/** The bytes as a string of one character each, or null when the padding is wrong. */
function decoded(base64: string): string | null {
  try {
    return atob(base64)
  } catch {
    return null
  }
}

// Reading past the end gives NaN, which fails every comparison and so refuses the image.
function bigEndian16(bytes: string, at: number): number {
  return bytes.charCodeAt(at) * BYTE + bytes.charCodeAt(at + 1)
}

function bigEndian32(bytes: string, at: number): number {
  return bigEndian16(bytes, at) * WORD + bigEndian16(bytes, at + 2)
}

function littleEndian16(bytes: string, at: number): number {
  return bytes.charCodeAt(at) + bytes.charCodeAt(at + 1) * BYTE
}

function pngPixels(bytes: string): number {
  return bigEndian32(bytes, PNG_WIDTH_AT) * bigEndian32(bytes, PNG_HEIGHT_AT)
}

/** Goes from segment to segment up to the first frame header. */
function jpegPixels(bytes: string): number {
  let at = JPEG_FIRST_MARKER_AT
  // A length cut off makes `at` NaN, where charCodeAt reads the first byte again; the bound ends that.
  while (at < bytes.length && bytes.charCodeAt(at) === JPEG_MARK) {
    const marker = bytes.charCodeAt(at + 1)
    if (marker === JPEG_MARK) {
      at += 1
    } else if (isJpegFrame(marker)) {
      return bigEndian16(bytes, at + JPEG_HEIGHT_AT) * bigEndian16(bytes, at + JPEG_WIDTH_AT)
    } else if (hasJpegLength(marker)) {
      at += JPEG_LENGTH_AT + bigEndian16(bytes, at + JPEG_LENGTH_AT)
    } else {
      return Number.NaN
    }
  }
  return Number.NaN
}

/** Frame headers are C0 to CF, except the tables C4 and CC and the reserved C8. */
function isJpegFrame(marker: number): boolean {
  return marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc
}

/**
 * Whether a segment that can be skipped follows. D0 to D9 stand alone and DA begins the image data;
 * taking what follows them for a length would lead past the frame header a decoder reads.
 */
function hasJpegLength(marker: number): boolean {
  return marker >= 0xc4 && !(marker >= 0xd0 && marker <= 0xda)
}

/** A first frame larger than the size in the header counts too, since a decoder may grow the image to it. */
function gifPixels(bytes: string): number {
  let at = GIF_HEADER_LENGTH + gifColorsLength(bytes.charCodeAt(GIF_FLAGS_AT))
  while (bytes[at] === GIF_EXTENSION) at = gifExtensionEnd(bytes, at)
  if (bytes[at] !== GIF_FRAME) return Number.NaN
  const width = Math.max(littleEndian16(bytes, GIF_WIDTH_AT), littleEndian16(bytes, at + GIF_FRAME_WIDTH_AT))
  const height = Math.max(littleEndian16(bytes, GIF_HEIGHT_AT), littleEndian16(bytes, at + GIF_FRAME_HEIGHT_AT))
  return width * height
}

/** The top bit says that a color table follows the header, the lowest three how long it is. */
function gifColorsLength(flags: number): number {
  return (flags & 0x80) === 0 ? 0 : GIF_COLOR_BYTES * 2 ** ((flags & 0x07) + 1)
}

/**
 * An extension is a row of parts, each after its length; a length of zero ends it. NaN for a control or
 * loop extension with a part of a wrong length: WebKit reads the usual length there even if the part is
 * shorter, and so finds another first frame than this function would lead to.
 */
function gifExtensionEnd(bytes: string, start: number): number {
  let at = start + GIF_EXTENSION_PARTS_AT
  if (bytes.charCodeAt(start + 1) === GIF_CONTROL && bytes.charCodeAt(at) !== GIF_CONTROL_LENGTH) return Number.NaN
  const shortest = GIF_LOOP.test(bytes.slice(start, start + GIF_LOOP_START_LENGTH)) ? GIF_LOOP_PART_LENGTH : 1
  for (let length = bytes.charCodeAt(at); length > 0; length = bytes.charCodeAt(at)) {
    if (length < shortest) return Number.NaN
    at += length + 1
  }
  return at + 1
}
