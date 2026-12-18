import { flushSync } from 'svelte'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Page } from '../../gen/Page'
import type { SessionListRequest } from '../../gen/SessionListRequest'
import type { SessionSummary } from '../../gen/SessionSummary'
import { BACKEND_ERROR_KINDS, IpcError } from '../../ipc'
import { SESSION_PAGE_LIMIT, SessionListStore } from './sessions.svelte'
import type { LoadState } from './source'
import type { ListScope } from './tree'

// The IPC module as the store sees it: the real error type and kinds, mocked calls.
const ipc = vi.hoisted(() => ({ listProjects: vi.fn(), listSessions: vi.fn(), getSession: vi.fn() }))
vi.mock('../../ipc', async (importOriginal) => ({ ...(await importOriginal<typeof import('../../ipc')>()), ...ipc }))

const ALL: ListScope = { kind: 'all' }
const ROOT_2: ListScope = { kind: 'root', rootId: 2 }
const PROJECT_5: ListScope = { kind: 'project', projectId: 5, rootId: 1 }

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

function session(id: string): SessionSummary {
  return { id, project_id: 5, title: null, cwd: '/synthetic/p5', first_ts: 1, last_ts: 2, source_gone: false }
}

function page(ids: string[], next: string | null): Page<SessionSummary> {
  return { items: ids.map(session), next_cursor: next }
}

/** Every call waits for an answer the test gives. */
let calls: Array<{ request: SessionListRequest; answer: Deferred<Page<SessionSummary>> }>

beforeEach(() => {
  calls = []
  ipc.listSessions.mockImplementation((request: SessionListRequest) => {
    const answer = deferred<Page<SessionSummary>>()
    calls.push({ request, answer })
    return answer.promise
  })
})

const ids = (store: SessionListStore): string[] => store.items.map((item) => item.id)

/** Answers call `index` and lets the store take it. */
async function answer(index: number, ids: string[], next: string | null): Promise<void> {
  calls[index].answer.resolve(page(ids, next))
  await flush()
}

async function fail(index: number, error: unknown): Promise<void> {
  calls[index].answer.reject(error)
  await flush()
}

/** A store showing the first page `a b` of every session, with cursor `c1`. */
async function firstPage(): Promise<SessionListStore> {
  const store = new SessionListStore()
  store.select(ALL)
  await answer(0, ['a', 'b'], 'c1')
  return store
}

/** Every field a component reads. */
function snapshot(store: SessionListStore): unknown {
  return {
    scope: store.scope,
    items: store.items,
    cursor: store.cursor,
    done: store.done,
    load: store.load,
    more: store.more,
    selectedId: store.selectedId,
  }
}

describe('SessionListStore requests', () => {
  it.each([
    ['every session', ALL, { project_id: null, root_id: null }],
    ['a root', ROOT_2, { project_id: null, root_id: 2 }],
    ['a project under a root', PROJECT_5, { project_id: 5, root_id: 1 }],
    ['a project without a root', { kind: 'project', projectId: 5, rootId: null }, { project_id: 5, root_id: null }],
  ] as const)('asks for the first page of %s', (_, scope, filter) => {
    const store = new SessionListStore()
    store.select(scope)
    expect(calls.map((call) => call.request)).toEqual([{ ...filter, cursor: null, limit: SESSION_PAGE_LIMIT }])
    expect(SESSION_PAGE_LIMIT).toBe(100)
    expect(store.scope).toBe(scope)
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('asks for nothing before a scope is chosen', () => {
    const store = new SessionListStore()
    store.reload()
    expect(store.loadMore()).toBe(false)
    expect(store.refresh()).toBe(false)
    expect(ipc.listSessions).not.toHaveBeenCalled()
    expect(snapshot(store)).toEqual({
      scope: ALL,
      items: [],
      cursor: null,
      done: false,
      load: { kind: 'idle' },
      more: { kind: 'idle' },
      selectedId: null,
    })
  })

  it('reads from a source given to it in place of the IPC module', async () => {
    const source = { listProjects: vi.fn(), listSessions: vi.fn(async () => page(['x'], null)), getSession: vi.fn() }
    const store = new SessionListStore(source)
    store.select(ROOT_2)
    await flush()
    expect(ids(store)).toEqual(['x'])
    expect(source.listSessions).toHaveBeenCalledWith({ project_id: null, root_id: 2, cursor: null, limit: 100 })
    expect(ipc.listSessions).not.toHaveBeenCalled()
  })
})

describe('SessionListStore pages', () => {
  it('shows the first page with its cursor', async () => {
    const store = await firstPage()
    expect(snapshot(store)).toEqual({
      scope: ALL,
      items: page(['a', 'b'], null).items,
      cursor: 'c1',
      done: false,
      load: { kind: 'ready' },
      more: { kind: 'idle' },
      selectedId: null,
    })
  })

  it('asks for the next page with the cursor of the page before and the same filter', async () => {
    const store = new SessionListStore()
    store.select(PROJECT_5)
    await answer(0, ['a'], 'c1')
    expect(store.loadMore()).toBe(true)
    expect(store.more).toEqual({ kind: 'loading' })
    expect(calls[1].request).toEqual({ project_id: 5, root_id: 1, cursor: 'c1', limit: 100 })
    await answer(1, ['b'], 'c2')
    store.loadMore()
    expect(calls[2].request.cursor).toBe('c2')
  })

  it('adds the next page after the first in a new array', async () => {
    const store = await firstPage()
    const before = store.items
    store.loadMore()
    await answer(1, ['c', 'd'], 'c2')
    expect(ids(store)).toEqual(['a', 'b', 'c', 'd'])
    expect(store.items).not.toBe(before)
    expect(before.map((item) => item.id)).toEqual(['a', 'b'])
    expect(store.more).toEqual({ kind: 'ready' })
  })

  it('ends with the page whose cursor is null and asks for nothing after it', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], null)
    expect(store.done).toBe(true)
    expect(store.cursor).toBeNull()
    expect(store.loadMore()).toBe(false)
    expect(calls).toHaveLength(2)
  })

  it('ends at once on a first page whose cursor is null, an empty one among them', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await answer(0, [], null)
    expect(store.items).toEqual([])
    expect(store.done).toBe(true)
    expect(store.load).toEqual({ kind: 'ready' })
    expect(store.loadMore()).toBe(false)
  })

  it('asks for one next page at a time', async () => {
    const store = await firstPage()
    expect(store.loadMore()).toBe(true)
    expect(store.loadMore()).toBe(false)
    expect(calls).toHaveLength(2)
    await answer(1, ['c'], 'c2')
    expect(ids(store)).toEqual(['a', 'b', 'c'])
  })

  it('asks for no next page while the first is on its way', () => {
    const store = new SessionListStore()
    store.select(ALL)
    expect(store.loadMore()).toBe(false)
    expect(calls).toHaveLength(1)
  })

  it('leaves out a session already in the list, on a later page or twice on one page', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['b', 'c', 'c', 'a', 'd'], 'c2')
    expect(ids(store)).toEqual(['a', 'b', 'c', 'd'])
    expect(store.cursor).toBe('c2')
  })

  it('leaves out a repeat within the first page', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await answer(0, ['a', 'a', 'b'], null)
    expect(ids(store)).toEqual(['a', 'b'])
  })

  it('tells an effect about every page, as each one is a new array', async () => {
    const store = new SessionListStore()
    const lengths: number[] = []
    const stop = $effect.root(() => {
      $effect(() => {
        lengths.push(store.items.length)
      })
    })
    store.select(ALL)
    flushSync()
    await answer(0, ['a', 'b'], 'c1')
    flushSync()
    store.loadMore()
    await answer(1, ['c'], null)
    flushSync()
    stop()
    expect(lengths).toEqual([0, 2, 3])
  })
})

describe('SessionListStore races', () => {
  it('drops the first page of a scope chosen before the current one', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    store.select(ROOT_2)
    await answer(0, ['old'], 'c1')
    expect(store.items).toEqual([])
    expect(store.load).toEqual({ kind: 'loading' })
    await answer(1, ['new'], null)
    expect(ids(store)).toEqual(['new'])
    expect(store.scope).toBe(ROOT_2)
  })

  it('drops the answer to the first choice of a scope chosen again after another (A, B, A)', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    store.select(ROOT_2)
    store.select(ALL)
    await answer(0, ['first'], 'stale')
    expect(store.items).toEqual([])
    expect(store.load).toEqual({ kind: 'loading' })
    await answer(1, ['b'], null)
    expect(store.items).toEqual([])
    await answer(2, ['third'], null)
    expect(ids(store)).toEqual(['third'])
  })

  it('does not add a next page of the scope before to the chosen one', async () => {
    const store = await firstPage()
    store.loadMore()
    store.select(ROOT_2)
    expect(store.more).toEqual({ kind: 'idle' })
    await answer(1, ['c'], 'c2')
    expect(store.items).toEqual([])
    await answer(2, ['x'], 'cx')
    await answer(1, ['late'], null)
    expect(ids(store)).toEqual(['x'])
    expect(store.cursor).toBe('cx')
  })

  it('drops a failure of a request made before the current choice', async () => {
    const store = await firstPage()
    store.loadMore()
    store.select(ROOT_2)
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    await fail(0, new IpcError('list_sessions', 'index.busy'))
    expect(store.more).toEqual({ kind: 'idle' })
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('changes no field when an answer of an earlier generation comes', async () => {
    const store = await firstPage()
    store.loadMore()
    store.reload()
    await answer(2, ['n'], 'cn')
    store.setSelected('n')
    const before = snapshot(store)
    await answer(1, ['late', 'x'], null)
    expect(snapshot(store)).toEqual(before)
  })

  it('drops a next page that comes after a reload began, and the reload replaces the list', async () => {
    const store = await firstPage()
    store.loadMore()
    store.reload()
    expect(store.more).toEqual({ kind: 'idle' })
    expect(store.loadMore()).toBe(false)
    await answer(1, ['c'], 'c2')
    expect(ids(store)).toEqual(['a', 'b'])
    await answer(2, ['z', 'a'], 'cz')
    expect(ids(store)).toEqual(['z', 'a'])
    expect(store.cursor).toBe('cz')
  })

  it('drops the answer to a reload that a later reload replaced', async () => {
    const store = await firstPage()
    store.reload()
    store.reload()
    expect(calls).toHaveLength(3)
    await answer(2, ['second'], null)
    await answer(1, ['first'], 'c9')
    expect(ids(store)).toEqual(['second'])
    expect(store.done).toBe(true)
  })

  it('takes the cursor from the latest page, never from one before', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], 'c2')
    store.loadMore()
    await answer(2, ['d'], 'c3')
    store.loadMore()
    expect(calls.map((call) => call.request.cursor)).toEqual([null, 'c1', 'c2', 'c3'])
  })
})

describe('SessionListStore reload', () => {
  it('keeps the items until the first page comes, then shows that page alone', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], 'c2')
    store.reload()
    expect(calls[2].request.cursor).toBeNull()
    expect(ids(store)).toEqual(['a', 'b', 'c'])
    expect(store.load).toEqual({ kind: 'loading' })
    await answer(2, ['n', 'a'], 'cn')
    expect(ids(store)).toEqual(['n', 'a'])
    expect(store.done).toBe(false)
  })

  it('keeps the chosen session through reloads and next pages, and forgets it with a new scope', async () => {
    const store = await firstPage()
    store.setSelected('b')
    store.reload()
    await answer(1, ['x'], 'c1')
    expect(store.selectedId).toBe('b')
    store.loadMore()
    await answer(2, ['y'], null)
    expect(store.selectedId).toBe('b')
    store.select(ROOT_2)
    expect(store.selectedId).toBeNull()
  })

  it('clears the list at once when a new scope is chosen', async () => {
    const store = await firstPage()
    store.select(ROOT_2)
    expect(store.items).toEqual([])
    expect(store.cursor).toBeNull()
    expect(store.done).toBe(false)
  })
})

describe('SessionListStore failures', () => {
  it.each(BACKEND_ERROR_KINDS.filter((kind) => kind !== 'index.unavailable'))(
    'keeps the kind %s of a failed first page',
    async (kind) => {
      const store = new SessionListStore()
      store.select(ALL)
      await fail(0, new IpcError('list_sessions', kind))
      expect(store.load).toEqual({ kind: 'error', error: kind })
      expect(store.items).toEqual([])
    },
  )

  it.each(['ipc.command_not_found', 'ipc.not_allowed'] as const)('keeps the kind %s of a failed first page', async (kind) => {
    const store = new SessionListStore()
    store.select(ALL)
    await fail(0, new IpcError('list_sessions', kind))
    expect(store.load).toEqual({ kind: 'error', error: kind })
  })

  it.each([
    ['an Error whose message is a kind', new Error('query.not_found')],
    ['a plain object with a kind', { kind: 'query.not_found' }],
    ['a string', 'query.not_found'],
  ])('gives unknown for a page that fails with %s', async (_, error) => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, error)
    expect(store.more).toEqual({ kind: 'error', error: 'unknown' })
  })

  it('keeps the items of a reload that fails', async () => {
    const store = await firstPage()
    store.reload()
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    expect(store.load).toEqual({ kind: 'error', error: 'index.busy' })
    expect(ids(store)).toEqual(['a', 'b'])
    expect(store.loadMore()).toBe(false)
  })

  it('tries the first page again on reload after it failed', async () => {
    const store = new SessionListStore()
    store.select(ROOT_2)
    await fail(0, new IpcError('list_sessions', 'index.busy'))
    store.reload()
    expect(calls[1].request).toEqual({ project_id: null, root_id: 2, cursor: null, limit: 100 })
    await answer(1, ['a'], null)
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('keeps the list when a next page fails, and asks for it again with the same cursor on retry', async () => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    expect(store.more).toEqual({ kind: 'error', error: 'index.busy' })
    expect(ids(store)).toEqual(['a', 'b'])
    expect(store.loadMore()).toBe(false)
    expect(store.retry()).toBe(true)
    expect(store.more).toEqual({ kind: 'loading' })
    expect(calls[2].request.cursor).toBe('c1')
    await answer(2, ['c'], null)
    expect(ids(store)).toEqual(['a', 'b', 'c'])
    expect(store.more).toEqual({ kind: 'ready' })
  })

  it.each(['index.busy', 'index.unavailable', 'internal'])(
    'asks for nothing after a next page fails with %s, however often the list asks on its own',
    async (kind) => {
      const store = await firstPage()
      store.loadMore()
      await fail(1, new IpcError('list_sessions', kind))
      for (let turn = 0; turn < AUTO_CALLS; turn += 1) {
        expect(store.loadMore()).toBe(false)
        await flush()
      }
      expect(calls).toHaveLength(2)
      expect(store.more).toEqual({ kind: 'error', error: kind })
    },
  )

  it('asks again after a failed next page on retry, a reload or a new choice', async () => {
    for (const renew of [
      (store: SessionListStore) => store.retry(),
      (store: SessionListStore) => store.reload(),
      (store: SessionListStore) => store.select(ROOT_2),
    ]) {
      calls = []
      const store = await firstPage()
      store.loadMore()
      await fail(1, new IpcError('list_sessions', 'index.busy'))
      renew(store)
      expect(calls).toHaveLength(3)
    }
  })

  it('tries a failed first page again on retry, keeping the items of a failed reload', async () => {
    const store = await firstPage()
    store.reload()
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    expect(store.retry()).toBe(true)
    expect(calls[2].request.cursor).toBeNull()
    expect(store.load).toEqual({ kind: 'loading' })
    expect(ids(store)).toEqual(['a', 'b'])
    await answer(2, ['n'], null)
    expect(ids(store)).toEqual(['n'])
  })

  it('has nothing to try again before a choice, while loading, when ready and while the index opens', async () => {
    const store = new SessionListStore()
    expect(store.retry()).toBe(false)
    store.select(ALL)
    expect(store.retry()).toBe(false)
    await fail(0, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.retry()).toBe(false)
    store.reload()
    await answer(1, ['a'], 'c1')
    expect(store.retry()).toBe(false)
    store.loadMore()
    expect(store.retry()).toBe(false)
    expect(calls).toHaveLength(3)
  })

  it('never asks on its own while the index is still opening, however often the list asks', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await fail(0, new IpcError('list_sessions', 'index.unavailable'))
    for (let turn = 0; turn < AUTO_CALLS; turn += 1) {
      expect(store.loadMore()).toBe(false)
      await flush()
    }
    expect(calls).toHaveLength(1)
    expect(store.load).toEqual({ kind: 'loading' })
  })

  it('stays loading while the index is still opening and asks again on reload', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await fail(0, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.load).toEqual({ kind: 'loading' })
    expect(store.loadMore()).toBe(false)
    store.reload()
    await answer(1, ['a'], null)
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('gives a next page refused while the index opens as a failure to try again', async () => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.more).toEqual({ kind: 'error', error: 'index.unavailable' })
  })
})

describe('SessionListStore refused cursor', () => {
  it('loads the list again from its first page once, keeping the items until it comes', async () => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'query.invalid_cursor'))
    expect(calls).toHaveLength(3)
    expect(calls[2].request.cursor).toBeNull()
    expect(store.load).toEqual({ kind: 'loading' })
    expect(store.more).toEqual({ kind: 'idle' })
    expect(ids(store)).toEqual(['a', 'b'])
    await answer(2, ['n'], 'cn')
    expect(ids(store)).toEqual(['n'])
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('fails on a second refusal instead of loading again and again', async () => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'query.invalid_cursor'))
    await answer(2, ['n'], 'cn')
    store.loadMore()
    await fail(3, new IpcError('list_sessions', 'query.invalid_cursor'))
    expect(calls).toHaveLength(4)
    expect(store.more).toEqual({ kind: 'error', error: 'query.invalid_cursor' })
    for (let turn = 0; turn < AUTO_CALLS; turn += 1) store.loadMore()
    await flush()
    expect(calls).toHaveLength(4)
    expect(store.retry()).toBe(true)
    expect(calls[4].request.cursor).toBe('cn')
    await fail(4, new IpcError('list_sessions', 'query.invalid_cursor'))
    expect(calls).toHaveLength(5)
    expect(store.more).toEqual({ kind: 'error', error: 'query.invalid_cursor' })
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it.each([
    ['a reload', (store: SessionListStore) => store.reload()],
    ['a new choice', (store: SessionListStore) => store.select(ALL)],
  ])('loads again on a refusal after %s', async (_, renew) => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'query.invalid_cursor'))
    await answer(2, ['n'], 'cn')
    renew(store)
    await answer(3, ['m'], 'cm')
    store.loadMore()
    await fail(4, new IpcError('list_sessions', 'query.invalid_cursor'))
    expect(calls).toHaveLength(6)
    expect(calls[5].request.cursor).toBeNull()
  })

  it('takes a refused first page as a failure', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await fail(0, new IpcError('list_sessions', 'query.invalid_cursor'))
    expect(calls).toHaveLength(1)
    expect(store.load).toEqual({ kind: 'error', error: 'query.invalid_cursor' })
  })
})

describe('SessionListStore refresh', () => {
  it('loads the first page again while the list holds just that page', async () => {
    const store = await firstPage()
    expect(store.refresh()).toBe(true)
    expect(calls[1].request.cursor).toBeNull()
    expect(ids(store)).toEqual(['a', 'b'])
    await answer(1, ['n', 'a', 'b'], 'c1')
    expect(ids(store)).toEqual(['n', 'a', 'b'])
  })

  it('loads again a first page that was the last', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await answer(0, ['a'], null)
    expect(store.refresh()).toBe(true)
  })

  it('does nothing once a second page is in, so a list scrolled further stays put', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], 'c2')
    expect(store.refresh()).toBe(false)
    expect(calls).toHaveLength(2)
  })

  it('does nothing while a next page is on its way', async () => {
    const store = await firstPage()
    store.loadMore()
    expect(store.refresh()).toBe(false)
  })

  it('does nothing while the first page is on its way, and loads it again after it failed', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    expect(store.refresh()).toBe(false)
    await fail(0, new IpcError('list_sessions', 'index.busy'))
    expect(store.refresh()).toBe(true)
    expect(store.refresh()).toBe(false)
    expect(calls).toHaveLength(2)
    await answer(1, ['a'], null)
    expect(store.load).toEqual({ kind: 'ready' })
  })

  it('loads again after a failed reload of one page, keeping its items until the answer', async () => {
    const store = await firstPage()
    store.reload()
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    expect(store.refresh()).toBe(true)
    expect(ids(store)).toEqual(['a', 'b'])
  })

  it('does nothing after a failed reload of a list scrolled further', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], 'c2')
    store.reload()
    await fail(2, new IpcError('list_sessions', 'index.busy'))
    expect(store.refresh()).toBe(false)
    expect(ids(store)).toEqual(['a', 'b', 'c'])
  })

  it('asks again while the index is still opening, one request at a time', async () => {
    const store = new SessionListStore()
    store.select(ALL)
    await fail(0, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.refresh()).toBe(true)
    expect(calls[1].request.cursor).toBeNull()
    for (let turn = 0; turn < AUTO_CALLS; turn += 1) expect(store.refresh()).toBe(false)
    await fail(1, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.refresh()).toBe(true)
    await answer(2, ['a'], 'c1')
    expect([ids(store), store.load]).toEqual([['a'], { kind: 'ready' }])
    expect(calls).toHaveLength(3)
  })

  it('does nothing while a reload of a list scrolled further waits for the index', async () => {
    const store = await firstPage()
    store.loadMore()
    await answer(1, ['c'], 'c2')
    store.reload()
    await fail(2, new IpcError('list_sessions', 'index.unavailable'))
    expect(store.refresh()).toBe(false)
    expect(ids(store)).toEqual(['a', 'b', 'c'])
    expect(calls).toHaveLength(3)
  })

  it('loads again when the second page failed and only the first is in', async () => {
    const store = await firstPage()
    store.loadMore()
    await fail(1, new IpcError('list_sessions', 'index.busy'))
    expect(store.refresh()).toBe(true)
  })
})

describe('SessionListStore against a model', () => {
  it('agrees over random runs of choices, pages, reloads, refreshes, answers and failures', async () => {
    const random = xorshift(MODEL_SEED)
    for (let run = 0; run < MODEL_RUNS; run += 1) {
      calls = []
      const store = new SessionListStore()
      const model = new ListModel()
      const steps = MODEL_MIN_STEPS + Math.floor(random() * MODEL_EXTRA_STEPS)
      for (let step = 0; step < steps; step += 1) {
        const where = `run ${run} step ${step}`
        const before = snapshot(store)
        const stale = await randomStep(random, store, model)
        if (stale) expect(snapshot(store), where).toEqual(before)
        expect(calls.map((call) => call.request), where).toEqual(model.requests)
        expect(ids(store), where).toEqual(model.items)
        expect(new Set(ids(store)).size, where).toBe(store.items.length)
        expect([store.cursor, store.done, store.load, store.more], where).toEqual([
          model.cursor,
          model.done,
          model.load,
          model.more,
        ])
        expect([store.scope, store.selectedId], where).toEqual([model.scope, model.selected])
      }
    }
  })
})

// How often a test lets the list ask for the next page on its own.
const AUTO_CALLS = 1000
const MODEL_SEED = 0x7e21_44c9
const MODEL_RUNS = 2000
const MODEL_MIN_STEPS = 4
const MODEL_EXTRA_STEPS = 16
const MODEL_SCOPES: readonly ListScope[] = [ALL, ROOT_2, PROJECT_5]
const MODEL_IDS = ['a', 'b', 'c', 'd', 'e', 'f']
const MODEL_KINDS = ['index.busy', 'index.unavailable', 'query.invalid_cursor', 'internal'] as const
// A step is a choice below the first share, then a reload, a refresh, a next page, a retry, a
// chosen session, then a pending call answered, and failed above the last share.
const SHARES = { choose: 0.1, reload: 0.17, refresh: 0.25, more: 0.41, retry: 0.45, pick: 0.5, answer: 0.85 } as const

function xorshift(seed: number): () => number {
  let state = seed
  return () => {
    state ^= state << 13
    state ^= state >>> 17
    state ^= state << 5
    return (state >>> 0) / 2 ** 32
  }
}

/** A call the model expects, with the list it belongs to and whether it asks for a first page. */
interface ModelCall {
  readonly list: number
  readonly first: boolean
  settled: boolean
}

/**
 * The design's rules, written from them and kept apart from the store. A list is one run from a
 * first page: a choice and a reload start a new one, and so does a refused cursor, once per choice
 * or reload. A call counts only while its list is the latest. A first page replaces the items, a
 * next page adds the ids not shown; the cursor is the latest page's; the last page has none. A
 * refresh reloads a list of at most one page whose first page is in, failed or waits for the
 * index.
 */
class ListModel {
  readonly requests: SessionListRequest[] = []
  readonly calls: ModelCall[] = []
  list = 0
  scope: ListScope = ALL
  chosen = false
  selected: string | null = null
  items: string[] = []
  pages = 0
  cursor: string | null = null
  done = false
  load: LoadState = { kind: 'idle' }
  more: LoadState = { kind: 'idle' }
  retried = false
  waiting = false

  choose(scope: ListScope): void {
    this.scope = scope
    this.chosen = true
    this.selected = null
    this.items = []
    this.pages = 0
    this.cursor = null
    this.done = false
    this.retried = false
    this.#first()
  }

  reload(): void {
    if (!this.chosen) return
    this.retried = false
    this.#first()
  }

  /** Whether the store should load again on a refresh now. */
  refreshes(): boolean {
    const settled = this.load.kind === 'ready' || this.load.kind === 'error' || this.waiting
    return settled && this.more.kind !== 'loading' && this.pages <= 1
  }

  /** Whether the store should ask for the next page now. */
  asksMore(): boolean {
    return this.load.kind === 'ready' && !this.done && this.more.kind !== 'loading' && this.more.kind !== 'error'
  }

  /** Whether the store should try again on retry now: the first page again, or the next page. */
  retries(): 'first' | 'next' | null {
    if (!this.chosen) return null
    if (this.load.kind === 'error') return 'first'
    return this.more.kind === 'error' ? 'next' : null
  }

  retry(): void {
    const what = this.retries()
    if (what === 'first') this.reload()
    else if (what === 'next') this.askMore()
  }

  askMore(): void {
    this.more = { kind: 'loading' }
    this.#call(false, this.cursor)
  }

  answer(call: ModelCall, ids: string[], next: string | null): void {
    if (call.list !== this.list) return
    const kept = call.first ? [] : this.items
    for (const id of ids) if (!kept.includes(id)) kept.push(id)
    this.items = [...kept]
    this.pages = call.first ? 1 : this.pages + 1
    this.cursor = next
    this.done = next === null
    if (call.first) this.load = { kind: 'ready' }
    else this.more = { kind: 'ready' }
  }

  fail(call: ModelCall, kind: (typeof MODEL_KINDS)[number]): void {
    if (call.list !== this.list) return
    if (call.first) {
      this.waiting = kind === 'index.unavailable'
      this.load = this.waiting ? { kind: 'loading' } : { kind: 'error', error: kind }
    } else if (kind === 'query.invalid_cursor' && !this.retried) {
      this.retried = true
      this.#first()
    } else {
      this.more = { kind: 'error', error: kind }
    }
  }

  #first(): void {
    this.list += 1
    this.waiting = false
    this.load = { kind: 'loading' }
    this.more = { kind: 'idle' }
    this.#call(true, null)
  }

  #call(first: boolean, cursor: string | null): void {
    const filter =
      this.scope.kind === 'all'
        ? { project_id: null, root_id: null }
        : this.scope.kind === 'root'
          ? { project_id: null, root_id: this.scope.rootId }
          : { project_id: this.scope.projectId, root_id: this.scope.rootId }
    this.requests.push({ ...filter, cursor, limit: 100 })
    this.calls.push({ list: this.list, first, settled: false })
  }
}

/** Takes one random step on both; `true` when it settled a call the model says is stale. */
async function randomStep(random: () => number, store: SessionListStore, model: ListModel): Promise<boolean> {
  const roll = random()
  const pick = (count: number): number => Math.floor(random() * count)
  if (roll < SHARES.choose) {
    const scope = MODEL_SCOPES[pick(MODEL_SCOPES.length)]
    store.select(scope)
    model.choose(scope)
  } else if (roll < SHARES.reload) {
    store.reload()
    model.reload()
  } else if (roll < SHARES.refresh) {
    const expected = model.refreshes()
    expect(store.refresh()).toBe(expected)
    if (expected) model.reload()
  } else if (roll < SHARES.more) {
    const expected = model.asksMore()
    expect(store.loadMore()).toBe(expected)
    if (expected) model.askMore()
  } else if (roll < SHARES.retry) {
    expect(store.retry()).toBe(model.retries() !== null)
    model.retry()
  } else if (roll < SHARES.pick) {
    const id = random() < 0.2 ? null : MODEL_IDS[pick(MODEL_IDS.length)]
    store.setSelected(id)
    model.selected = id
  } else {
    const open = model.calls.flatMap((call, index) => (call.settled ? [] : [index]))
    if (open.length === 0) return false
    const index = open[pick(open.length)]
    const call = model.calls[index]
    call.settled = true
    const stale = call.list !== model.list
    if (roll < SHARES.answer) {
      const ids = Array.from({ length: pick(4) }, () => MODEL_IDS[pick(MODEL_IDS.length)])
      const next = random() < 0.3 ? null : `c${index}`
      calls[index].answer.resolve(page(ids, next))
      model.answer(call, ids, next)
    } else {
      const kind = MODEL_KINDS[pick(MODEL_KINDS.length)]
      calls[index].answer.reject(new IpcError('list_sessions', kind))
      model.fail(call, kind)
    }
    await flush()
    return stale
  }
  return false
}
