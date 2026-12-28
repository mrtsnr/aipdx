import { expect, it } from 'vitest'
import './client'
import markdownCss from './markdown.css?raw'
import { sanitizerRules } from './sanitize'

/** The classes of the renderer's own rules, as opposed to those of Shiki and the task list plugin. */
const CLASS_PREFIX = 'markdown-'
// These alerts look like every alert; only the kinds that warn have a colour of their own.
// An embedded image has the look of every placeholder; its class only tells which ones have an image.
const WITHOUT_OWN_RULE = ['markdown-alert-note', 'markdown-alert-tip', 'markdown-alert-important', 'markdown-image-embedded']

const GROUP = /\(\?:([^()]*)\)(\??)/u
const DIGITS = /\[(\d)-(\d)\]/u

/** The style rules of `css`, as the engine reads them. */
function styleRules(css: string): CSSStyleRule[] {
  const style = document.createElement('style')
  style.textContent = css
  document.head.append(style)
  const rules = [...(style.sheet?.cssRules ?? [])] as CSSStyleRule[]
  style.remove()
  return rules
}

function selectors(rule: CSSStyleRule): string[] {
  return rule.selectorText.split(',').map((selector) => selector.trim())
}

/** Every name a class pattern of the sanitizer matches; it may hold groups, optional ones too, and a range of digits. */
function namesOf(pattern: string): string[] {
  const group = GROUP.exec(pattern)
  if (group !== null) {
    const choices = [...group[1].split('|'), ...(group[2] === '?' ? [''] : [])]
    return choices.flatMap((choice) => namesOf(pattern.replace(group[0], choice)))
  }
  const digits = DIGITS.exec(pattern)
  if (digits === null) return [pattern]
  const [first, last] = [Number(digits[1]), Number(digits[2])]
  return Array.from({ length: last - first + 1 }, (_, index) => pattern.replace(digits[0], String(first + index)))
}

/** The names behind the sanitizer's own patterns, so a class added there is looked for here. */
function allowedNames(): string[] {
  const { classPatterns, placeholderClassPatterns } = sanitizerRules()
  const patterns = [...classPatterns, ...placeholderClassPatterns].map((text) => text.slice('/^'.length, -'$/u'.length))
  return [...new Set(patterns.filter((pattern) => pattern.startsWith(CLASS_PREFIX)).flatMap(namesOf))]
}

const rules = styleRules(markdownCss)

it('has a rule for every class of tables, alignment, alerts, headings and images that the sanitizer lets through', () => {
  const names = allowedNames()
  for (const name of names) expect(name).toMatch(/^[a-z]+(?:-[a-z0-9]+)+$/u)
  expect(names).toEqual(expect.arrayContaining(['markdown-table', 'markdown-align-right', 'markdown-alert', ...WITHOUT_OWN_RULE]))
  const styled = new Set(rules.flatMap(selectors))
  expect(names.filter((name) => !styled.has(`.${name}`)).sort()).toEqual([...WITHOUT_OWN_RULE].sort())
})

// The sanitizer makes exactly these two tab stops, so that the keyboard can scroll them.
it.each(['pre[tabindex]', '.markdown-table'])('lets %s scroll sideways', (selector) => {
  const values = rules.filter((rule) => selectors(rule).includes(selector)).map((rule) => rule.style.getPropertyValue('overflow-x'))
  expect(values).toEqual(['auto'])
})

// The class is all that is left of the alignment in the source, so its rule has to say the same side.
it.each(['left', 'center', 'right'])('aligns a column to the %s', (side) => {
  const values = rules.filter((rule) => selectors(rule).includes(`.markdown-align-${side}`)).map((rule) => rule.style.textAlign)
  expect(values).toEqual([side])
})

// Host and description can hold characters that turn the direction of the text around them.
it('keeps the direction of the text of a placeholder to itself', () => {
  const values = rules.filter((rule) => selectors(rule).includes('.markdown-image')).map((rule) => rule.style.getPropertyValue('unicode-bidi'))
  expect(values).toEqual(['isolate'])
})

it('comes into the page with the client', () => {
  const inPage = [...document.querySelectorAll('style')].map((style) => style.textContent)
  expect(inPage).toContain(markdownCss)
})
