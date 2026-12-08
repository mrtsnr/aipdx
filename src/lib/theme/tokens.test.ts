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
  ['--color-border-control', '--color-bg'],
  ['--color-border-control', '--color-surface'],
] as const

// Decorative separators carry no information, so the non-text contrast rule does not apply.
// Anything a user needs to see, such as the edge of an input, uses a checked token instead.
const DECORATIVE_TOKENS = ['--color-border']

const ROOT = ':root'
const LIGHT_ROOT = ":root[data-theme='light']"
const DARK_ROOT = ":root[data-theme='dark']"

type Palette = ReadonlyMap<string, string>

const withoutComments = (css: string): string => css.replace(/\/\*[\s\S]*?\*\//g, '')

/** Declarations of the rule whose selector is exactly `selector`. */
function declarations(css: string, selector: string): string {
  const rule = [...withoutComments(css).matchAll(/([^{}]+)\{([^{}]*)\}/g)].find(([, s]) => s.trim() === selector)
  if (rule === undefined) throw new Error(`no rule for ${selector}`)
  return rule[2]
}

function colorScheme(css: string, selector: string): string | undefined {
  return /(?:^|;)\s*color-scheme:\s*([^;]+);/.exec(declarations(css, selector))?.[1].trim()
}

/** The light and the dark palette, read from the `light-dark()` colour tokens of `:root`. */
function palettes(css: string): { readonly light: Palette; readonly dark: Palette } {
  const token = /(--color-[\w-]+):\s*light-dark\((#[0-9a-f]{6}),\s*(#[0-9a-f]{6})\)\s*;/gi
  const pairs = [...declarations(css, ROOT).matchAll(token)]
  return {
    light: new Map(pairs.map(([, name, light]) => [name, light])),
    dark: new Map(pairs.map(([, name, , dark]) => [name, dark])),
  }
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

const { light, dark } = palettes(tokensCss)
const themes = [
  ['light', light],
  ['dark', dark],
] as const

describe('colour scheme selection', () => {
  it('follows the system scheme in CSS when no theme is set', () => {
    expect(colorScheme(tokensCss, ROOT)).toBe('light dark')
  })

  it('lets data-theme pin either scheme', () => {
    expect(colorScheme(tokensCss, LIGHT_ROOT)).toBe('light')
    expect(colorScheme(tokensCss, DARK_ROOT)).toBe('dark')
  })

  it('gives every colour token a light and a dark value', () => {
    const colourTokens = [...withoutComments(tokensCss).matchAll(/(--color-[\w-]+)\s*:/g)].map(([, name]) => name)
    expect(colourTokens.length).toBeGreaterThan(0)
    expect([...light.keys()]).toEqual(colourTokens)
  })
})

describe('colour tokens', () => {
  it('checks every colour token in a pair or lists it as decorative', () => {
    const checked: ReadonlySet<string> = new Set([...TEXT_PAIRS, ...NON_TEXT_PAIRS].flat())
    const unchecked = [...light.keys()].filter((token) => !checked.has(token))
    expect(unchecked).toEqual(DECORATIVE_TOKENS)
  })

  it('computes contrast like WCAG', () => {
    expect(contrast('#000000', '#ffffff')).toBeCloseTo(21)
    expect(contrast('#777777', '#ffffff')).toBeCloseTo(4.48, 2)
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
