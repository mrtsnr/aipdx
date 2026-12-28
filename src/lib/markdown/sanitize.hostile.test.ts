/**
 * Synthetic hostile inputs with the exact output of each. The sanitizer gets worker HTML, so the
 * inputs are HTML that a worker taken over by its input could send, not Markdown. `hostile()` in an
 * input stands for a script; it must never run once the output is in the page.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { sanitizeMarkdownHtml, sanitizerConfig } from './sanitize'

type Case = readonly [name: string, input: string, output: string]

/** What stands for an image in the output. */
const blocked = (text: string) => `<span class="markdown-image">Remote image blocked: ${text}</span>`
const outside = '<span class="markdown-image">Image not shown: it is not part of the transcript</span>'
const unsupported = '<span class="markdown-image">Embedded image not shown: unsupported type or too large</span>'

const scripts: Case[] = [
  ['script', 'a<script>hostile()</script>b', 'ab'],
  ['script with a source', 'a<script src="https://evil.example/x.js"></script>b', 'ab'],
  ['script in upper case', 'a<SCRIPT>hostile()</SCRIPT>b', 'ab'],
  ['script never closed', 'a<script>hostile()', 'a'],
  ['script split by a script', 'a<scr<script>ipt>hostile()</scr</script>ipt>b', 'aipt&gt;hostile()ipt&gt;b'],
  ['event handlers', '<p onclick="hostile()" onmouseover=hostile() onfocus="hostile()">x</p>', '<p>x</p>'],
  ['event handler after a slash', '<p/onclick=hostile()>x</p>', '<p>x</p>'],
  ['event handler in mixed case', '<p oNcLiCk="hostile()">x</p>', '<p>x</p>'],
  ['event handler split by a line break', '<p onclick\n=\n"hostile()">x</p>', '<p>x</p>'],
  ['event handlers on code', '<pre onscroll="hostile()"><code onclick="hostile()">x</code></pre>', '<pre tabindex="0"><code>x</code></pre>'],
]

const addresses: Case[] = [
  ['javascript:', '<a href="javascript:hostile()">x</a>', '<a>x</a>'],
  ['javascript: in mixed case', '<a href="jAvAsCrIpT:hostile()">x</a>', '<a>x</a>'],
  ['javascript: after spaces', '<a href="  \n javascript:hostile()">x</a>', '<a>x</a>'],
  ['javascript: split by a tab', '<a href="java\tscript:hostile()">x</a>', '<a>x</a>'],
  ['javascript: split by a line break', '<a href="java\r\nscript\n:hostile()">x</a>', '<a>x</a>'],
  ['javascript: in decimal references', '<a href="&#106;&#97;vascript&#58;hostile()">x</a>', '<a>x</a>'],
  ['javascript: in hexadecimal references', '<a href="&#x6a&#x61vascript&#x3A;hostile()">x</a>', '<a>x</a>'],
  ['javascript: with named references', '<a href="java&Tab;script&colon;hostile&lpar;&rpar;">x</a>', '<a>x</a>'],
  ['javascript: after a control character', '<a href="&#1;javascript:hostile()">x</a>', '<a>x</a>'],
  ['javascript: with a comment for a host', '<a href="javascript://example.com/%0ahostile()">x</a>', '<a>x</a>'],
  ['data: page', '<a href="data:text/html,<script>hostile()</script>">x</a>', '<a>x</a>'],
  ['data: page in base64', '<a href="DATA:text/html;base64,PHNjcmlwdD4=">x</a>', '<a>x</a>'],
  ['data: image', '<a href="data:image/svg+xml,<svg onload=hostile()>">x</a>', '<a>x</a>'],
  ['vbscript:', '<a href="VbScRiPt:hostile()">x</a>', '<a>x</a>'],
  ['blob:', '<a href="blob:https://example.com/1">x</a>', '<a>x</a>'],
  ['view-source:', '<a href="view-source:https://example.com/">x</a>', '<a>x</a>'],
  ['script address inside a fragment', '<a href="#javascript:hostile()">x</a>', '<a href="#javascript:hostile()">x</a>'],
  ['two addresses, the first one counts', '<a href="javascript:hostile()" href="https://example.com/">x</a>', '<a>x</a>'],
  ['back slashes for slashes', '<a href="https:\\\\example.com\\a">x</a>', '<a href="https://example.com/a">x</a>'],
  ['a host that looks like another', '<a href="https://\u0430pple.example/">x</a>', '<a href="https://xn--pple-43d.example/">x</a>'],
]

const clobbering: Case[] = [
  ['id and name', '<a id="location" name="document" href="#a">x</a>', '<a href="#a">x</a>'],
  ['the names of document properties', '<p id="body">1</p><p id="cookie">2</p><p id="getElementById">3</p>', '<p>1</p><p>2</p><p>3</p>'],
  ['prototype names', '<p id="__proto__">1</p><p id="constructor">2</p><p name="__proto__">3</p>', '<p>1</p><p>2</p><p>3</p>'],
  ['a collection of one name', '<a id="config"></a><a id="config" name="url" href="https://evil.example/">x</a>', '<a></a><a href="https://evil.example/">x</a>'],
  ['prototype names as attributes', '<p __proto__="a" constructor="b" tostring="c">x</p>', '<p>x</p>'],
  ['prototype names as classes', '<p class="__proto__ constructor toString">x</p>', '<p>x</p>'],
  ['a form that hides its own attributes', '<form id="x" onclick="hostile()"><input name="attributes"><input name="parentNode">y</form>', 'y'],
]

const mutations: Case[] = [
  ['noscript', '<noscript><p title="</noscript><img src=x onerror=hostile()>">x</p></noscript>', '<p>x</p>'],
  ['style inside svg', '<svg></p><style><a id="</style><img src=1 onerror=hostile()>">', `<p></p>${outside}"&gt;`],
  ['title inside svg', '<svg><title><img src=x onerror=hostile()></title></svg>', ''],
  ['desc inside svg', '<svg><desc><p onclick="hostile()">x</p></desc></svg>', ''],
  ['foreignObject', '<svg><foreignObject><p onclick="hostile()">x</p></foreignObject></svg>', ''],
  ['math text integration point', '<math><mtext><table><mglyph><style><!--</style><img title="--&gt;&lt;img src=1 onerror=hostile()&gt;">', ''],
  ['math annotation', '<math><annotation-xml encoding="text/html"><p onclick="hostile()">x</p></annotation-xml></math>', ''],
  ['an allowed name in the svg namespace', '<svg><a href="https://evil.example/"><span>x</span></a></svg>', '<span>x</span>'],
  ['an allowed name in the math namespace', '<math><span class="line">x</span></math>', '<span class="line">x</span>'],
  ['nested forms', '<form><div></form><form><p>x</p></form>', '<div><p>x</p></div>'],
  ['template', '<template><script>hostile()</script><p>x</p></template>y', 'y'],
  ['template inside a table', '<table><template><tr onclick="hostile()"></tr></template><tr><td>x</td></tr></table>', '<table><tbody><tr><td>x</td></tr></tbody></table>'],
  ['comment closed early', 'a<!--><img src=x onerror=hostile()>-->b', `a${outside}--&gt;b`],
  ['comment closed with an exclamation mark', 'a<!-- --!><img src=x onerror=hostile()> -->b', `a${outside} --&gt;b`],
  ['comment never closed', 'a<!-- <p>x</p>', 'a'],
  ['processing instruction', 'a<?xml-stylesheet href="https://evil.example/x.css"?>b', 'ab'],
  ['CDATA section', 'a<![CDATA[<img src=x onerror=hostile()>]]>b', 'a]]&gt;b'],
  ['closing tag in an attribute', '<a href="#</style><img src=x onerror=hostile()>">x</a>', '<a>x</a>'],
  ['raw text elements', '<xmp><p onclick="hostile()">x</p></xmp><plaintext><p>y</p>', ''],
  ['noembed and noframes', '<noembed><img src=x onerror=hostile()></noembed><noframes><img src=x></noframes>', ''],
  ['content moved out of a table', '<table><p onclick="hostile()">x</p><tr><td>y</td></tr></table>', '<p>x</p><table><tbody><tr><td>y</td></tr></tbody></table>'],
]

const containers: Case[] = [
  ['base', '<base href="https://evil.example/"><a href="a">x</a>', '<a>x</a>'],
  ['meta refresh', '<meta http-equiv="refresh" content="0;url=https://evil.example/">x', 'x'],
  ['meta policy', '<meta http-equiv="Content-Security-Policy" content="script-src *">x', 'x'],
  ['link', '<link rel="stylesheet" href="https://evil.example/x.css"><link rel="dns-prefetch" href="//evil.example">x', 'x'],
  ['style', '<style>*{background:url(https://evil.example/x)}</style>x', 'x'],
  ['inline style', '<p style="position:fixed;inset:0;background:url(https://evil.example/x)">x</p>', '<p>x</p>'],
  ['iframe', '<iframe src="https://evil.example/" srcdoc="<script>hostile()</script>">x</iframe>y', 'y'],
  ['object and embed', '<object data="https://evil.example/x"><p>x</p></object><embed src="https://evil.example/x">', '<p>x</p>'],
  ['image', '<img src="https://evil.example/x.png" srcset="https://evil.example/y.png 2x" onerror="hostile()">', blocked('evil.example')],
  ['image under its old name', '<image src="https://evil.example/x.png" onerror="hostile()">', blocked('evil.example')],
  ['picture, video and audio', '<picture><source srcset="https://evil.example/x"></picture><video src="x" poster="y"></video><audio src="z"></audio>', ''],
  ['form with a button', '<form action="https://evil.example/"><button formaction="javascript:hostile()">x</button></form>', 'x'],
  ['inputs', '<input type="image" src="https://evil.example/x" onerror="hostile()"><input type="submit" formaction="javascript:hostile()"><input autofocus onfocus="hostile()">', ''],
  ['text area and select', '<textarea autofocus onfocus="hostile()">x</textarea><select onfocus="hostile()"><option>y</option></select>', 'xy'],
  ['details and dialog', '<details open ontoggle="hostile()"><summary>x</summary>y</details><dialog open>z</dialog>', 'xyz'],
  ['marquee and body handlers', '<marquee onstart="hostile()">x</marquee><body onload="hostile()">', 'x'],
  ['custom element', '<x-app onclick="hostile()">x</x-app>', 'x'],
  ['table background', '<table background="https://evil.example/x"><tr><td background="https://evil.example/y">x</td></tr></table>', '<table><tbody><tr><td>x</td></tr></tbody></table>'],
]

const images: Case[] = [
  ['http and https', '<img src="http://evil.example/x"><img src=https://evil.example/x>', blocked('evil.example') + blocked('evil.example')],
  ['the scheme of the page', '<img src="//evil.example/x">', blocked('evil.example')],
  ['back slashes for slashes', '<img src="https:\\\\evil.example\\x">', blocked('evil.example')],
  ['a name and a slash in odd places', '<ImG/sRc="https://evil.example/x"/onerror=hostile()/>', blocked('evil.example')],
  ['an address split by line breaks', '<img src="\nht\ntps://evil\n.example/x">', blocked('evil.example')],
  ['an address in character references', '<img src="&#104;ttps&colon;&sol;&sol;evil.example">', blocked('evil.example')],
  ['two addresses, the first one counts', '<img src="x" src="https://evil.example/x">', outside],
  ['only candidates', '<img srcset="https://evil.example/x 2x" sizes="100vw">', outside],
  ['attributes that load later', '<img loading="lazy" data-src="https://evil.example/x" lowsrc="https://evil.example/y" longdesc="https://evil.example/z">', outside],
  ['a map and a report', '<img src="x" ismap usemap="#m" attributionsrc="https://evil.example/x" crossorigin="use-credentials">', outside],
  ['javascript:', '<img src="javascript:hostile()"><img src="java&Tab;script:hostile()">', outside + outside],
  ['blob:, file: and the app', '<img src="blob:https://evil.example/1"><img src="file:///etc/passwd"><img src="tauri://localhost/x">', outside + outside + outside],
  ['SVG', '<img src="data:image/svg+xml,<svg onload=hostile()>"><img src="data:image/svg+xml;base64,PHN2Zy8+">', unsupported + unsupported],
  ['a page', '<img src="data:text/html,<script>hostile()</script>">', unsupported],
  ['WebP under the name of PNG', '<img src="data:image/png;base64,UklGRgABAABXRUJQVlA4IA==">', unsupported],
  ['a damaged payload', '<img src="data:image/png;base64,iVBORw0KGgo%3D"><img src="data:image/gif;base64,R0lGODlh=AAA">', unsupported + unsupported],
  ['a PNG that declares billions of pixels', '<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAA//8AAP//CAYAAAA=">', unsupported],
  ['markup in the description', '<img src="x" alt="<img src=x onerror=hostile()>">', outside.replace('</span>', ': &lt;img src=x onerror=hostile()&gt;</span>')],
  ['an end tag in the description', '<img src="x" alt="</span><script>hostile()</script>">', outside.replace('</span>', ': &lt;/span&gt;&lt;script&gt;hostile()&lt;/script&gt;</span>')],
  ['a picture with sources', '<picture><source srcset="https://evil.example/x"><source src="y"><img src="https://evil.example/z"></picture>', blocked('evil.example')],
  ['the old name of the element', '<image src="https://evil.example/x" href="y">', blocked('evil.example')],
  ['images of svg', '<svg><image href="https://evil.example/x" xlink:href="https://evil.example/y" onload="hostile()"/></svg>', ''],
  ['an image that ends svg', '<svg><g><img src="https://evil.example/x" onerror="hostile()"></g></svg>', blocked('evil.example')],
  ['a placeholder of the worker', '<span class="markdown-image markdown-image-embedded">Embedded image</span>', '<span>Embedded image</span>'],
]

const PAGE_EVENTS = ['click', 'mouseover', 'focus', 'error', 'load', 'toggle', 'scroll', 'start']
const LOADING_SELECTOR = '[src], [srcset], [style], [data], [poster], [background], img, link, style, script, iframe, object, embed'

let runs: number
let host: HTMLElement

/** Puts HTML into the live page, fires the usual events on every element and returns how often a script ran. */
function runsInPage(html: string): number {
  host.innerHTML = html
  for (const element of host.querySelectorAll('*')) {
    for (const name of PAGE_EVENTS) element.dispatchEvent(new Event(name, { bubbles: true, cancelable: true }))
  }
  return runs
}

beforeEach(() => {
  runs = 0
  // Inline handlers look names up on the document too; the window they see is not the test's own.
  Object.assign(document, { hostile: () => (runs += 1) })
  host = document.createElement('div')
  document.body.append(host)
})

afterEach(() => {
  host.remove()
  Reflect.deleteProperty(document, 'hostile')
})

describe('hostile HTML', () => {
  it('would run in this page if it were not cleaned', () => {
    expect(runsInPage('<p onclick="hostile()">x</p>')).toBe(1)
  })

  describe.each([
    ['scripts', scripts],
    ['addresses', addresses],
    ['clobbering', clobbering],
    ['mutations', mutations],
    ['containers and resources', containers],
    ['images', images],
  ])('%s', (_group, cases) => {
    it.each(cases)('%s', (_name, input, output) => {
      const cleaned = sanitizeMarkdownHtml(input)
      expect(cleaned).toBe(output)
      expect(runsInPage(cleaned)).toBe(0)
      // Parsed again as the page will parse it, the output stays as it is: nothing mutates into markup.
      expect(host.innerHTML).toBe(cleaned)
      expect(host.querySelectorAll(LOADING_SELECTOR)).toHaveLength(0)
      const { ALLOWED_TAGS, ALLOWED_ATTR } = sanitizerConfig()
      for (const element of host.querySelectorAll('*')) {
        expect(ALLOWED_TAGS).toContain(element.localName)
        for (const { name } of element.attributes) expect(ALLOWED_ATTR).toContain(name)
      }
    })
  })
})
