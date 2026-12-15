import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ErrorKind } from '../gen/ErrorKind'
import type { IndexPhase } from '../gen/IndexPhase'
import type { IndexProgress } from '../gen/IndexProgress'
import type { IndexStatus } from '../gen/IndexStatus'
import { BACKEND_ERROR_KINDS, IpcError } from '../ipc'
import { IndexStatusStore, phaseText, progressRatio, unavailableText, type StatusSource } from './status.svelte'

// The IPC module as the store sees it: the real error type and kinds, mocked calls.
const ipc = vi.hoisted(() => ({ indexStatus: vi.fn(), onIndexProgress: vi.fn() }))
vi.mock('../ipc', async (importOriginal) => ({ ...(await importOriginal<typeof import('../ipc')>()), ...ipc }))

const PHASES: readonly IndexPhase[] = ['starting', 'scanning', 'indexing', 'ready', 'failed']
const RANK: Readonly<Record<IndexPhase, number>> = { starting: 0, scanning: 1, indexing: 2, ready: 3, failed: 3 }
const ROOT_A = { id: 1, display_path: '/synthetic/root-a' }
const ROOT_B = { id: 2, display_path: '/synthetic/root-b' }
const SECRET = 'backend text that must not travel'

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
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve()
}

function progress(phase: IndexPhase, filesDone = 0, bytesDone = 0, extra: Partial<IndexProgress> = {}): IndexProgress {
  return { phase, files_done: filesDone, files_total: 10, bytes_done: bytesDone, bytes_total: 1000, bad_lines: 0, ...extra }
}

function status(phase: IndexPhase, filesDone = 0, bytesDone = 0, extra: Partial<IndexStatus> = {}): IndexStatus {
  return {
    ...progress(phase, filesDone, bytesDone),
    failure: null,
    roots: [ROOT_A],
    watching: false,
    readonly: false,
    retention: null,
    db_bytes: 4096,
    ...extra,
  }
}

/**
 * Stands in for the IPC module the way it behaves: the handler is registered at once and may get
 * events before the subscription resolves; each event is a fresh frozen copy; after the stop
 * function, no event reaches the handler; the stop function returns nothing. Every status read
 * waits for an answer given by the test.
 */
class FakeIndex {
  readonly release = vi.fn((): void => undefined)
  readonly subscription = deferred<() => void>()
  readonly reads: Array<Deferred<IndexStatus>> = []
  readonly handlerResults: unknown[] = []
  #handlers: Array<(update: IndexProgress) => void> = []
  #released = false

  constructor() {
    ipc.onIndexProgress.mockImplementation(async (handler: (update: IndexProgress) => void) => {
      this.#handlers.push(handler)
      return this.subscription.promise
    })
    ipc.indexStatus.mockImplementation(async () => {
      const read = deferred<IndexStatus>()
      this.reads.push(read)
      return read.promise
    })
    this.release.mockImplementation(() => {
      this.#released = true
    })
  }

  /** Resolves the subscription with the stop function. */
  subscribe(): void {
    this.subscription.resolve(this.release)
  }

  emit(update: IndexProgress): void {
    if (this.#released) return
    for (const handler of this.#handlers) this.handlerResults.push(handler(Object.freeze({ ...update })))
  }

  answer(response: IndexStatus, read = this.reads.length - 1): void {
    this.reads[read].resolve(response)
  }

  fail(error: unknown, read = this.reads.length - 1): void {
    this.reads[read].reject(error)
  }
}

let fake: FakeIndex

beforeEach(() => {
  ipc.indexStatus.mockReset()
  ipc.onIndexProgress.mockReset()
  fake = new FakeIndex()
})

/** A started store whose subscription is in place and whose first read is pending. */
async function started(): Promise<{ store: IndexStatusStore; stop: () => void }> {
  const store = new IndexStatusStore()
  const stop = store.start()
  fake.subscribe()
  await flush()
  return { store, stop }
}

/** A started store that shows `first`. */
async function showing(first: IndexStatus): Promise<{ store: IndexStatusStore; stop: () => void }> {
  const run = await started()
  fake.answer(first)
  await flush()
  return run
}

const countsOf = (shown: IndexStatus | null) =>
  shown === null ? null : [shown.phase, shown.files_done, shown.bytes_done, shown.bad_lines]

describe('IndexStatusStore start', () => {
  it('subscribes first and reads the status once the subscription is in place', async () => {
    const store = new IndexStatusStore()
    store.start()
    expect(ipc.onIndexProgress).toHaveBeenCalledTimes(1)
    await flush()
    expect(ipc.indexStatus).not.toHaveBeenCalled()
    fake.subscribe()
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(1)
  })

  it('shows nothing until the status command answers, and then its answer', async () => {
    const { store } = await started()
    fake.emit(progress('indexing', 2, 200))
    expect(store.status).toBeNull()
    expect(store.unavailable).toBeNull()
    fake.answer(status('indexing', 3, 300))
    await flush()
    expect(store.status).toEqual(status('indexing', 3, 300))
  })

  it('reads from a source given to it in place of the IPC module', async () => {
    const source = { indexStatus: vi.fn(async () => status('ready', 4, 400)), onIndexProgress: vi.fn(async () => () => {}) }
    const store = new IndexStatusStore(source)
    store.start()
    await flush()
    expect(store.status).toEqual(status('ready', 4, 400))
    expect(ipc.indexStatus).not.toHaveBeenCalled()
    expect(ipc.onIndexProgress).not.toHaveBeenCalled()
  })

  it('hands out a new frozen status object for every change', async () => {
    const { store } = await showing(status('indexing', 1, 100))
    const first = store.status
    expect(Object.isFrozen(first)).toBe(true)
    fake.emit(progress('indexing', 2, 200))
    expect(store.status).not.toBe(first)
    expect(Object.isFrozen(store.status)).toBe(true)
    expect(countsOf(first)).toEqual(['indexing', 1, 100, 0])
  })

  it('calls the handler synchronously and gets nothing back from it, even when it reads again', async () => {
    await showing(status('indexing', 1, 100))
    fake.emit(progress('indexing', 2, 200))
    fake.emit(progress('ready', 10, 1000))
    expect(fake.handlerResults).toEqual([undefined, undefined])
  })
})

describe('IndexStatusStore merge', () => {
  it('keeps an event that comes before the status answer', async () => {
    const { store } = await started()
    fake.emit(progress('indexing', 5, 500, { bad_lines: 2 }))
    fake.answer(status('scanning', 0, 0, { roots: [ROOT_A, ROOT_B], db_bytes: 8192 }))
    await flush()
    expect(store.status).toEqual(
      status('indexing', 5, 500, { bad_lines: 2, roots: [ROOT_A, ROOT_B], db_bytes: 8192 }),
    )
  })

  it('takes an answer that is ahead of the events before it', async () => {
    const { store } = await started()
    fake.emit(progress('indexing', 5, 500))
    fake.answer(status('indexing', 6, 600, { db_bytes: 9000 }))
    await flush()
    expect(store.status).toEqual(status('indexing', 6, 600, { db_bytes: 9000 }))
  })

  it.each(PHASES.flatMap((current) => PHASES.map((next) => [current, next] as const)))(
    'from %s, an update to %s with equal counts applies only when its phase is not behind',
    async (current, next) => {
      const { store } = await showing(status(current, 3, 300))
      fake.emit(progress(next, 3, 300, { bad_lines: 7 }))
      const applies = RANK[next] >= RANK[current]
      expect(countsOf(store.status)).toEqual(applies ? [next, 3, 300, 7] : [current, 3, 300, 0])
    },
  )

  it.each([
    ['fewer transcripts done', progress('indexing', 4, 900), false],
    ['as many transcripts and fewer bytes done', progress('indexing', 5, 499), false],
    ['more transcripts and fewer bytes done', progress('indexing', 6, 10), true],
    ['as many transcripts and more bytes done', progress('indexing', 5, 501), true],
    ['a later phase with fewer counts', progress('ready', 0, 0), true],
    ['an earlier phase with more counts', progress('scanning', 9, 999), false],
  ])('within the order, an update with %s applies: %s', async (_, update, applies) => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(update)
    const shown = applies ? [update.phase, update.files_done, update.bytes_done, 0] : ['indexing', 5, 500, 0]
    expect(countsOf(store.status)).toEqual(shown)
  })

  it('applies an update equal in order, so totals and bad lines still change', async () => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(progress('indexing', 5, 500, { files_total: 12, bytes_total: 1200, bad_lines: 3 }))
    expect(store.status).toEqual(status('indexing', 5, 500, { files_total: 12, bytes_total: 1200, bad_lines: 3 }))
  })

  it('keeps the progress of the events over a late answer that is behind, but takes its roots as the first', async () => {
    const { store } = await started()
    fake.emit(progress('indexing', 7, 700))
    fake.answer(status('scanning', 0, 0, { roots: [ROOT_B], readonly: true, db_bytes: 123 }))
    await flush()
    expect(store.status).toEqual(status('indexing', 7, 700, { roots: [ROOT_B], readonly: true, db_bytes: 123 }))
  })

  it('does not let an answer that is behind replace the roots and size of an earlier answer', async () => {
    const { store } = await showing(status('indexing', 5, 500, { roots: [ROOT_A], db_bytes: 5000 }))
    fake.emit(progress('ready', 10, 1000))
    fake.answer(status('indexing', 4, 400, { roots: [ROOT_B], db_bytes: 1 }))
    await flush()
    expect(store.status).toEqual(status('ready', 10, 1000, { roots: [ROOT_A], db_bytes: 5000 }))
  })

  it('keeps roots, read-only flag and size from the last answer while events move on', async () => {
    const { store } = await showing(status('indexing', 1, 100, { roots: [ROOT_A, ROOT_B], readonly: true, db_bytes: 777 }))
    fake.emit(progress('indexing', 2, 200))
    fake.emit(progress('indexing', 3, 300))
    expect(store.status).toEqual(status('indexing', 3, 300, { roots: [ROOT_A, ROOT_B], readonly: true, db_bytes: 777 }))
    expect(fake.reads).toHaveLength(1)
  })
})

describe('IndexStatusStore reading again at the end', () => {
  it.each(['ready', 'failed'] as const)('reads the status again when an event enters %s', async (phase) => {
    await showing(status('indexing', 5, 500))
    fake.emit(progress(phase, 10, 1000))
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
  })

  it('takes the fresh roots, size and failure from the second read', async () => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(progress('failed', 6, 600))
    await flush()
    expect(store.status?.failure).toBeNull()
    expect(phaseText(store.status ?? status('starting'))).toBe('Indexing stopped')
    fake.answer(status('failed', 6, 600, { failure: 'index.crashed', roots: [ROOT_B], db_bytes: 6000 }))
    await flush()
    expect(store.status).toEqual(status('failed', 6, 600, { failure: 'index.crashed', roots: [ROOT_B], db_bytes: 6000 }))
    expect(phaseText(store.status ?? status('starting'))).toBe('Indexing stopped: indexing hit an unexpected error')
  })

  it('shows a failure without a reason as the plain stopped text', async () => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(progress('failed', 6, 600))
    await flush()
    fake.answer(status('failed', 6, 600, { failure: null }))
    await flush()
    expect(store.status?.phase).toBe('failed')
    expect(phaseText(store.status ?? status('starting'))).toBe('Indexing stopped')
  })

  it('reads again on an end event that comes before the first answer', async () => {
    const { store } = await started()
    fake.emit(progress('ready', 10, 1000))
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
    fake.answer(status('ready', 10, 1000, { db_bytes: 2 }), 1)
    fake.answer(status('indexing', 9, 900, { db_bytes: 1 }), 0)
    await flush()
    expect(store.status).toEqual(status('ready', 10, 1000, { db_bytes: 2 }))
    expect(store.settleCount).toBe(1)
  })

  it('does not read again for an event in the phase already shown', async () => {
    await showing(status('ready', 10, 1000))
    fake.emit(progress('ready', 10, 1000))
    fake.emit(progress('indexing', 2, 200))
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(1)
  })

  it('reads again when the end changes from failed to ready and drops the stale reason', async () => {
    const { store } = await showing(status('failed', 6, 600, { failure: 'index.crashed' }))
    fake.emit(progress('ready', 6, 600))
    expect(store.status?.phase).toBe('ready')
    expect(store.status?.failure).toBeNull()
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
    expect(store.settleCount).toBe(0)
  })

  it('reads again when the end changes from ready to failed and shows the reason it gets', async () => {
    const { store } = await showing(status('ready', 6, 600))
    fake.emit(progress('failed', 6, 600))
    await flush()
    fake.answer(status('failed', 6, 600, { failure: 'index.setup_failed' }))
    await flush()
    expect(phaseText(store.status ?? status('starting'))).toBe(
      'Indexing stopped: the transcript folders could not be prepared for reading',
    )
    expect(store.settleCount).toBe(0)
  })

  it('keeps the end it shows when the second read fails, and says why', async () => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(progress('ready', 10, 1000))
    await flush()
    fake.fail(new IpcError('index_status', 'index.busy'))
    await flush()
    expect(store.status?.phase).toBe('ready')
    expect(store.unavailable).toBe('index.busy')
  })
})

describe('IndexStatusStore settleCount', () => {
  it.each(['ready', 'failed'] as const)('stays at 0 when the first answer is already %s', async (phase) => {
    const { store } = await showing(status(phase, 10, 1000))
    expect(store.settleCount).toBe(0)
  })

  it.each(['ready', 'failed'] as const)('goes up once when an event moves the indexing to %s', async (phase) => {
    const { store } = await showing(status('indexing', 5, 500))
    fake.emit(progress(phase, 10, 1000))
    fake.emit(progress(phase, 10, 1000))
    await flush()
    fake.answer(status(phase, 10, 1000))
    await flush()
    expect(store.settleCount).toBe(1)
  })

  it('goes up when the answer moves past events seen before it', async () => {
    const { store } = await started()
    fake.emit(progress('indexing', 5, 500))
    fake.answer(status('ready', 10, 1000))
    await flush()
    expect(store.settleCount).toBe(1)
  })

  it('does not go up for events that do not end the indexing', async () => {
    const { store } = await showing(status('starting'))
    for (const update of [progress('scanning'), progress('indexing', 1, 100), progress('indexing', 2, 200)]) {
      fake.emit(update)
    }
    expect(store.settleCount).toBe(0)
  })

  it.each(PHASES.flatMap((current) => PHASES.map((next) => [current, next] as const)))(
    'from %s to %s it goes up only from a running phase to an end',
    async (current, next) => {
      const { store } = await showing(status(current, 3, 300))
      fake.emit(progress(next, 3, 300))
      const running = (phase: IndexPhase) => phase !== 'ready' && phase !== 'failed'
      expect(store.settleCount).toBe(running(current) && !running(next) ? 1 : 0)
    },
  )

  it.each([
    ['event', 'starting', 0],
    ['event', 'scanning', 0],
    ['event', 'indexing', 0],
    ['event', 'ready', 1],
    ['event', 'failed', 1],
    ['read', 'starting', 0],
    ['read', 'scanning', 0],
    ['read', 'indexing', 0],
    ['read', 'ready', 0],
    ['read', 'failed', 0],
  ] as const)('a first %s update in %s counts %d', async (origin, phase, count) => {
    const { store } = await started()
    if (origin === 'event') fake.emit(progress(phase, 10, 1000))
    else fake.answer(status(phase, 10, 1000))
    await flush()
    expect(store.settleCount).toBe(count)
    for (let read = 0; read < fake.reads.length; read += 1) fake.answer(status(phase, 10, 1000), read)
    await flush()
    expect(store.settleCount).toBe(count)
  })

  it('counts an event into ready that comes before the first answer, though both answers say ready', async () => {
    const { store } = await started()
    fake.emit(progress('ready', 10, 1000))
    await flush()
    fake.answer(status('ready', 10, 1000), 0)
    fake.answer(status('ready', 10, 1000), 1)
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
    expect(store.status?.phase).toBe('ready')
    expect(store.settleCount).toBe(1)
  })

  it('agrees with a model of the rule over random runs of events, answers and failed reads', async () => {
    const random = xorshift(MODEL_SEED)
    for (let run = 0; run < MODEL_RUNS; run += 1) {
      const source = new ScriptedSource()
      const store = new IndexStatusStore(source)
      const model = new SettleModel()
      store.start()
      const steps = MODEL_MIN_STEPS + Math.floor(random() * MODEL_EXTRA_STEPS)
      for (let step = 0; step < steps; step += 1) {
        await takeRandomStep(random, source, model)
        expect(store.settleCount, `run ${run} step ${step}`).toBe(model.count)
        expect(source.reads.length, `run ${run} step ${step}`).toBe(model.reads)
        expect(countsOf(store.status)?.slice(0, 3) ?? null, `run ${run} step ${step}`).toEqual(model.shown())
      }
    }
  })
})

const MODEL_SEED = 0x2f6b_1d3a
const MODEL_RUNS = 2500
const MODEL_MIN_STEPS = 4
const MODEL_EXTRA_STEPS = 14
const MODEL_COUNTER_VALUES = 3
// A step is an event below the first share, else the subscription settling (once) below the
// second, else a pending read answered below the third or failed above it.
const MODEL_EVENT_SHARE = 0.4
const MODEL_SUBSCRIBE_SHARE = 0.55
const MODEL_ANSWER_SHARE = 0.9
const ENDS: ReadonlySet<IndexPhase> = new Set(['ready', 'failed'])

/** A xorshift32 generator: the same seed gives the same runs, so a failure can be replayed. */
function xorshift(seed: number): () => number {
  let state = seed
  return () => {
    state ^= state << 13
    state ^= state >>> 17
    state ^= state << 5
    return (state >>> 0) / 2 ** 32
  }
}

/** A status source driven by the model test: every subscription and read waits for it. */
class ScriptedSource implements StatusSource {
  readonly subscription = deferred<() => void>()
  readonly reads: Array<Deferred<IndexStatus>> = []
  readonly open: number[] = []
  subscribed = false
  #handler: ((update: IndexProgress) => void) | null = null

  readonly indexStatus = (): Promise<IndexStatus> => {
    const read = deferred<IndexStatus>()
    this.open.push(this.reads.length)
    this.reads.push(read)
    return read.promise
  }

  readonly onIndexProgress = (handler: (update: IndexProgress) => void): Promise<() => void> => {
    this.#handler = handler
    return this.subscription.promise
  }

  emit(update: IndexProgress): void {
    this.#handler?.(Object.freeze({ ...update }))
  }

  /** Takes a pending read out of the open ones; `null` when none is pending. */
  take(random: () => number): Deferred<IndexStatus> | null {
    if (this.open.length === 0) return null
    const [index] = this.open.splice(Math.floor(random() * this.open.length), 1)
    return this.reads[index]
  }
}

/**
 * The design's rule, kept apart from the store: an update applies unless its (rank, transcripts
 * done, bytes done) key is lower; a move into an end counts when the update came after the start,
 * that is from a running phase, or from nothing by an event; an event that changes the phase into
 * an end asks for one more read, and so does the subscription once it settles.
 */
class SettleModel {
  count = 0
  reads = 0
  #latest: IndexProgress | null = null
  #answered = false

  apply(update: IndexProgress, origin: 'event' | 'read'): void {
    // Any answer, even one behind, gives the roots and size, so the status shows from then on.
    if (origin === 'read') this.#answered = true
    const before = this.#latest
    if (before !== null && keyOf(update) < keyOf(before)) return
    this.#latest = update
    const cameAfterStart = before === null ? origin === 'event' : !ENDS.has(before.phase)
    if (cameAfterStart && ENDS.has(update.phase)) this.count += 1
    if (origin === 'event' && ENDS.has(update.phase) && update.phase !== before?.phase) this.reads += 1
  }

  shown(): readonly [IndexPhase, number, number] | null {
    const latest = this.#latest
    if (!this.#answered || latest === null) return null
    return [latest.phase, latest.files_done, latest.bytes_done]
  }
}

// The counts stay below MODEL_COUNTER_VALUES, so the key orders by rank, then transcripts, then bytes.
function keyOf(update: IndexProgress): number {
  return (RANK[update.phase] * MODEL_COUNTER_VALUES + update.files_done) * MODEL_COUNTER_VALUES + update.bytes_done
}

function randomProgress(random: () => number): IndexProgress {
  const pick = (): number => Math.floor(random() * MODEL_COUNTER_VALUES)
  return progress(PHASES[Math.floor(random() * PHASES.length)], pick(), pick(), { bad_lines: pick() })
}

async function takeRandomStep(random: () => number, source: ScriptedSource, model: SettleModel): Promise<void> {
  const roll = random()
  if (roll < MODEL_EVENT_SHARE) {
    const update = randomProgress(random)
    source.emit(update)
    model.apply(update, 'event')
    return
  }
  if (!source.subscribed && roll < MODEL_SUBSCRIBE_SHARE) {
    source.subscribed = true
    source.subscription.resolve(() => undefined)
    model.reads += 1
    await flush()
    return
  }
  const read = source.take(random)
  if (read === null) return
  if (roll < MODEL_ANSWER_SHARE) {
    const answer = randomProgress(random)
    read.resolve(status(answer.phase, answer.files_done, answer.bytes_done, { bad_lines: answer.bad_lines }))
    model.apply(answer, 'read')
  } else {
    read.reject(new IpcError('index_status', 'index.busy'))
  }
  await flush()
}

describe('IndexStatusStore stop', () => {
  it('ignores events and answers that come after it', async () => {
    const { store, stop } = await started()
    fake.emit(progress('indexing', 1, 100))
    stop()
    fake.answer(status('indexing', 2, 200))
    await flush()
    expect(store.status).toBeNull()
    expect(store.settleCount).toBe(0)
  })

  it('leaves the shown status as it was and ends the subscription once', async () => {
    const { store, stop } = await showing(status('indexing', 1, 100))
    stop()
    stop()
    expect(fake.release).toHaveBeenCalledTimes(1)
    fake.emit(progress('ready', 10, 1000))
    await flush()
    expect(countsOf(store.status)).toEqual(['indexing', 1, 100, 0])
    expect(ipc.indexStatus).toHaveBeenCalledTimes(1)
  })

  it('ignores events that reach the handler after it, as a slow subscription would deliver', async () => {
    const store = new IndexStatusStore()
    const stop = store.start()
    stop()
    fake.emit(progress('ready', 10, 1000))
    fake.subscribe()
    await flush()
    expect(store.status).toBeNull()
    expect(store.settleCount).toBe(0)
    expect(ipc.indexStatus).not.toHaveBeenCalled()
  })

  it('ignores events from a source that keeps delivering after its stop function', async () => {
    let deliver: (update: IndexProgress) => void = () => {}
    const source = {
      indexStatus: vi.fn(async () => status('indexing', 1, 100)),
      onIndexProgress: vi.fn(async (handler: (update: IndexProgress) => void) => {
        deliver = handler
        return () => {}
      }),
    }
    const store = new IndexStatusStore(source)
    const stop = store.start()
    await flush()
    stop()
    deliver(progress('ready', 10, 1000))
    await flush()
    expect(countsOf(store.status)).toEqual(['indexing', 1, 100, 0])
    expect(store.settleCount).toBe(0)
    expect(source.indexStatus).toHaveBeenCalledTimes(1)
  })

  it('ends a subscription that resolves after it at once and never reads the status', async () => {
    const store = new IndexStatusStore()
    const stop = store.start()
    stop()
    expect(fake.release).not.toHaveBeenCalled()
    fake.subscribe()
    await flush()
    expect(fake.release).toHaveBeenCalledTimes(1)
    expect(ipc.indexStatus).not.toHaveBeenCalled()
  })

  it('ignores a read that fails after it', async () => {
    const { store, stop } = await started()
    stop()
    fake.fail(new IpcError('index_status', 'index.busy'))
    await flush()
    expect(store.unavailable).toBeNull()
  })

  it('ignores a subscription that fails after it', async () => {
    const store = new IndexStatusStore()
    const stop = store.start()
    stop()
    fake.subscription.reject(new Error('index.progress_unavailable'))
    await flush()
    expect(store.unavailable).toBeNull()
    expect(ipc.indexStatus).not.toHaveBeenCalled()
  })
})

describe('IndexStatusStore starting again', () => {
  it('stops the run before, whose late answer and events then change nothing', async () => {
    const store = new IndexStatusStore()
    const firstStop = store.start()
    fake.subscribe()
    await flush()
    const firstRead = fake.reads[0]
    store.start()
    expect(fake.release).toHaveBeenCalledTimes(1)
    await flush()
    expect(ipc.onIndexProgress).toHaveBeenCalledTimes(2)
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
    firstRead.resolve(status('ready', 10, 1000))
    await flush()
    expect(store.status).toBeNull()
    fake.answer(status('indexing', 2, 200))
    await flush()
    expect(countsOf(store.status)).toEqual(['indexing', 2, 200, 0])
    firstStop()
    expect(fake.release).toHaveBeenCalledTimes(1)
  })

  it('works again after a stop, keeping what it showed until the new answer', async () => {
    const { store, stop } = await showing(status('indexing', 1, 100))
    stop()
    store.start()
    await flush()
    expect(countsOf(store.status)).toEqual(['indexing', 1, 100, 0])
    fake.answer(status('indexing', 2, 200))
    await flush()
    expect(countsOf(store.status)).toEqual(['indexing', 2, 200, 0])
  })

  it('clears the failure of the run before', async () => {
    const store = new IndexStatusStore()
    store.start()
    fake.subscribe()
    await flush()
    fake.fail(new IpcError('index_status', 'ipc.command_not_found'))
    await flush()
    expect(store.unavailable).toBe('ipc.command_not_found')
    store.start()
    expect(store.unavailable).toBeNull()
  })
})

describe('IndexStatusStore unavailable', () => {
  it('names the IPC kind when the build has no status command', async () => {
    const { store } = await started()
    fake.fail(new IpcError('index_status', 'ipc.command_not_found'))
    await flush()
    expect(store.unavailable).toBe('ipc.command_not_found')
    expect(store.status).toBeNull()
    expect(unavailableText(store.unavailable ?? 'unknown')).toBe(
      'Index status is not available: this build does not have that feature yet',
    )
  })

  it.each(BACKEND_ERROR_KINDS)('keeps the backend kind %s of a failed read', async (kind: ErrorKind) => {
    const { store } = await started()
    fake.fail(new IpcError('index_status', kind))
    await flush()
    expect(store.unavailable).toBe(kind)
  })

  it.each([
    ['an Error whose message is a kind', new Error('index.corrupt')],
    ['a plain object with a kind', { kind: 'index.corrupt', message: SECRET }],
    ['a string', SECRET],
  ])('gives unknown for a read that fails with %s, never its text', async (_, error) => {
    const { store } = await started()
    fake.fail(error)
    await flush()
    expect(store.unavailable).toBe('unknown')
  })

  it('gives unknown when the read throws before it returns a promise', async () => {
    ipc.indexStatus.mockImplementation(() => {
      throw new Error(SECRET)
    })
    const { store } = await started()
    expect(store.unavailable).toBe('unknown')
  })

  it('says the status is unavailable when the subscription fails, though the read works', async () => {
    const store = new IndexStatusStore()
    store.start()
    fake.subscription.reject(new Error('index.progress_unavailable'))
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(1)
    fake.answer(status('ready', 10, 1000))
    await flush()
    expect(store.status).toEqual(status('ready', 10, 1000))
    expect(store.unavailable).toBe('unknown')
    expect(unavailableText('unknown')).toBe('Index status is not available: something went wrong')
  })

  it('keeps following events when the first read fails, and clears the kind once a read works', async () => {
    const { store } = await started()
    fake.fail(new IpcError('index_status', 'index.unavailable'))
    await flush()
    expect(store.unavailable).toBe('index.unavailable')
    fake.emit(progress('ready', 10, 1000))
    await flush()
    expect(ipc.indexStatus).toHaveBeenCalledTimes(2)
    fake.answer(status('ready', 10, 1000))
    await flush()
    expect(store.unavailable).toBeNull()
    expect(store.status?.phase).toBe('ready')
  })

  it('names the subscription failure when both fail', async () => {
    const store = new IndexStatusStore()
    store.start()
    fake.subscription.reject(new IpcError('index_status', 'ipc.not_allowed'))
    await flush()
    fake.fail(new IpcError('index_status', 'index.busy'))
    await flush()
    expect(store.unavailable).toBe('ipc.not_allowed')
  })
})

describe('phaseText', () => {
  it.each([
    ['starting', 'Opening the index\u2026'],
    ['scanning', 'Looking for transcripts\u2026'],
    ['indexing', 'Indexing transcripts'],
    ['ready', 'Index ready'],
    ['failed', 'Indexing stopped'],
  ] as const)('writes %s as %s', (phase, text) => {
    expect(phaseText({ phase, failure: null })).toBe(text)
  })

  it('names the reason a failed indexing gives', () => {
    expect(phaseText({ phase: 'failed', failure: 'index.corrupt' })).toBe('Indexing stopped: the index file is damaged')
  })

  it('leaves out a reason in a phase that has not failed', () => {
    expect(phaseText({ phase: 'ready', failure: 'index.corrupt' })).toBe('Index ready')
  })
})

describe('progressRatio', () => {
  it.each([
    [0, 0, null],
    [5, 0, null],
    [0, 200, 0],
    [50, 200, 0.25],
    [200, 200, 1],
    [300, 200, 1],
  ])('gives %d of %d bytes as %s', (done, total, ratio) => {
    expect(progressRatio(progress('indexing', 0, done, { bytes_total: total }))).toBe(ratio)
  })
})
