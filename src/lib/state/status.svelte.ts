/**
 * The state of the index for the status bar: the answer of the status command, moved on by the
 * progress events of the indexer. Nothing runs on its own: `start()` subscribes to the events and
 * reads the status, and the function it returns stops both.
 */

import type { IndexPhase } from '../gen/IndexPhase'
import type { IndexProgress } from '../gen/IndexProgress'
import type { IndexStatus } from '../gen/IndexStatus'
import { appErrorKind, errorReason, type AppErrorKind } from '../i18n/error-text'
import { t, type MessageKey } from '../i18n/messages'
import { indexStatus, onIndexProgress } from '../ipc'

/** Where the store reads the status and the progress events; the IPC module by default. */
export interface StatusSource {
  readonly indexStatus: () => Promise<IndexStatus>
  readonly onIndexProgress: (handler: (progress: IndexProgress) => void) => Promise<() => void>
}

const IPC_SOURCE: StatusSource = { indexStatus, onIndexProgress }

/** Where an update comes from: a progress event, or an answer of the status command. */
type UpdateOrigin = 'event' | 'read'

// How far each phase is along; the indexing ends either ready or failed, so the two rank alike.
// A phase left out, repeated or not an `IndexPhase` fails the type check.
const PHASE_RANK = {
  starting: 0,
  scanning: 1,
  indexing: 2,
  ready: 3,
  failed: 3,
} as const satisfies Record<IndexPhase, number>

// The text of a failed phase without a known reason is the plain one.
const PHASE_TEXT = {
  starting: 'status.phase.starting',
  scanning: 'status.phase.scanning',
  indexing: 'status.phase.indexing',
  ready: 'status.phase.ready',
  failed: 'status.phase.failedPlain',
} as const satisfies Record<IndexPhase, MessageKey>

/**
 * Follows the index while started. Progress only moves forward: an update, from an event or the
 * status command, applies unless it is behind the one shown in the order of phase, transcripts
 * done and bytes done. An event carries no roots, size or failure, so those come from the latest
 * status answer, and an event that enters `ready` or `failed` reads the status again.
 */
export class IndexStatusStore {
  /** The latest state; `null` until the status command answers. A new frozen object per change. */
  status = $state.raw<IndexStatus | null>(null)
  /**
   * Goes up by one each time the indexing moves from another phase to `ready` or `failed`, so a
   * list can load again. An event into `ready` or `failed` before anything else was seen counts
   * too, as the move happened after the store started; a status that is already ready or failed
   * when first read does not count, and neither does a move between `ready` and `failed`.
   */
  settleCount = $state(0)
  #subscriptionFailure = $state<AppErrorKind | null>(null)
  #commandFailure = $state<AppErrorKind | null>(null)
  /**
   * Why the status cannot be followed: the kind the subscription failed with, or else the kind
   * the latest status read failed with until a read succeeds; `null` when neither failed.
   */
  readonly unavailable = $derived(this.#subscriptionFailure ?? this.#commandFailure)

  readonly #source: StatusSource
  #progress: IndexProgress | null = null
  #details: IndexStatus | null = null
  #stopRunning: (() => void) | null = null

  constructor(source: StatusSource = IPC_SOURCE) {
    this.#source = source
  }

  /**
   * Subscribes to the progress events, then reads the status. Returns the function that stops
   * both; after it, no event or answer changes the store. Starting again stops the run before.
   */
  start(): () => void {
    this.#stopRunning?.()
    let stopped = false
    let release: (() => void) | null = null
    const live = (): boolean => !stopped
    const stop = (): void => {
      if (stopped) return
      stopped = true
      if (this.#stopRunning === stop) this.#stopRunning = null
      release?.()
    }
    this.#stopRunning = stop
    this.#subscriptionFailure = null
    this.#commandFailure = null
    const subscribed = this.#source
      .onIndexProgress((progress) => {
        if (live()) this.#takeProgress(progress, live)
      })
      .then(
        (stopEvents) => {
          if (live()) release = stopEvents
          else stopEvents()
        },
        (error: unknown) => {
          if (live()) this.#subscriptionFailure = appErrorKind(error)
        },
      )
    void subscribed.then(() => this.#read(live))
    return stop
  }

  #takeProgress(progress: IndexProgress, live: () => boolean): void {
    const before = this.#progress?.phase
    if (!this.#advance(progress, 'event')) return
    this.#publish()
    if (progress.phase !== before && isSettled(progress.phase)) void this.#read(live)
  }

  #takeStatus(response: IndexStatus): void {
    // An answer behind the progress still gives the first roots and size.
    if (this.#advance(progressOf(response), 'read') || this.#details === null) this.#details = response
    this.#publish()
  }

  async #read(live: () => boolean): Promise<void> {
    if (!live()) return
    try {
      const response = await this.#source.indexStatus()
      if (!live()) return
      this.#commandFailure = null
      this.#takeStatus(response)
    } catch (error) {
      if (live()) this.#commandFailure = appErrorKind(error)
    }
  }

  // Takes `next` unless it is behind, and counts it when it settles the indexing.
  #advance(next: IndexProgress, origin: UpdateOrigin): boolean {
    const previous = this.#progress
    if (previous !== null && isBehind(next, previous)) return false
    this.#progress = next
    if (settles(previous, next, origin)) this.settleCount += 1
    return true
  }

  #publish(): void {
    const details = this.#details
    const progress = this.#progress
    if (details === null || progress === null) return
    const status: IndexStatus = {
      phase: progress.phase,
      // The reason belongs to a failed phase only, so a stale one never shows.
      failure: progress.phase === 'failed' ? details.failure : null,
      files_done: progress.files_done,
      files_total: progress.files_total,
      bytes_done: progress.bytes_done,
      bytes_total: progress.bytes_total,
      bad_lines: progress.bad_lines,
      roots: details.roots,
      watching: details.watching,
      readonly: details.readonly,
      retention: details.retention,
      db_bytes: details.db_bytes,
    }
    this.status = Object.freeze(status)
  }
}

/** What the indexing is doing, in words; when it failed, why, if the status says. */
export function phaseText(status: Pick<IndexStatus, 'phase' | 'failure'>): string {
  if (status.phase === 'failed' && status.failure !== null) {
    return t('status.phase.failed', { reason: errorReason(status.failure) })
  }
  return t(PHASE_TEXT[status.phase])
}

/** Why the status cannot be followed, in words. */
export function unavailableText(kind: AppErrorKind): string {
  return t('status.unavailable', { reason: errorReason(kind) })
}

/** The share of the planned bytes done, from 0 to 1; `null` when no bytes are planned. */
export function progressRatio(progress: IndexProgress): number | null {
  if (progress.bytes_total <= 0) return null
  return Math.min(progress.bytes_done / progress.bytes_total, 1)
}

function isSettled(phase: IndexPhase): boolean {
  return phase === 'ready' || phase === 'failed'
}

// A move into ready or failed after the store started: from a running phase, or from nothing
// when an event brings it. Only the first read may find the indexing already at an end.
function settles(previous: IndexProgress | null, next: IndexProgress, origin: UpdateOrigin): boolean {
  if (!isSettled(next.phase)) return false
  if (previous === null) return origin === 'event'
  return !isSettled(previous.phase)
}

// Compares phase, then transcripts done, then bytes done.
function isBehind(next: IndexProgress, current: IndexProgress): boolean {
  const steps = [
    PHASE_RANK[next.phase] - PHASE_RANK[current.phase],
    next.files_done - current.files_done,
    next.bytes_done - current.bytes_done,
  ]
  return (steps.find((step) => step !== 0) ?? 0) < 0
}

function progressOf(status: IndexStatus): IndexProgress {
  return {
    phase: status.phase,
    files_done: status.files_done,
    files_total: status.files_total,
    bytes_done: status.bytes_done,
    bytes_total: status.bytes_total,
    bad_lines: status.bad_lines,
  }
}
