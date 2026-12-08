import githubDark from 'shiki/themes/github-dark.mjs'
import githubLight from 'shiki/themes/github-light.mjs'
import { describe, expect, it } from 'vitest'
import { createShikiHighlighter } from './highlighter'
import { STARTUP_LANGUAGES } from './languages'
import { createMarkdownRenderer } from './renderer'
import shikiCss from './shiki.css?raw'
import { ShikiStyleSheet, type StyleSheetHost } from './styles'

const SHIKI_CSS =
  '.__shiki_2zefwf{--shiki-light:#D73A49;--shiki-dark:#F97583}' +
  '.__shiki_18d7xz{--shiki-light:#24292e;--shiki-dark:#e1e4e8;--shiki-light-bg:#fff;--shiki-dark-bg:#24292e}' +
  '.__shiki_1abc{--shiki-light:#B31D28;--shiki-light-font-style:italic;--shiki-dark:#FDAEB7;--shiki-dark-font-style:italic}'

const RULE = '.__shiki_a{--shiki-light:#000;--shiki-dark:#fff}'

function setup() {
  const host: StyleSheetHost = { adoptedStyleSheets: [] }
  return { host, sheet: new ShikiStyleSheet(host) }
}

function cssText(host: StyleSheetHost): string {
  expect(host.adoptedStyleSheets).toHaveLength(1)
  return [...host.adoptedStyleSheets[0].cssRules].map((rule) => rule.cssText).join('\n')
}

describe('ShikiStyleSheet', () => {
  it('adopts one sheet with the colour classes', () => {
    const { host, sheet } = setup()
    expect(sheet.add(SHIKI_CSS)).toBe(true)
    const text = cssText(host)
    expect(text).toContain('.__shiki_2zefwf')
    expect(text).toContain('.__shiki_1abc')
    expect(host.adoptedStyleSheets[0].cssRules).toHaveLength(3)
  })

  it('keeps a single sheet and does not repeat rules', () => {
    const { host, sheet } = setup()
    sheet.add(SHIKI_CSS)
    sheet.add('.__shiki_2zefwf{--shiki-light:#D73A49;--shiki-dark:#F97583}')
    sheet.add('.__shiki_new{--shiki-light:#000;--shiki-dark:#fff}')
    const text = cssText(host)
    expect(text.match(/__shiki_2zefwf/gu)).toHaveLength(1)
    expect(text).toContain('.__shiki_new')
  })

  it('accepts an empty string without adopting a sheet', () => {
    const { host, sheet } = setup()
    expect(sheet.add('')).toBe(true)
    expect(host.adoptedStyleSheets).toHaveLength(0)
  })

  it.each([
    ['remote background', '.__shiki_a{--shiki-light-bg:url(https://evil.example/x.png)}'],
    ['background shorthand', '.__shiki_a{background:url(https://evil.example/x.png)}'],
    ['a plain colour property', '.__shiki_a{color:#000}'],
    ['a page variable', '.__shiki_a{--color-bg:#000}'],
    ['import', '@import url(https://evil.example/x.css);'],
    ['other selector', 'body{--shiki-light:#000}'],
    ['selector list', '.__shiki_a,body{--shiki-light:#000}'],
    ['descendant selector', 'body .__shiki_a{--shiki-light:#000}'],
    ['nested braces', '.__shiki_a{--shiki-light:#000}}body{display:none}'],
    ['missing close', '.__shiki_a{--shiki-light:#000'],
    ['unknown property', '.__shiki_a{content:"x"}'],
    ['expression', '.__shiki_a{--shiki-light:expression(alert(1))}'],
    ['font face', '@font-face{src:url(https://evil.example/f.woff)}'],
    ['declarations without separator', '.__shiki_a{--shiki-light:#000--shiki-dark:#fff}'],
    ['empty rule', '.__shiki_a{}'],
    ['important', '.__shiki_a{--shiki-light:#000 !important}'],
    ['five hex digits', '.__shiki_a{--shiki-light:#12345}'],
    ['nine hex digits', '.__shiki_a{--shiki-light:#123456789}'],
    ['comment before a rule', '/**/.__shiki_a{--shiki-light:#000}'],
    ['comment inside a rule', '.__shiki_a{/*}*/--shiki-light:#000}'],
    ['escaped selector', '.\\5f_shiki_a{--shiki-light:#000}'],
    ['escaped value', '.__shiki_a{--shiki-light:\\23 000}'],
    ['escaped brace', '.__shiki_a{--shiki-light:#000\\}html{display:none}'],
    ['line break between rules', `\n${RULE}`],
    ['space before a declaration', '.__shiki_a{ --shiki-light:#000}'],
    ['upper-case class', '.__shiki_A{--shiki-light:#000}'],
    // Only Shiki's own token classes: the variables must not reach any other element.
    ['the line class', '.line{--shiki-light:#000}'],
    ['the code block class', '.shiki{--shiki-light:#000}'],
    ['an app class', '.app{--shiki-light:#000}'],
    ['a near miss of the prefix', '._shiki_a{--shiki-light:#000}'],
    ['the bare prefix', '.__shiki_{--shiki-light:#000}'],
  ])('rejects %s and adds nothing', (_name, css) => {
    const { host, sheet } = setup()
    expect(sheet.add(`${SHIKI_CSS}${css}`)).toBe(false)
    expect(sheet.add(`${css}${SHIKI_CSS}`)).toBe(false)
    expect(sheet.add(`${SHIKI_CSS}${css}${SHIKI_CSS}`)).toBe(false)
    expect(host.adoptedStyleSheets).toHaveLength(0)
  })

  // Text in front of a valid rule used to be checked only from the last closing brace on.
  it.each([
    ['a page rule', `html{background-image:url(https://e.example/x);${RULE}`],
    ['an import', `@import url(https://e.example/x.css);${RULE}`],
    ['a universal rule', `*{display:none;${RULE}`],
    ['a selector in front', `x ${RULE}`],
    ['a comment hiding a brace', `/*}*/${RULE}`],
    ['a trailing rule', `${RULE}html{display:none}`],
    ['trailing text', `${RULE}x`],
  ])('rejects %s around valid rules', (_name, css) => {
    const { host, sheet } = setup()
    expect(sheet.add(css)).toBe(false)
    expect(host.adoptedStyleSheets).toHaveLength(0)
  })

  it('accepts the class CSS Shiki writes for every startup language', async () => {
    const highlighter = await createShikiHighlighter()
    for (const lang of STARTUP_LANGUAGES) await highlighter.prepareLanguage(lang)
    const render = createMarkdownRenderer(highlighter)
    const sample = '# heading *em* **strong** [l](u)\n// note\nif (x) { return "s" + 1 } else <a>b</a> true null'
    const output = await render(STARTUP_LANGUAGES.map((lang) => `\`\`\`${lang}\n${sample}\n\`\`\`\n`).join(''))
    expect(output.html.match(/<pre class="shiki /gu)).toHaveLength(STARTUP_LANGUAGES.length)
    expect(output.css).toContain('--shiki-light-font-style:italic')
    expect(setup().sheet.add(output.css)).toBe(true)
  })
})

describe('colour rules for highlighted code', () => {
  it('picks the light or dark variable with light-dark(), never by theme attribute', () => {
    expect(shikiCss).toContain('color: light-dark(var(--shiki-light), var(--shiki-dark));')
    expect(shikiCss).toContain('background-color: light-dark(var(--shiki-light-bg), var(--shiki-dark-bg));')
    const rules = shikiCss.replace(/\/\*[\s\S]*?\*\//gu, '')
    expect(rules).not.toContain('data-theme')
    expect(rules).not.toContain('!important')
  })

  it('may use the light font styles for both themes because the themes agree on them', () => {
    const fontStyles = (theme: typeof githubLight) =>
      (theme.tokenColors ?? [])
        .filter(({ settings }) => settings.fontStyle !== undefined)
        .map(({ scope, settings }) => [scope, settings.fontStyle])
    expect(fontStyles(githubDark)).toEqual(fontStyles(githubLight))
    expect(shikiCss).toContain('font-style: var(--shiki-light-font-style);')
  })
})
