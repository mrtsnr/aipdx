import { flushSync } from 'svelte'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { MessageView } from '../../gen/MessageView'
import type { SessionHeader } from '../../gen/SessionHeader'
import type { SessionRequest } from '../../gen/SessionRequest'
import type { SessionView } from '../../gen/SessionView'
import { IpcError } from '../../ipc'
import type { HiddenReason } from './hidden'
import type { LoadState } from './source'
import { MAX_AUTO_PAGES_WITHOUT_VISIBLE, MESSAGE_PAGE_LIMIT, TranscriptStore, type LoadOrigin } from './transcript.svelte'

// The IPC module as the store sees it: the real error type and kinds, mocked calls.
const ipc = vi.hoisted(() => ({ listProjects: vi.fn(), listSessions: vi.fn(), getSession: vi.fn() }))
vi.mock('../../ipc', async (importOriginal) => ({ ...(await importOriginal<typeof import('../../ipc')>()), ...ipc }))

const SESSION_A = '00000000-0000-4000-8000-00000000000a'
const SESSION_B = '00000000-0000-4000-8000-00000000000b'

interface Deferred<T> {
  readonly promise: Promise<T>
  resolve(value: T): void
  reject(error: unknown): void
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => {}
  let reject: (error: unknown) => void = () => {}
  const promise = new Promise<T>((done, fail) => {
    resolve = done
    reject = fail
  })
  return { promise, resolve, reject }
}

/** Lets every pending promise reaction run; no timers involved. */
async function flush(): Promise<void> {
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve()
}

function header(id: string, title: string | null = null): SessionHeader {
  return { id, project_id: 5, title, cwd: '/synthetic/p5', first_ts: 1, last_ts: 2, source_gone: false }
}

/** A message shown by default, or hidden for `reason`. */
function message(id: number, reason: HiddenReason | null = null): MessageView {
  const text = reason === 'empty' ? null : `synthetic line ${id}`
  return {
    id,
    role: id % 2 === 0 ? 'assistant' : 'user',
    ts: id,
    is_sidechain: reason === 'sidechain',
    is_meta: reason === 'meta',
    is_compact_summary: reason === 'compact',
    blocks: [{ index: 0, kind: 'text', text, truncated: false, tool_name: null, is_error: null }],
  }
}

function view(id: string, messages: MessageView[], next: string | null, title: string | null = null): SessionView {
  return { header: header(id, title), page: { items: messages, next_cursor: next } }
}

/** Every call waits for an answer the test gives. */
let calls: Array<{ request: SessionRequest; answer: Deferred<SessionView> }>

beforeEach(() => {
  calls = []
  ipc.getSession.mockImplementation((request: SessionRequest) => {
    const answer = deferred<SessionView>()
    calls.push({ request, answer })
    return answer.promise
  })
})

async function answer(index: number, messages: MessageView[], next: string | null, title: string | null = null) {
  calls[index].answer.resolve(view(calls[index].request.id, messages, next, title))
  await flush()
}

async function fail(index: number, kind: string): Promise<void> {
  calls[index].answer.reject(new IpcError('get_session', kind))
  await flush()
}

const shownIds = (store: TranscriptStore): number[] => store.visible.map((line) => line.message.id)
const allIds = (store: TranscriptStore): number[] => store.items.map((line) => line.message.id)

/** A store with session A open and its first page in: shown 1, meta 2, shown 3; cursor `m1`. */
async function opened(): Promise<TranscriptStore> {
  const store = new TranscriptStore()
  store.open(SESSION_A)
  await answer(0, [message(1), message(2, 'meta'), message(3)], 'm1', 'First title')
  return store
}

function snapshot(store: TranscriptStore): unknown {
  return {
    sessionId: store.sessionId,
    header: store.header,
    items: store.items,
    cursor: store.cursor,
    done: store.done,
    load: store.load,
    more: store.more,
    showHidden: store.showHidden,
    emptyPagesInRow: store.emptyPagesInRow,
    visible: store.visible,
    hiddenCount: store.hiddenCount,
    autoPaused: store.autoPaused,
  }
}

describe('TranscriptStore open', () => {
  it('asks for the first page of the main conversation, never a subagent', () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    expect(calls.map((call) => call.request)).toEqual([
      { id: SESSION_A, agent_id: null, cursor: null, limit: MESSAGE_PAGE_LIMIT },
    ])
    expect(MESSAGE_PAGE_LIMIT).toBe(200)
    expect(store.sessionId).toBe(SESSION_A)
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('asks for nothing while no session is open', () => {
    const store = new TranscriptStore()
    store.reload()
    expect(store.loadMore()).toBe(false)
    expect(store.loadMore('auto')).toBe(false)
    expect(ipc.getSession).not.toHaveBeenCalled()
    expect(store.load).toEqual({ kind: 'idle' })
  })

  it('shows the header and the lines of the first page, each with why it is hidden', async () => {
    const store = await opened()
    expect(store.header).toEqual(header(SESSION_A, 'First title'))
    expect(store.items.map((line) => [line.message.id, line.hidden])).toEqual([
      [1, null],
      [2, 'meta'],
      [3, null],
    ])
    expect(store.items[1].message).toEqual(message(2, 'meta'))
    expect(Object.isFrozen(store.items[0])).toBe(true)
    expect(store.cursor).toBe('m1')
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('reads from a source given to it in place of the IPC module', async () => {
    const source = {
      listProjects: vi.fn(),
      listSessions: vi.fn(),
      getSession: vi.fn(async () => view(SESSION_B, [message(1)], null)),
    }
    const store = new TranscriptStore(source)
    store.open(SESSION_B)
    await flush()
    expect(allIds(store)).toEqual([1])
    expect(ipc.getSession).not.toHaveBeenCalled()
  })

  it('keeps the header of the first page when later pages bring another', async () => {
    const store = await opened()
    store.loadMore()
    expect(calls[1].request).toEqual({ id: SESSION_A, agent_id: null, cursor: 'm1', limit: 200 })
    await answer(1, [message(4)], null, 'Later title')
    expect(store.header?.title).toBe('First title')
    expect(allIds(store)).toEqual([1, 2, 3, 4])
    expect(store.done).toBe(true)
    expect(store.loadMore()).toBe(false)
  })

  it('clears the lines and header at once when another session opens', async () => {
    const store = await opened()
    store.open(SESSION_B)
    expect(store.items).toEqual([])
    expect(store.header).toBeNull()
    expect(store.sessionId).toBe(SESSION_B)
  })

  it('keeps two copies of a message saved from two files, as they have different ids', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    const copy = { ...message(1), id: 101 }
    await answer(0, [message(1), copy, message(2), { ...message(2), id: 102 }], 'm1')
    expect(allIds(store)).toEqual([1, 101, 2, 102])
    store.loadMore()
    await answer(1, [message(2), message(3)], null)
    expect(allIds(store)).toEqual([1, 101, 2, 102, 3])
  })

  it.each([
    ['a session no longer in the index', 'query.not_found'],
    ['a request that is not valid', 'query.invalid_argument'],
    ['a busy index', 'index.busy'],
  ])('keeps the kind of a first page refused for %s', async (_, kind) => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await fail(0, kind)
    expect(store.load).toEqual({ kind: 'error', error: kind })
    expect(store.header).toBeNull()
  })

  it('stays loading while the index is still opening', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await fail(0, 'index.unavailable')
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it.each<LoadOrigin>(['auto', 'user'])(
    'asks for nothing after a next page fails, however often it is asked from %s, until retry',
    async (origin) => {
      const store = await opened()
      store.loadMore(origin)
      await fail(1, 'index.busy')
      for (let turn = 0; turn < AUTO_CALLS; turn += 1) {
        expect(store.loadMore(origin)).toBe(false)
        await flush()
      }
      expect(calls).toHaveLength(2)
      expect(store.retry()).toBe(true)
      expect(calls[2].request.cursor).toBe('m1')
      await answer(2, [message(4)], null)
      expect(allIds(store)).toEqual([1, 2, 3, 4])
    },
  )

  it('opens again a first page that failed on retry, and never asks on its own while the index opens', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await fail(0, 'index.busy')
    expect(store.retry()).toBe(true)
    await fail(1, 'index.unavailable')
    for (let turn = 0; turn < AUTO_CALLS; turn += 1) {
      expect(store.loadMore('auto')).toBe(false)
      expect(store.retry()).toBe(false)
      await flush()
    }
    expect(calls.map((call) => call.request.cursor)).toEqual([null, null])
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('gives unknown for a page that fails with an Error whose message is a kind', async () => {
    const store = await opened()
    store.loadMore()
    calls[1].answer.reject(new Error('query.not_found'))
    await flush()
    expect(store.more).toEqual({ kind: 'error', error: 'unknown' })
  })
})

describe('TranscriptStore races', () => {
  it('drops the first page of a session opened before the current one', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    store.open(SESSION_B)
    await answer(0, [message(1)], null, 'A')
    expect(store.items).toEqual([])
    expect(store.header).toBeNull()
    await answer(1, [message(9)], null, 'B')
    expect(allIds(store)).toEqual([9])
    expect(store.header?.title).toBe('B')
  })

  it('drops the answer to the first opening of a session opened again after another (A, B, A)', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    store.open(SESSION_B)
    store.open(SESSION_A)
    await answer(0, [message(1)], 'stale', 'old A')
    expect(store.items).toEqual([])
    expect(store.header).toBeNull()
    await answer(2, [message(5)], null, 'new A')
    expect(allIds(store)).toEqual([5])
    expect(store.header?.title).toBe('new A')
  })

  it('does not add a next page of the session before to the one open now', async () => {
    const store = await opened()
    store.loadMore()
    store.open(SESSION_B)
    await answer(2, [message(9)], 'mb')
    await answer(1, [message(4)], null)
    expect(allIds(store)).toEqual([9])
    expect(store.cursor).toBe('mb')
  })

  it('changes nothing on answers that come after it is cleared', async () => {
    const store = await opened()
    store.loadMore()
    store.clear()
    const cleared = snapshot(store)
    await answer(1, [message(4)], null)
    store.open(SESSION_B)
    store.clear()
    await answer(2, [message(5)], null)
    expect(snapshot(store)).toEqual(cleared)
    expect(cleared).toMatchObject({ sessionId: null, header: null, items: [], load: { kind: 'idle' } })
  })

  it('asks for nothing on reload after it is cleared', async () => {
    const store = await opened()
    store.clear()
    store.reload()
    expect(calls).toHaveLength(1)
  })

  it('keeps the lines and header on reload until the new first page replaces both', async () => {
    const store = await opened()
    store.loadMore()
    await answer(1, [message(4)], 'm2')
    store.reload()
    expect(calls[2].request.cursor).toBeNull()
    expect(allIds(store)).toEqual([1, 2, 3, 4])
    expect(store.header?.title).toBe('First title')
    await answer(2, [message(1), message(2, 'meta')], null, 'Renamed')
    expect(allIds(store)).toEqual([1, 2])
    expect(store.header?.title).toBe('Renamed')
  })
})

/** A store with session A opened at settle 0 and read to its end: lines 1 to 5 on two pages. */
async function readToEnd(): Promise<TranscriptStore> {
  const store = await opened()
  store.loadMore()
  await answer(1, [message(4), message(5, 'meta')], null, 'Second title')
  return store
}

describe('TranscriptStore when indexing settles', () => {
  it('asks for the last page again and adds the lines written since at the end, dropping none', async () => {
    const store = await readToEnd()
    const before = store.items
    expect(store.reloadIfOpenedDuring(1)).toBe(true)
    expect(calls[2].request).toEqual({ id: SESSION_A, agent_id: null, cursor: 'm1', limit: 200 })
    expect(store.items).toBe(before)
    expect([store.load, store.more, store.done]).toEqual([{ kind: 'ready' }, { kind: 'loading' }, false])
    expect(store.loadMore()).toBe(false)
    expect(store.loadMore('auto')).toBe(false)
    await answer(2, [message(4), message(5, 'meta'), message(6), message(7)], null, 'Renamed')
    expect(allIds(store)).toEqual([1, 2, 3, 4, 5, 6, 7])
    expect(store.items.slice(0, before.length)).toEqual(before)
    expect(store.header?.title).toBe('Renamed')
    expect([store.load, store.more, store.done, store.cursor]).toEqual([{ kind: 'ready' }, { kind: 'ready' }, true, null])
  })

  it('goes on page by page when more lines were written than one page holds', async () => {
    const store = await readToEnd()
    store.reloadIfOpenedDuring(1)
    await answer(2, [message(4), message(5, 'meta'), message(6)], 'm6')
    expect([store.done, store.cursor]).toEqual([false, 'm6'])
    expect(store.loadMore('auto')).toBe(true)
    expect(calls[3].request.cursor).toBe('m6')
    await answer(3, [message(7)], null)
    expect(allIds(store)).toEqual([1, 2, 3, 4, 5, 6, 7])
  })

  it('asks for the first page again, as a next page, when it was also the last', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await answer(0, [message(1), message(2)], null, 'First title')
    expect(store.reloadIfOpenedDuring(1)).toBe(true)
    expect(calls[1].request.cursor).toBeNull()
    expect(store.load).toEqual({ kind: 'ready' })
    await answer(1, [message(1), message(2), message(3)], null, 'Renamed')
    expect(allIds(store)).toEqual([1, 2, 3])
    expect(store.header?.title).toBe('Renamed')
  })

  it('asks for nothing before the last page, and takes the header from the next page only', async () => {
    const store = await opened()
    expect(store.reloadIfOpenedDuring(1)).toBe(false)
    expect(calls).toHaveLength(1)
    expect(store.header?.title).toBe('First title')
    expect(allIds(store)).toEqual([1, 2, 3])
    store.loadMore()
    await answer(1, [message(4)], 'm2', 'Renamed')
    expect(store.header?.title).toBe('Renamed')
    store.loadMore()
    await answer(2, [message(5)], null, 'Later title')
    expect(store.header?.title).toBe('Renamed')
  })

  it('acts once per settle, and not on a transcript opened after the settle', async () => {
    const store = await readToEnd()
    expect(store.reloadIfOpenedDuring(1)).toBe(true)
    await answer(2, [message(4)], null)
    expect(store.reloadIfOpenedDuring(1)).toBe(false)
    expect(store.reloadIfOpenedDuring(0)).toBe(false)
    expect(store.reloadIfOpenedDuring(2)).toBe(true)
    expect(calls).toHaveLength(4)
    store.open(SESSION_B, 2)
    await answer(4, [message(9)], null)
    expect(store.reloadIfOpenedDuring(2)).toBe(false)
    expect(store.reloadIfOpenedDuring(3)).toBe(true)
    expect(calls).toHaveLength(6)
  })

  it('asks for nothing while no transcript is open', async () => {
    const store = await readToEnd()
    store.clear()
    expect(store.reloadIfOpenedDuring(1)).toBe(false)
    expect(new TranscriptStore().reloadIfOpenedDuring(1)).toBe(false)
    expect(calls).toHaveLength(2)
  })

  it('drops its answer when another session opens before it comes', async () => {
    const store = await readToEnd()
    store.reloadIfOpenedDuring(1)
    store.open(SESSION_B, 1)
    await answer(3, [message(9)], null, 'B')
    const shown = snapshot(store)
    await answer(2, [message(6)], null, 'stale A')
    expect(snapshot(store)).toEqual(shown)
    expect(allIds(store)).toEqual([9])
  })

  it('drops its answer when a reload begins before it comes', async () => {
    const store = await readToEnd()
    store.reloadIfOpenedDuring(1)
    store.reload()
    await answer(2, [message(6)], null, 'stale')
    expect(allIds(store)).toEqual([1, 2, 3, 4, 5])
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it.each([
    ['a session no longer in the index', 'query.not_found'],
    ['a busy index', 'index.busy'],
  ])('keeps every line when the session is refused for %s, and tries again on retry', async (_, kind) => {
    const store = await readToEnd()
    store.reloadIfOpenedDuring(1)
    await fail(2, kind)
    expect(allIds(store)).toEqual([1, 2, 3, 4, 5])
    expect(store.header?.title).toBe('First title')
    expect([store.load, store.more, store.done]).toEqual([{ kind: 'ready' }, { kind: 'error', error: kind }, false])
    expect(store.loadMore('auto')).toBe(false)
    expect(store.retry()).toBe(true)
    expect(calls[3].request.cursor).toBe('m1')
  })

  it.each([
    ['failed', () => fail(0, 'index.busy')],
    ['waits for the index', () => fail(0, 'index.unavailable')],
    ['is on its way', flush],
  ])('loads the first page again when it %s', async (_, before) => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await before()
    expect(store.reloadIfOpenedDuring(1)).toBe(true)
    expect(calls.map((call) => call.request.cursor)).toEqual([null, null])
    await answer(1, [message(1)], null, 'First title')
    expect([allIds(store), store.header?.title, store.load]).toEqual([[1], 'First title', { kind: 'ready' }])
  })

  it('starts the count of pages without a shown line again when it asks', async () => {
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1)
    store.loadMore('auto')
    await answer(MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1, [message(100, 'meta')], null)
    expect(store.emptyPagesInRow).toBe(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
    store.reloadIfOpenedDuring(1)
    expect(store.emptyPagesInRow).toBe(0)
    await answer(MAX_AUTO_PAGES_WITHOUT_VISIBLE, [message(100, 'meta'), message(101, 'meta')], 'mx')
    expect([store.emptyPagesInRow, store.autoPaused]).toEqual([1, false])
  })
})

describe('TranscriptStore hidden lines', () => {
  it('hides the hidden lines at first and counts them', async () => {
    const store = await opened()
    expect(store.showHidden).toBe(false)
    expect(shownIds(store)).toEqual([1, 3])
    expect(store.hiddenCount).toBe(1)
  })

  it('shows every line with its reason when the switch is on, with no new request', async () => {
    const store = await opened()
    store.setShowHidden(true)
    expect(shownIds(store)).toEqual([1, 2, 3])
    expect(store.visible.map((line) => line.hidden)).toEqual([null, 'meta', null])
    expect(store.hiddenCount).toBe(1)
    store.setShowHidden(false)
    expect(shownIds(store)).toEqual([1, 3])
    expect(calls).toHaveLength(1)
  })

  it('counts the hidden lines of every loaded page, whatever the reason', async () => {
    const store = await opened()
    store.loadMore()
    await answer(1, [message(4, 'compact'), message(5, 'sidechain'), message(6, 'empty'), message(7)], null)
    expect(store.hiddenCount).toBe(4)
    expect(store.items.map((line) => line.hidden)).toEqual([null, 'meta', null, 'compact', 'sidechain', 'empty', null])
    expect(shownIds(store)).toEqual([1, 3, 7])
  })

  it('keeps the switch when another session opens, and a new store starts with it off', async () => {
    const store = await opened()
    store.setShowHidden(true)
    store.open(SESSION_B)
    await answer(1, [message(1, 'meta')], null)
    expect(store.showHidden).toBe(true)
    expect(shownIds(store)).toEqual([1])
    expect(new TranscriptStore().showHidden).toBe(false)
  })

  it('tells an effect about the shown lines when the switch changes', async () => {
    const store = await opened()
    const counts: number[] = []
    const stop = $effect.root(() => {
      $effect(() => {
        counts.push(store.visible.length)
      })
    })
    flushSync()
    store.setShowHidden(true)
    flushSync()
    store.setShowHidden(false)
    flushSync()
    stop()
    expect(counts).toEqual([2, 3, 2])
  })
})

describe('TranscriptStore open blocks', () => {
  it('opens a closed block and closes an open one, in a new set each time and with no request', async () => {
    const store = await opened()
    const sets: Array<ReadonlySet<string>> = []
    const stop = $effect.root(() => {
      $effect(() => {
        sets.push(store.expanded)
      })
    })
    flushSync()
    store.toggleBlock('1:0')
    flushSync()
    store.toggleBlock('3:1')
    flushSync()
    store.toggleBlock('1:0')
    flushSync()
    stop()
    expect(sets.map((set) => [...set])).toEqual([[], ['1:0'], ['1:0', '3:1'], ['3:1']])
    expect(calls).toHaveLength(1)
  })

  it('keeps the open blocks through pages, reloads, settles and the switch', async () => {
    const store = await opened()
    store.toggleBlock('2:0')
    store.loadMore()
    await answer(1, [message(4)], null)
    store.reload()
    await answer(2, [message(1)], null)
    store.reloadIfOpenedDuring(1)
    store.setShowHidden(true)
    expect([...store.expanded]).toEqual(['2:0'])
  })

  it.each([
    ['another session opens', (store: TranscriptStore) => store.open(SESSION_B)],
    ['the same session opens again', (store: TranscriptStore) => store.open(SESSION_A)],
    ['the transcript closes', (store: TranscriptStore) => store.clear()],
  ])('closes every block when %s', async (_, change) => {
    const store = await opened()
    store.toggleBlock('2:0')
    change(store)
    expect(store.expanded.size).toBe(0)
  })
})

/** Opens session A and answers `pages` pages with `size` lines hidden as meta, each with a cursor. */
async function hiddenPages(pages: number, size = 1, origin: LoadOrigin = 'auto'): Promise<TranscriptStore> {
  const store = new TranscriptStore()
  store.open(SESSION_A)
  let next = 0
  const hiddenPage = () => Array.from({ length: size }, () => message((next += 1), 'meta'))
  await answer(0, hiddenPage(), 'm0')
  for (let index = 1; index < pages; index += 1) {
    expect(store.loadMore(origin)).toBe(true)
    await answer(index, hiddenPage(), `m${index}`)
  }
  return store
}

describe('TranscriptStore pause of loading on its own', () => {
  it.each([1, MESSAGE_PAGE_LIMIT])('counts each page of %d hidden lines', async (size) => {
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1, size)
    expect(store.emptyPagesInRow).toBe(MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1)
    expect(store.autoPaused).toBe(false)
    expect(store.visible).toEqual([])
    expect(store.hiddenCount).toBe(size * (MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1))
  })

  it('stops after five pages in a row without a shown line', async () => {
    expect(MAX_AUTO_PAGES_WITHOUT_VISIBLE).toBe(5)
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
    expect(store.autoPaused).toBe(true)
    expect(store.loadMore('auto')).toBe(false)
    expect(calls).toHaveLength(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
  })

  it('goes on when asked in person, counting again from zero', async () => {
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
    expect(store.loadMore('user')).toBe(true)
    expect(store.emptyPagesInRow).toBe(0)
    expect(store.autoPaused).toBe(false)
    await answer(MAX_AUTO_PAGES_WITHOUT_VISIBLE, [message(100, 'meta')], 'mx')
    expect(store.emptyPagesInRow).toBe(1)
    expect(store.loadMore('auto')).toBe(true)
  })

  it('asks in person by default', async () => {
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
    expect(store.loadMore()).toBe(true)
  })

  it('counts pages asked in person too', async () => {
    const store = await hiddenPages(3, 1, 'user')
    expect(store.emptyPagesInRow).toBe(1)
  })

  it('starts the count again at a page with a shown line', async () => {
    const store = await hiddenPages(4)
    store.loadMore('auto')
    await answer(4, [message(50, 'meta'), message(51)], 'm4')
    expect(store.emptyPagesInRow).toBe(0)
    store.loadMore('auto')
    await answer(5, [message(52, 'empty')], 'm5')
    expect(store.emptyPagesInRow).toBe(1)
  })

  it('starts the count again and goes on when the switch is turned on, and keeps it when turned off', async () => {
    const store = await hiddenPages(MAX_AUTO_PAGES_WITHOUT_VISIBLE)
    store.setShowHidden(true)
    expect(store.emptyPagesInRow).toBe(0)
    expect(store.autoPaused).toBe(false)
    expect(store.loadMore('auto')).toBe(true)
    await answer(MAX_AUTO_PAGES_WITHOUT_VISIBLE, [message(100, 'meta')], 'mx')
    expect(store.emptyPagesInRow).toBe(0)
    store.setShowHidden(false)
    expect(store.emptyPagesInRow).toBe(0)
    expect(calls).toHaveLength(MAX_AUTO_PAGES_WITHOUT_VISIBLE + 1)
  })

  it('does not pause after the last page', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await answer(0, [], null)
    expect(store.items).toEqual([])
    expect(store.done).toBe(true)
    expect(store.autoPaused).toBe(false)
  })

  it.each([
    ['four such pages', MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1, 'm', false],
    ['four such pages, the last page among them', MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1, null, false],
    ['five such pages', MAX_AUTO_PAGES_WITHOUT_VISIBLE, 'm', true],
    ['five such pages, the last page among them', MAX_AUTO_PAGES_WITHOUT_VISIBLE, null, false],
  ])('pauses after pages without a shown line only before the last page: %s', async (_, pages, last, paused) => {
    const store = await hiddenPages(pages - 1)
    expect(store.loadMore('auto')).toBe(true)
    await answer(pages - 1, [message(100, 'meta')], last)
    expect(store.emptyPagesInRow).toBe(pages)
    expect(store.done).toBe(last === null)
    expect(store.autoPaused).toBe(paused)
  })

  it('never pauses while the switch is on, the last page or not', async () => {
    const store = new TranscriptStore()
    store.setShowHidden(true)
    store.open(SESSION_A)
    await answer(0, [message(1, 'meta')], 'm0')
    for (let index = 1; index < MAX_AUTO_PAGES_WITHOUT_VISIBLE; index += 1) {
      expect(store.loadMore('auto')).toBe(true)
      const last = index === MAX_AUTO_PAGES_WITHOUT_VISIBLE - 1 ? null : `m${index}`
      await answer(index, [message(index + 1, 'meta')], last)
      expect([store.emptyPagesInRow, store.autoPaused]).toEqual([0, false])
    }
    expect(store.done).toBe(true)
    store.setShowHidden(false)
    expect([store.emptyPagesInRow, store.autoPaused]).toEqual([0, false])
  })

  it('stops at five pages in a row that hold no message at all', async () => {
    const store = new TranscriptStore()
    store.open(SESSION_A)
    await answer(0, [], 'm0')
    for (let index = 1; index < MAX_AUTO_PAGES_WITHOUT_VISIBLE; index += 1) {
      store.loadMore('auto')
      await answer(index, [], `m${index}`)
    }
    expect(store.autoPaused).toBe(true)
  })

  it('counts a page whose lines were all on earlier pages as one without a shown line', async () => {
    const store = await opened()
    store.loadMore('auto')
    await answer(1, [message(1), message(3)], 'm2')
    expect(allIds(store)).toEqual([1, 2, 3])
    expect(store.emptyPagesInRow).toBe(1)
  })

  it('keeps the count when the switch is turned off', async () => {
    const store = await hiddenPages(3)
    store.setShowHidden(false)
    expect(store.emptyPagesInRow).toBe(3)
  })

  it('counts a first page that comes again from one, not on from the pages before', async () => {
    const store = await hiddenPages(3)
    store.reload()
    await answer(3, [message(1, 'meta')], 'mr')
    expect(store.emptyPagesInRow).toBe(1)
  })

  it('starts the count again at once when a session opens', async () => {
    const store = await hiddenPages(3)
    store.open(SESSION_B)
    expect(store.emptyPagesInRow).toBe(0)
    await answer(3, [message(9, 'meta')], 'mb')
    expect(store.emptyPagesInRow).toBe(1)
  })

  it('starts the count again when another session opens or the first page comes again', async () => {
    const store = await hiddenPages(3)
    store.reload()
    expect(store.emptyPagesInRow).toBe(3)
    await answer(3, [message(1)], 'mr')
    expect(store.emptyPagesInRow).toBe(0)
    store.open(SESSION_B)
    expect(store.emptyPagesInRow).toBe(0)
  })
})

describe('TranscriptStore against a model', () => {
  it('agrees over random runs of openings, pages, reloads, the switch, answers and failures', async () => {
    const random = xorshift(MODEL_SEED)
    for (let run = 0; run < MODEL_RUNS; run += 1) {
      calls = []
      const store = new TranscriptStore()
      const model = new TranscriptModel()
      const steps = MODEL_MIN_STEPS + Math.floor(random() * MODEL_EXTRA_STEPS)
      for (let step = 0; step < steps; step += 1) {
        const where = `run ${run} step ${step}`
        const before = snapshot(store)
        const stale = await randomStep(random, store, model)
        if (stale) expect(snapshot(store), where).toEqual(before)
        expect(calls.map((call) => call.request), where).toEqual(model.requests)
        expect(allIds(store), where).toEqual(model.ids)
        expect(new Set(allIds(store)).size, where).toBe(store.items.length)
        expect(shownIds(store), where).toEqual(model.shown())
        expect(store.hiddenCount, where).toBe(model.hiddenCount())
        expect([store.sessionId, store.header?.title ?? null, store.cursor, store.done], where).toEqual([
          model.session,
          model.title,
          model.cursor,
          model.done,
        ])
        expect([store.load, store.more, store.emptyPagesInRow, store.autoPaused], where).toEqual([
          model.load,
          model.more,
          model.empty,
          model.paused(),
        ])
      }
    }
  })
})

// How often a test lets the list ask for the next page on its own.
const AUTO_CALLS = 1000
const MODEL_SEED = 0x3b8d_e015
const MODEL_RUNS = 2000
const MODEL_MIN_STEPS = 4
const MODEL_EXTRA_STEPS = 20
const MODEL_SESSIONS = [SESSION_A, SESSION_B]
const MODEL_REASONS: ReadonlyArray<HiddenReason | null> = [null, 'meta', 'compact', 'sidechain', 'empty']
const MODEL_KINDS = ['index.busy', 'index.unavailable', 'query.invalid_cursor', 'query.not_found'] as const
const MODEL_MESSAGE_IDS = 8
// A step opens below the first share, then clears, reloads, settles the index, asks for a page on
// its own or in person, retries, flips the switch, then answers a pending call, and fails one
// above the last share.
const SHARES = {
  open: 0.08,
  clear: 0.11,
  reload: 0.15,
  settle: 0.19,
  auto: 0.34,
  user: 0.4,
  retry: 0.44,
  flip: 0.5,
  answer: 0.86,
} as const

function xorshift(seed: number): () => number {
  let state = seed
  return () => {
    state ^= state << 13
    state ^= state >>> 17
    state ^= state << 5
    return (state >>> 0) / 2 ** 32
  }
}

interface ModelCall {
  readonly run: number
  readonly first: boolean
  readonly cursor: string | null
  settled: boolean
}

/**
 * The design's rules, kept apart from the store. A run is one reading of a session from its first
 * page; opening, reloading and a refused cursor (once per opening or reload) start a new one, and
 * only calls of the latest run count. Each message is hidden by the flags in its id's reason; the
 * switch filters what is shown. The count of pages without a shown line is set by each page from
 * the switch as it is then; turning the switch on, opening, and asking in person set it to 0.
 * A settle of the index, once per settle count and only for a transcript opened before it, asks
 * for the last page again once it is in, or for the first page while that is not in, and takes
 * the header from the next page.
 */
class TranscriptModel {
  readonly requests: SessionRequest[] = []
  readonly calls: ModelCall[] = []
  readonly reasons = new Map<number, HiddenReason | null>()
  run = 0
  session: string | null = null
  title: string | null = null
  ids: number[] = []
  cursor: string | null = null
  done = false
  load: LoadState = { kind: 'idle' }
  more: LoadState = { kind: 'idle' }
  show = false
  empty = 0
  retried = false
  settles = 0
  openedAt = 0
  headerDue = false
  lastCursor: string | null = null

  open(id: string): void {
    this.session = id
    this.openedAt = this.settles
    this.headerDue = false
    this.lastCursor = null
    this.title = null
    this.ids = []
    this.cursor = null
    this.done = false
    this.empty = 0
    this.retried = false
    this.#first()
  }

  clear(): void {
    this.run += 1
    this.session = null
    this.title = null
    this.ids = []
    this.cursor = null
    this.done = false
    this.load = { kind: 'idle' }
    this.more = { kind: 'idle' }
    this.empty = 0
    this.headerDue = false
  }

  /** Whether the store asks when the index settles with the model's settle count. */
  settle(): boolean {
    if (this.session === null || this.settles <= this.openedAt) return false
    this.openedAt = this.settles
    this.headerDue = true
    if (this.load.kind !== 'ready') {
      this.reload()
      return true
    }
    if (!this.done) return false
    this.cursor = this.lastCursor
    this.done = false
    this.empty = 0
    this.more = { kind: 'loading' }
    this.#call(false, this.cursor)
    return true
  }

  reload(): void {
    if (this.session === null) return
    this.retried = false
    this.#first()
  }

  paused(): boolean {
    return !this.done && this.empty >= MAX_AUTO_PAGES_WITHOUT_VISIBLE
  }

  /** Whether the store should ask for the next page when `origin` asks. */
  asks(origin: LoadOrigin): boolean {
    if (origin === 'auto' && this.paused()) return false
    return this.load.kind === 'ready' && !this.done && this.more.kind !== 'loading' && this.more.kind !== 'error'
  }

  /** Whether a retry asks now, and for the first page or the next. */
  retries(): 'first' | 'next' | null {
    if (this.session === null) return null
    if (this.load.kind === 'error') return 'first'
    return this.more.kind === 'error' ? 'next' : null
  }

  retry(): void {
    const what = this.retries()
    if (what === 'first') this.reload()
    if (what === 'next') {
      this.more = { kind: 'loading' }
      this.#call(false, this.cursor)
    }
  }

  askMore(origin: LoadOrigin): void {
    this.more = { kind: 'loading' }
    if (origin === 'user') this.empty = 0
    this.#call(false, this.cursor)
  }

  flip(on: boolean): void {
    this.show = on
    if (on) this.empty = 0
  }

  shown(): number[] {
    return this.ids.filter((id) => this.show || this.reasons.get(id) === null)
  }

  hiddenCount(): number {
    return this.ids.filter((id) => this.reasons.get(id) !== null).length
  }

  answer(call: ModelCall, title: string, ids: number[], next: string | null): void {
    if (call.run !== this.run) return
    const before = call.first ? [] : this.ids
    const added = ids.filter((id, index) => !before.includes(id) && ids.indexOf(id) === index)
    this.ids = [...before, ...added]
    if (call.first || this.headerDue) {
      this.title = title
      this.headerDue = false
    }
    this.lastCursor = call.cursor
    this.cursor = next
    this.done = next === null
    if (call.first) this.load = { kind: 'ready' }
    else this.more = { kind: 'ready' }
    const anyShown = added.some((id) => this.show || this.reasons.get(id) === null)
    this.empty = anyShown ? 0 : call.first ? 1 : this.empty + 1
  }

  fail(call: ModelCall, kind: (typeof MODEL_KINDS)[number]): void {
    if (call.run !== this.run) return
    if (call.first) {
      this.load = kind === 'index.unavailable' ? { kind: 'loading' } : { kind: 'error', error: kind }
    } else if (kind === 'query.invalid_cursor' && !this.retried) {
      this.retried = true
      this.#first()
    } else {
      this.more = { kind: 'error', error: kind }
    }
  }

  #first(): void {
    this.run += 1
    this.load = { kind: 'loading' }
    this.more = { kind: 'idle' }
    this.#call(true, null)
  }

  #call(first: boolean, cursor: string | null): void {
    this.requests.push({ id: this.session ?? '', agent_id: null, cursor, limit: 200 })
    this.calls.push({ run: this.run, first, cursor, settled: false })
  }
}

/** Takes one random step on both; `true` when it settled a call the model says is stale. */
async function randomStep(random: () => number, store: TranscriptStore, model: TranscriptModel): Promise<boolean> {
  const roll = random()
  const pick = (count: number): number => Math.floor(random() * count)
  if (roll < SHARES.open) {
    const id = MODEL_SESSIONS[pick(MODEL_SESSIONS.length)]
    store.open(id, model.settles)
    model.open(id)
  } else if (roll < SHARES.clear) {
    store.clear()
    model.clear()
  } else if (roll < SHARES.reload) {
    store.reload()
    model.reload()
  } else if (roll < SHARES.settle) {
    if (random() < 0.7) model.settles += 1
    expect(store.reloadIfOpenedDuring(model.settles)).toBe(model.settle())
  } else if (roll < SHARES.user) {
    const origin: LoadOrigin = roll < SHARES.auto ? 'auto' : 'user'
    const expected = model.asks(origin)
    expect(store.loadMore(origin)).toBe(expected)
    if (expected) model.askMore(origin)
  } else if (roll < SHARES.retry) {
    expect(store.retry()).toBe(model.retries() !== null)
    model.retry()
  } else if (roll < SHARES.flip) {
    const on = random() < 0.5
    store.setShowHidden(on)
    model.flip(on)
  } else {
    const open = model.calls.flatMap((call, index) => (call.settled ? [] : [index]))
    if (open.length === 0) return false
    const index = open[pick(open.length)]
    const call = model.calls[index]
    call.settled = true
    const stale = call.run !== model.run
    if (roll < SHARES.answer) {
      const ids = Array.from({ length: pick(4) }, () => 1 + pick(MODEL_MESSAGE_IDS))
      const messages = ids.map((id) => {
        if (!model.reasons.has(id)) model.reasons.set(id, MODEL_REASONS[pick(MODEL_REASONS.length)])
        return message(id, model.reasons.get(id) ?? null)
      })
      const title = `title ${index}`
      const next = random() < 0.25 ? null : `m${index}`
      calls[index].answer.resolve(view(calls[index].request.id, messages, next, title))
      model.answer(call, title, ids, next)
    } else {
      const kind = MODEL_KINDS[pick(MODEL_KINDS.length)]
      calls[index].answer.reject(new IpcError('get_session', kind))
      model.fail(call, kind)
    }
    await flush()
    return stale
  }
  return false
}
