import { useEffect, useMemo, useState } from 'react'
import './App.css'
import { ClusterView } from './ClusterView'
import { describe, endTime, eventTimes, snapshotAt } from './replay'
import { parseTrace, type Trace } from './trace'

const TRACE_URL = './traces/election.jsonl'
/** Simulated milliseconds shown per real second at 1× speed. */
const BASE_RATE = 100
const SPEEDS = [0.25, 0.5, 1, 2, 4]

function App() {
  const [trace, setTrace] = useState<Trace | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [time, setTime] = useState(0)
  const [playing, setPlaying] = useState(false)
  const [speed, setSpeed] = useState(1)

  useEffect(() => {
    fetch(TRACE_URL)
      .then((response) => {
        if (!response.ok) {
          throw new Error(`Could not load ${TRACE_URL} (${response.status}).`)
        }
        return response.text()
      })
      .then((text) => setTrace(parseTrace(text)))
      .catch((reason: unknown) => setError(reason instanceof Error ? reason.message : String(reason)))
  }, [])

  const end = trace ? endTime(trace) : 0
  const times = useMemo(() => (trace ? eventTimes(trace) : []), [trace])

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

  if (error) {
    return <main className="app"><p className="error">{error}</p></main>
  }
  if (!trace) {
    return <main className="app"><p>Loading trace…</p></main>
  }

  const snapshot = snapshotAt(trace, time)
  const recent = snapshot.past.slice(-12).reverse()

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

  return (
    <main className="app">
      <header>
        <h1>Drest visualizer</h1>
        <p>
          Trace with {trace.header.nodes.length} nodes, {trace.events.length} events
          {trace.header.seed === null ? ', hand-written' : `, seed ${trace.header.seed}`}.
        </p>
      </header>

      <div className="layout">
        <ClusterView snapshot={snapshot} />

        <aside className="log" aria-label="Recent events">
          <h2>Events</h2>
          <ol>
            {recent.map((event, index) => (
              <li key={snapshot.past.length - index}>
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
        <input
          type="range"
          min={0}
          max={end}
          step={1}
          value={time}
          onChange={(event) => {
            setPlaying(false)
            setTime(Number(event.target.value))
          }}
          aria-label="Simulated time"
        />
        <span className="clock">{Math.round(time)} / {end} ms</span>
        <select value={speed} onChange={(event) => setSpeed(Number(event.target.value))} aria-label="Speed">
          {SPEEDS.map((value) => (
            <option key={value} value={value}>{value}×</option>
          ))}
        </select>
      </div>

      <footer>
        <span className="legend follower">follower</span>
        <span className="legend candidate">candidate</span>
        <span className="legend leader">leader</span>
        <span className="legend down">crashed</span>
        <span className="legend lost">lost message</span>
      </footer>
    </main>
  )
}

export default App
