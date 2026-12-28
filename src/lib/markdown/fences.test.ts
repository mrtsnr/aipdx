import MarkdownIt from 'markdown-it'
import { describe, expect, it } from 'vitest'
import { openFencePrefix } from './fences'

const md = new MarkdownIt()

/** `line` with each tab as the spaces up to the next fourth column. */
function withoutTabs(line: string): string {
  return line.split('\t').reduce((start, part) => start.padEnd(4 * Math.floor(start.length / 4) + 4) + part)
}

/** What `openFencePrefix` should give for `text`, by what markdown-it makes of it. */
function expectedPrefix(text: string): string {
  // Indented far enough for every list item below; only an open code block takes this line for code.
  const end = '      <end>\n'
  const block = md.parse(text + end, {}).find((token) => token.type === 'fence' && token.content.endsWith('<end>\n'))
  if (block?.map == null) return ''
  const column = withoutTabs(text.split('\n')[block.map[0]]).indexOf(block.markup)
  return column < 4 ? `${' '.repeat(column)}${block.markup}${block.info.trim()}\n` : ''
}

describe('the code block open at the end of a text', () => {
  it.each([
    ['```ts title="x"\na\n', '```ts\n'],
    ['  ~~~~\ra\r', '  ~~~~\n'],
    ['~~~ a`b\r\na\r\n', '~~~\n'],
    ['``` a\u2028b\n', '```a\n'],
    ['```\na', '```\n'],
    ['```\na\n```\ntext\n~~~\n', '~~~\n'],
    ['+ a\n\n  ```ts\n  a\n', '  ```ts\n'],
    ['1) ```ts\n   a\n', '   ```ts\n'],
  ])('is found in %j', (text, prefix) => {
    expect(openFencePrefix(text)).toBe(prefix)
  })

  it.each([
    [
      'without lists',
      ['', 'a', '    a', '```', '````js', '``` ', '```\t', '``` a`b', '~~~', '~~~~', '~~~ a', '   ```', '    ```', '``', '***', '> ```'],
    ],
    [
      'with lists',
      [
        '', 'a', '  a', '```', '  ```', '   ```', '     ```', '      ```', '\t```', '  \t```', '- a', '- ```', '+ ```', ' - ```', '1. ```', '-', '- ',
        '-\t```', '-\t\ta', '-    a', '-     ```', '-```', '1.```', '- - a', '- -\ta', '- - ```', '* * *', '- - -', '    - a', '      - a', '        - ```',
      ],
    ],
  ])('is the one markdown-it finds, in any three lines %s', (_name, lines) => {
    const texts = lines.flatMap((first) => lines.flatMap((second) => lines.map((third) => `${first}\n${second}\n${third}\n`)))
    for (const text of texts) expect(openFencePrefix(text), JSON.stringify(text)).toBe(expectedPrefix(text))
  })
})
