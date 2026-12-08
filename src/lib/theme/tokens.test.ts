import { describe, expect, it } from 'vitest'
import tokensCss from './tokens.css?raw'

// WCAG 2.2 AA: 4.5:1 for text, 3:1 for focus indicators and other non-text marks.
const TEXT_CONTRAST = 4.5
const NON_TEXT_CONTRAST = 3

const TEXT_PAIRS = [
  ['--color-text', '--color-bg'],
  ['--color-text', '--color-surface'],
  ['--color-text-muted', '--color-bg'],
  ['--color-text-muted', '--color-surface'],
  ['--color-accent', '--color-bg'],
  ['--color-accent', '--color-surface'],
  ['--color-danger', '--color-bg'],
  ['--color-danger', '--color-surface'],
] as const

const NON_TEXT_PAIRS = [
  ['--color-focus', '--color-bg'],
  ['--color-focus', '--color-surface'],
] as const

type Palette = ReadonlyMap<string, string>

/** Colour tokens of the rule whose selector list contains `selector`. */
function palette(css: string, selector: string): Palette {
  const withoutComments = css.replace(/\/\*[\s\S]*?\*\//g, '')
  const rules = [...withoutComments.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
  const rule = rules.find(([, selectors]) => selectors.split(',').some((s) => s.trim() === selector))
  if (rule === undefined) throw new Error(`no rule for ${selector}`)
  return new Map([...rule[2].matchAll(/(--color-[\w-]+):\s*(#[0-9a-f]{6})\s*;/gi)].map(([, name, hex]) => [name, hex]))
}

function luminance(hex: string): number {
  const channels = [1, 3, 5].map((start) => Number.parseInt(hex.slice(start, start + 2), 16) / 255)
  const [r, g, b] = channels.map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

function contrast(foreground: string, background: string): number {
  const [light, dark] = [luminance(foreground), luminance(background)].sort((a, b) => b - a)
  return (light + 0.05) / (dark + 0.05)
}

const themes = [
  ['light', palette(tokensCss, ":root[data-theme='light']")],
  ['dark', palette(tokensCss, ":root[data-theme='dark']")],
] as const

describe('colour tokens', () => {
  it('computes contrast like WCAG', () => {
    expect(contrast('#000000', '#ffffff')).toBeCloseTo(21)
    expect(contrast('#777777', '#ffffff')).toBeCloseTo(4.48, 2)
  })

  it('define the same tokens in both themes', () => {
    const [[, light], [, dark]] = themes
    expect([...dark.keys()].sort()).toEqual([...light.keys()].sort())
    expect(light.size).toBeGreaterThan(0)
  })

  describe.each(themes)('%s theme', (_name, colours) => {
    const colour = (token: string): string => {
      const value = colours.get(token)
      if (value === undefined) throw new Error(`missing ${token}`)
      return value
    }

    it.each(TEXT_PAIRS)('%s on %s reaches the text contrast', (foreground, background) => {
      expect(contrast(colour(foreground), colour(background))).toBeGreaterThanOrEqual(TEXT_CONTRAST)
    })

    it.each(NON_TEXT_PAIRS)('%s on %s reaches the non-text contrast', (foreground, background) => {
      expect(contrast(colour(foreground), colour(background))).toBeGreaterThanOrEqual(NON_TEXT_CONTRAST)
    })
  })
})
