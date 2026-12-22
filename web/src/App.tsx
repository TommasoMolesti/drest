import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import './App.css'
import { ClusterView } from './ClusterView'
import { changesMembers, describe, endTime, eventTimes, hasRoles, placesOf, snapshotAt, violations } from './replay'
import { parseTrace, type Trace } from './trace'
import init, { findBug, maxSeed, simulate } from './wasm/drest_wasm.js'

/** Simulated milliseconds shown per real second at 1× speed. */
const BASE_RATE = 100
const SPEEDS = [0.25, 0.5, 1, 2, 4, 16, 64]
/**
 * Settings of every run started from the page. They match the simulator's
 * defaults (`Config::new`), which `findBug` uses, so a seed it reports
 * shows its violation when it is run here. Keep them in step.
 */
const NODES = 3
const DURATION_MS = 10_000
const FIRST_SEED = 42
/** Seeds tried per step of a search, between two repaints of the page. */
const SEARCH_BATCH = 20
/** A search gives up after this many seeds. */
const SEARCH_LIMIT = 100_000
/**
 * A search with Raft stops after this many seeds: Raft is expected to
 * find no violation in them, and the page says so.
 */
const RAFT_SEARCH_LIMIT = 1_000

type Protocol = 'raft' | 'naive'
const PROTOCOL_NAMES: Record<string, string> = { raft: 'Raft', naive: 'Naive replication' }
const PROTOCOLS: { value: Protocol; label: string }[] = [
  { value: 'raft', label: 'Raft' },
  { value: 'naive', label: 'Naive' },
]

function App() {
  const [ready, setReady] = useState(false)
  const [trace, setTrace] = useState<Trace | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [status, setStatus] = useState<string | null>(null)
  const [seedText, setSeedText] = useState(String(FIRST_SEED))
  const [protocol, setProtocol] = useState<Protocol>('raft')
  /** Whether nodes join and leave during the run; only with Raft. */
  const [membership, setMembership] = useState(false)
  const [searching, setSearching] = useState(false)
  const [time, setTime] = useState(0)
  const [playing, setPlaying] = useState(false)
  const [speed, setSpeed] = useState(4)
  /** The next step of a running search, so that Stop can cancel it. */
  const pendingSearch = useRef<number | null>(null)

  const show = useCallback((next: Trace) => {
    setTrace(next)
    setTime(0)
    setPlaying(false)
    setError(null)
  }, [])

  const runSeed = useCallback(
    (seed: number, protocol: Protocol, membership: boolean) => {
      try {
        show(parseTrace(simulate(seed, NODES, DURATION_MS, protocol, membership)))
        setSeedText(String(seed))
        setStatus(null)
      } catch (reason) {
        setStatus(null)
        setError(message(reason))
      }
    },
    [show],
  )

  useEffect(() => {
    init()
      .then(() => {
        setReady(true)
        runSeed(FIRST_SEED, 'raft', false)
      })
      .catch((reason: unknown) => setError(`Could not load the simulator: ${message(reason)}`))
  }, [runSeed])

  const seed = parseSeed(seedText)

  const stopSearch = (note: string | null) => {
    if (pendingSearch.current !== null) {
      clearTimeout(pendingSearch.current)
      pendingSearch.current = null
    }
    setSearching(false)
    setStatus(note)
  }

  const searchFrom = (start: number) => {
    const limit = protocol === 'raft' ? RAFT_SEARCH_LIMIT : SEARCH_LIMIT
    setSearching(true)
    setError(null)
    const step = (from: number) => {
      pendingSearch.current = null
      setStatus(`Trying seeds from ${from}…`)
      let found: number | undefined
      try {
        found = findBug(from, Math.min(SEARCH_BATCH, start + limit - from), protocol, membership)
      } catch (reason) {
        setSearching(false)
        setError(message(reason))
        return
      }
      if (found !== undefined) {
        setSearching(false)
        runSeed(found, protocol, membership)
        setStatus(`Seed ${found} breaks a check: the first one from ${start}.`)
      } else if (from + SEARCH_BATCH - start >= limit || from + SEARCH_BATCH > maxSeed()) {
        const last = Math.min(start + limit - 1, from + SEARCH_BATCH - 1, maxSeed())
        setSearching(false)
        setStatus(
          protocol === 'raft'
            ? `No violation in seeds ${start} to ${last}, as expected: Raft keeps every write. Switch to Naive to see a bug.`
            : `No violation in seeds ${start} to ${last}.`,
        )
      } else {
        // Let the page repaint between batches.
        pendingSearch.current = window.setTimeout(() => step(from + SEARCH_BATCH), 0)
      }
    }
    step(start)
  }

  const openFile = async (file: File) => {
    try {
      show(parseTrace(await file.text()))
      setStatus(`Opened ${file.name}.`)
    } catch (reason) {
      setStatus(null)
      setError(message(reason))
    }
  }

  const end = trace ? endTime(trace) : 0
  const times = useMemo(() => (trace ? eventTimes(trace) : []), [trace])
  const found = useMemo(() => (trace ? violations(trace) : []), [trace])
  const changing = useMemo(() => (trace ? changesMembers(trace) : false), [trace])
  const layout = useMemo(() => (trace ? placesOf(trace) : null), [trace])
  const roles = useMemo(() => (trace ? hasRoles(trace) : false), [trace])

  useEffect(() => {
    if (!playing) {
      return
    }
    let frame = 0
    let last = performance.now()
    const tick = (now: number) => {
      const elapsed = (now - last) / 1000
      last = now
      setTime((current) => {
        const next = current + elapsed * BASE_RATE * speed
        if (next >= end) {
          setPlaying(false)
          return end
        }
        return next
      })
      frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [playing, speed, end])

  const stepForward = () => {
    setPlaying(false)
    setTime(times.find((t) => t > time) ?? end)
  }
  const stepBack = () => {
    setPlaying(false)
    setTime([...times].reverse().find((t) => t < time) ?? 0)
  }
  const togglePlay = () => {
    if (!playing && time >= end) {
      setTime(0)
    }
    setPlaying(!playing)
  }
  const jumpTo = (t: number) => {
    setPlaying(false)
    setTime(t)
  }

  const snapshot = trace ? snapshotAt(trace, time) : null
  const recent = snapshot ? snapshot.past.slice(-12).reverse() : []

  return (
    <main className="app">
      <header>
        <h1>Drest visualizer</h1>
        <p>
          The deterministic simulator runs in your browser, compiled to WebAssembly, and breaks the
          cluster with crashes, power losses and network splits. Nodes run <strong>Raft</strong>,
          which should survive all of it, or <strong>Naive</strong> replication, which is wrong on
          purpose: pick a seed, or let the simulator look for one that breaks a check.
        </p>
      </header>

      <form
        className="toolbar"
        onSubmit={(event) => {
          event.preventDefault()
          if (seed !== null) {
            runSeed(seed, protocol, membership)
          }
        }}
      >
        <label>
          Seed{' '}
          <input
            type="text"
            inputMode="numeric"
            value={seedText}
            onChange={(event) => setSeedText(event.target.value)}
            aria-invalid={seed === null}
            size={12}
          />
        </label>
        <label>
          Protocol{' '}
          <select
            value={protocol}
            disabled={searching}
            onChange={(event) => {
              const next = event.target.value as Protocol
              const members = membership && next === 'raft'
              setProtocol(next)
              setMembership(members)
              if (ready && seed !== null) {
                runSeed(seed, next, members)
              }
            }}
          >
            {PROTOCOLS.map(({ value, label }) => (
              <option key={value} value={value}>{label}</option>
            ))}
          </select>
        </label>
        <label title={protocol === 'raft' ? undefined : 'Only Raft can change its members'}>
          <input
            type="checkbox"
            checked={membership}
            disabled={searching || protocol !== 'raft'}
            onChange={(event) => {
              const next = event.target.checked
              setMembership(next)
              if (ready && seed !== null) {
                runSeed(seed, protocol, next)
              }
            }}
          />{' '}
          Nodes join and leave
        </label>
        <button type="submit" disabled={!ready || searching || seed === null}>
          Run
        </button>
        {searching ? (
          <button type="button" onClick={() => stopSearch('Search stopped.')}>
            Stop
          </button>
        ) : (
          <button
            type="button"
            disabled={!ready || seed === null}
            onClick={() => seed !== null && searchFrom(seed)}
          >
            Find a bug
          </button>
        )}
        <label className={searching ? 'file disabled' : 'file'}>
          Open trace…
          <input
            type="file"
            accept=".jsonl,application/x-ndjson,text/plain"
            disabled={searching}
            onChange={(event) => {
              const file = event.target.files?.[0]
              if (file) {
                void openFile(file)
              }
              event.target.value = ''
            }}
          />
        </label>
      </form>

      {status && <p className="status">{status}</p>}
      {error && <p className="error">{error}</p>}

      {trace && snapshot && layout && (
        <>
          <p className="summary">
            {PROTOCOL_NAMES[trace.header.protocol] ?? trace.header.protocol}, {changing ? 'nodes join and leave' : `${trace.header.nodes.length} nodes`}, {trace.events.length} events
            {trace.header.seed === null ? ', hand-written trace' : `, seed ${trace.header.seed}`}.
          </p>

          {changing && snapshot.members && (
            <p className="members">
              <strong>Voters:</strong> {snapshot.members.voters.join(', ')}
              {snapshot.members.learners.length > 0 && (
                <>
                  {' · '}<strong>Learners:</strong> {snapshot.members.learners.join(', ')}
                </>
              )}
              {' · '}A write needs {Math.floor(snapshot.members.voters.length / 2) + 1} of {snapshot.members.voters.length} voters.
            </p>
          )}

          {found.length > 0 && (
            <div className="violation-banner">
              <span>
                <strong>First violation, at {found[0].t} ms:</strong> {found[0].description}
                {found.length > 1 && ` (${found.length - 1} more later, marked on the timeline)`}
              </span>
              <button type="button" onClick={() => jumpTo(found[0].t)}>
                Show
              </button>
            </div>
          )}

          <div className="layout">
            <ClusterView snapshot={snapshot} layout={layout} roles={roles} changing={changing} />

            <aside className="log" aria-label="Recent events">
              <h2>Events</h2>
              <ol>
                {recent.map((event, index) => (
                  <li key={snapshot.past.length - index} className={event.kind === 'violation' ? 'violation' : undefined}>
                    <span className="time">{event.t} ms</span> {describe(event)}
                  </li>
                ))}
              </ol>
            </aside>
          </div>

          <div className="controls">
            <button type="button" onClick={stepBack} aria-label="Previous event">⏮</button>
            <button type="button" onClick={togglePlay}>{playing ? 'Pause' : 'Play'}</button>
            <button type="button" onClick={stepForward} aria-label="Next event">⏭</button>
            <div className="timeline">
              <input
                type="range"
                min={0}
                max={end}
                step={1}
                value={time}
                onChange={(event) => jumpTo(Number(event.target.value))}
                aria-label="Simulated time"
              />
              {found.map((violation, index) => (
                <span
                  key={index}
                  className="marker"
                  style={{
                    // The thumb's centre travels the track minus one thumb width.
                    left: `calc(var(--thumb) / 2 + (100% - var(--thumb)) * ${end === 0 ? 0 : violation.t / end})`,
                  }}
                  title={`Violation at ${violation.t} ms`}
                />
              ))}
            </div>
            <span className="clock">{Math.round(time)} / {end} ms</span>
            <select value={speed} onChange={(event) => setSpeed(Number(event.target.value))} aria-label="Speed">
              {SPEEDS.map((value) => (
                <option key={value} value={value}>{value}×</option>
              ))}
            </select>
          </div>

          <footer>
            {roles ? (
              <>
                <span className="legend follower">follower</span>
                <span className="legend candidate">candidate</span>
                <span className="legend leader">leader</span>
              </>
            ) : (
              <span className="legend up">up</span>
            )}
            {changing && (
              <>
                <span className="legend learner">learner, does not vote yet</span>
                <span className="legend outside">not a member</span>
              </>
            )}
            <span className="legend down">crashed</span>
            <span className="legend lost">lost message</span>
            <span className="legend cut">network split</span>
            <span className="legend violation">violation</span>
          </footer>
        </>
      )}

      {!trace && !error && <p>Loading the simulator…</p>}
    </main>
  )
}

/** The seed typed in the field, or null if it is not a valid seed. */
function parseSeed(text: string): number | null {
  if (!/^\d+$/.test(text.trim())) {
    return null
  }
  const value = Number(text.trim())
  return Number.isSafeInteger(value) ? value : null
}

function message(reason: unknown): string {
  return reason instanceof Error ? reason.message : String(reason)
}

export default App
