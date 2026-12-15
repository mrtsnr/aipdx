import { describe, expect, expectTypeOf, it } from 'vitest'
import type { ErrorKind } from '../gen/ErrorKind'
import {
  BACKEND_ERROR_KINDS,
  COMMAND_NOT_FOUND_KIND,
  IpcError,
  NOT_ALLOWED_KIND,
  UNKNOWN_ERROR_KIND,
  backendErrorKind,
} from '../ipc'
import { appErrorKind, errorReason, type AppErrorKind } from './error-text'

const REASONS: Readonly<Record<AppErrorKind, string>> = {
  'index.unavailable': 'the index is still opening',
  'index.missing': 'the index has not been created yet',
  'index.not_ready': 'another AIPDX window is still preparing the index',
  'index.newer_schema': 'the index was made by a newer AIPDX version',
  'index.unusable': 'the index cannot be opened',
  'index.busy': 'the index is busy; try again in a moment',
  'index.corrupt': 'the index file is damaged',
  'index.failed': 'reading or writing the index failed',
  'index.setup_failed': 'the transcript folders could not be prepared for reading',
  'index.crashed': 'indexing hit an unexpected error',
  'query.invalid_cursor': 'the list changed while loading; reload it',
  'query.invalid_argument': 'the request was not valid',
  'query.not_found': 'this session is no longer in the index',
  internal: 'something unexpected went wrong',
  'ipc.command_not_found': 'this build does not have that feature yet',
  'ipc.not_allowed': 'the app did not allow this request',
  unknown: 'something went wrong',
}

const IPC_KINDS = [COMMAND_NOT_FOUND_KIND, NOT_ALLOWED_KIND, UNKNOWN_ERROR_KIND] as const
const EVERY_KIND: readonly AppErrorKind[] = [...BACKEND_ERROR_KINDS, ...IPC_KINDS]
const UNKNOWN_REASON = REASONS.unknown

/** An `IpcError` whose kind is read through a getter, counting the reads. */
function forgedError(kinds: readonly unknown[]): { readonly error: unknown; readonly reads: () => number } {
  let reads = 0
  const error = Object.create(IpcError.prototype, {
    kind: {
      get: () => kinds[Math.min(reads++, kinds.length - 1)],
    },
  }) as unknown
  return { error, reads: () => reads }
}

describe('AppErrorKind', () => {
  it('is every backend kind and the three kinds of the IPC module', () => {
    expectTypeOf<AppErrorKind>().toEqualTypeOf<
      ErrorKind | 'ipc.command_not_found' | 'ipc.not_allowed' | 'unknown'
    >()
  })

  it('has a reason for each of the 14 backend kinds and the 3 kinds of the IPC module', () => {
    expect(BACKEND_ERROR_KINDS).toHaveLength(14)
    expect(new Set(EVERY_KIND)).toEqual(new Set(Object.keys(REASONS)))
  })
})

describe('errorReason', () => {
  it.each(EVERY_KIND)('gives the plain-words reason of %s', (kind) => {
    expect(errorReason(kind)).toBe(REASONS[kind])
  })

  it('gives a different text for every kind but none that is a key', () => {
    const texts = EVERY_KIND.map(errorReason)
    expect(new Set(texts).size).toBe(EVERY_KIND.length)
    for (const text of texts) expect(text).not.toMatch(/^error\.kind\./)
  })

  it('starts every reason in lower case, as it fills a placeholder', () => {
    for (const kind of EVERY_KIND) expect(errorReason(kind)).toMatch(/^[a-z]/)
  })

  it.each(['not_found', 'INDEX.BUSY', 'index.busy ', '', 'constructor', '__proto__', 'toString'])(
    'gives the unknown reason for %j, which is not a kind',
    (value) => {
      expect(errorReason(value as AppErrorKind)).toBe(UNKNOWN_REASON)
    },
  )
})

describe('appErrorKind', () => {
  it.each(EVERY_KIND)('keeps the kind %s of an IpcError', (kind) => {
    expect(appErrorKind(new IpcError('index_status', kind))).toBe(kind)
  })

  it.each(['not_found', 'index.progress_unavailable', 'Index.busy', ''])(
    'gives unknown for an IpcError with the unlisted kind %j',
    (kind) => {
      expect(appErrorKind(new IpcError('index_status', kind))).toBe(UNKNOWN_ERROR_KIND)
    },
  )

  // Both read the kind on their own, so a filter added to one of them alone fails here.
  it.each([...EVERY_KIND, 'not_found', 'index.progress_unavailable', '__proto__', ''])(
    'agrees with backendErrorKind of the IPC module on an IpcError with the kind %j',
    (kind) => {
      const error = new IpcError('index_status', kind)
      const ipcKind = IPC_KINDS.find((known) => known === kind)
      expect(appErrorKind(error)).toBe(backendErrorKind(error) ?? ipcKind ?? UNKNOWN_ERROR_KIND)
    },
  )

  it.each([
    ['an Error whose message is a kind', new Error('index.corrupt')],
    ['the error of a failed subscription', new Error('index.progress_unavailable')],
    ['a plain object with a kind', { kind: 'index.corrupt' }],
    ['an object with the IpcError fields', { name: 'IpcError', command: 'index_status', kind: 'index.busy' }],
    ['a string that is a kind', 'index.corrupt'],
    ['null', null],
    ['undefined', undefined],
    ['a number', 7],
  ])('gives unknown for %s', (_, error) => {
    expect(appErrorKind(error)).toBe(UNKNOWN_ERROR_KIND)
  })

  it('reads the kind once and keeps what that read gave', () => {
    const forged = forgedError(['index.busy', 'ipc.not_allowed'])
    expect(appErrorKind(forged.error)).toBe('index.busy')
    expect(forged.reads()).toBe(1)
  })

  it('hands back the listed kind, not the value it read', () => {
    const forged = forgedError([new String('index.busy')])
    expect(appErrorKind(forged.error)).toBe(UNKNOWN_ERROR_KIND)
  })

  it('gives unknown when reading the kind throws', () => {
    const error = Object.create(IpcError.prototype, {
      kind: {
        get: () => {
          throw new Error('index.busy')
        },
      },
    }) as unknown
    expect(appErrorKind(error)).toBe(UNKNOWN_ERROR_KIND)
  })

  it('gives unknown for a proxy that throws in every trap', () => {
    const hostile = new Proxy(
      {},
      {
        get: () => {
          throw new Error('index.busy')
        },
        getPrototypeOf: () => {
          throw new Error('index.busy')
        },
      },
    )
    expect(appErrorKind(hostile)).toBe(UNKNOWN_ERROR_KIND)
  })
})
