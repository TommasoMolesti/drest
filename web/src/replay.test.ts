import { describe, expect, it } from 'vitest'
import {
  NOMINAL_TRIP_MS,
  describe as describeEvent,
  endTime,
  eventTimes,
  hasRoles,
  separated,
  snapshotAt,
  violations,
} from './replay'
import { parseTrace, TraceError } from './trace'
import electionTrace from '../public/traces/election.jsonl?raw'
import simulatorTrace from '../../crates/drest-sim/tests/reference/seed-42.jsonl?raw'

const HEADER = '{"format":"drest-trace","version":4,"nodes":[1,2],"seed":null,"protocol":"raft"}'

function trace(...events: object[]) {
  return parseTrace([HEADER, ...events.map((event) => JSON.stringify(event))].join('\n'))
}

describe('parseTrace', () => {
  it('reads the header and the events', () => {
    const parsed = trace({ t: 0, kind: 'node_started', node: 1 })
    expect(parsed.header.nodes).toEqual([1, 2])
    expect(parsed.events).toHaveLength(1)
  })

  it('rejects an empty trace', () => {
    expect(() => parseTrace('')).toThrow(TraceError)
  })

  it('rejects a file that is not a drest trace', () => {
    expect(() => parseTrace('{"format":"other","version":0}')).toThrow(TraceError)
  })

  it('still reads versions 2 and 3, which version 4 only extends', () => {
    for (const version of [2, 3]) {
      const old = parseTrace(
        `{"format":"drest-trace","version":${version},"nodes":[1],"seed":null,"protocol":"raft"}`,
      )
      expect(old.header.version).toBe(version)
    }
    expect(() => parseTrace('{"format":"drest-trace","version":5,"nodes":[],"seed":null}')).toThrow(
      /Unsupported trace version 5/,
    )
  })

  it('rejects an unknown version', () => {
    expect(() => parseTrace('{"format":"drest-trace","version":0,"nodes":[],"seed":null}')).toThrow(
      /Unsupported trace version 0/,
    )
  })

  it('rejects invalid JSON with its line number', () => {
    expect(() => parseTrace(`${HEADER}\n{not json`)).toThrow(/Line 2/)
  })

  it('rejects time going backwards', () => {
    expect(() =>
      trace({ t: 10, kind: 'node_started', node: 1 }, { t: 5, kind: 'node_started', node: 2 }),
    ).toThrow(/time goes backwards/)
  })
})

describe('snapshotAt', () => {
  it('starts with every node down, as a follower in term 0', () => {
    const snapshot = snapshotAt(trace(), 0)
    expect(snapshot.nodes).toEqual([
      { id: 1, up: false, role: 'follower', term: 0, applied: 0, snapshot: 0 },
      { id: 2, up: false, role: 'follower', term: 0, applied: 0, snapshot: 0 },
    ])
  })

  it('places a delivered message along its trip', () => {
    const parsed = trace(
      { t: 0, kind: 'message_sent', node: 1, id: 1, to: 2, type: 'RequestVote' },
      { t: 10, kind: 'message_delivered', node: 2, id: 1 },
    )
    expect(snapshotAt(parsed, 5).messages).toEqual([
      { id: 1, from: 1, to: 2, type: 'RequestVote', progress: 0.5, doomed: false },
    ])
    expect(snapshotAt(parsed, 10).messages).toEqual([])
  })

  it('marks a message the network will lose', () => {
    const parsed = trace(
      { t: 0, kind: 'message_sent', node: 1, id: 1, to: 2, type: 'AppendEntries' },
      { t: 10, kind: 'message_dropped', node: 2, id: 1 },
    )
    expect(snapshotAt(parsed, 5).messages[0].doomed).toBe(true)
  })

  it('keeps showing a message that never arrives, short of its recipient', () => {
    const parsed = trace({ t: 0, kind: 'message_sent', node: 1, id: 1, to: 2, type: 'RequestVote' })
    expect(snapshotAt(parsed, NOMINAL_TRIP_MS / 2).messages[0].progress).toBe(0.5)
    expect(snapshotAt(parsed, NOMINAL_TRIP_MS * 10).messages[0].progress).toBe(0.9)
  })

  it('restarts a crashed leader as a follower that keeps its term and applies its log again', () => {
    const parsed = trace(
      { t: 0, kind: 'node_started', node: 1 },
      { t: 1, kind: 'role_changed', node: 1, role: 'leader', term: 3 },
      { t: 1, kind: 'entry_applied', node: 1, index: 4, term: 3 },
      { t: 2, kind: 'node_crashed', node: 1 },
      { t: 3, kind: 'node_restarted', node: 1 },
      { t: 4, kind: 'entry_applied', node: 1, index: 1, term: 1 },
    )
    expect(snapshotAt(parsed, 2).nodes[0]).toMatchObject({ up: false, role: 'leader', term: 3, applied: 4 })
    expect(snapshotAt(parsed, 3).nodes[0]).toEqual({
      id: 1,
      up: true,
      role: 'follower',
      term: 3,
      applied: 0,
      snapshot: 0,
    })
    expect(snapshotAt(parsed, 4).nodes[0].applied).toBe(1)
  })

  it('keeps a snapshot across a restart, and installs the leader\'s', () => {
    const parsed = trace(
      { t: 0, kind: 'node_started', node: 1 },
      { t: 0, kind: 'node_started', node: 2 },
      { t: 1, kind: 'entry_applied', node: 1, index: 100, term: 1 },
      { t: 1, kind: 'snapshot_taken', node: 1, index: 100, term: 1 },
      { t: 2, kind: 'entry_applied', node: 1, index: 130, term: 1 },
      { t: 3, kind: 'node_crashed', node: 1 },
      { t: 4, kind: 'node_restarted', node: 1 },
      { t: 5, kind: 'snapshot_installed', node: 2, index: 200, term: 2 },
    )
    expect(snapshotAt(parsed, 2).nodes[0]).toMatchObject({ applied: 130, snapshot: 100 })
    // A restarted node starts from its snapshot, not from nothing.
    expect(snapshotAt(parsed, 4).nodes[0]).toMatchObject({ up: true, applied: 100, snapshot: 100 })
    expect(snapshotAt(parsed, 5).nodes[1]).toMatchObject({ applied: 200, snapshot: 200 })
  })

  it('replays cluster events, which have no node, without touching the nodes', () => {
    const parsed = trace(
      { t: 0, kind: 'node_started', node: 1 },
      { t: 1, kind: 'network_partitioned', groups: [[1], [2]] },
      { t: 2, kind: 'network_healed' },
      { t: 3, kind: 'violation', description: 'lost write: get x' },
      { t: 4, kind: 'node_crashed', node: 1, power_loss: true },
    )
    expect(snapshotAt(parsed, 3).nodes[0]).toMatchObject({ up: true })
    expect(snapshotAt(parsed, 4).nodes[0]).toMatchObject({ up: false })
    expect(parsed.events.map(describeEvent)).toEqual([
      'node 1 started',
      'network split: {1} | {2}',
      'network healed',
      'violation: lost write: get x',
      'node 1 lost power',
    ])
  })

  it('describes client sessions, leader hints and applied entries', () => {
    const parsed = trace(
      { t: 1, kind: 'client_request', node: 1, id: 4, client: 2, seq: 7, op: 'put', key: 'x', value: '1' },
      { t: 2, kind: 'client_response', node: 1, id: 4, ok: false, leader: 3 },
      { t: 3, kind: 'client_response', node: 2, id: 5, ok: false },
      { t: 4, kind: 'client_response', node: 3, id: 6, ok: true, value: '1' },
      { t: 5, kind: 'entry_applied', node: 3, index: 9, term: 2 },
      { t: 6, kind: 'snapshot_taken', node: 3, index: 100, term: 2 },
      { t: 7, kind: 'snapshot_installed', node: 1, index: 100, term: 2 },
    )
    expect(parsed.events.map(describeEvent)).toEqual([
      'client 2 → 1: put x = 1',
      '1 → client: not leader, try 3',
      '2 → client: error',
      '3 → client: ok 1',
      'node 3 applied entry 9 (term 2)',
      'node 3 took a snapshot up to entry 100 (term 2)',
      "node 1 installed the leader's snapshot up to entry 100 (term 2)",
    ])
  })

  it('knows which nodes the network separates, until it heals', () => {
    const parsed = trace(
      { t: 1, kind: 'network_partitioned', groups: [[1], [2]] },
      { t: 5, kind: 'network_healed' },
    )
    expect(snapshotAt(parsed, 0).partition).toBeNull()
    const split = snapshotAt(parsed, 1).partition
    expect(separated(split, 1, 2)).toBe(true)
    expect(separated(split, 1, 1)).toBe(false)
    expect(snapshotAt(parsed, 5).partition).toBeNull()
    expect(separated(null, 1, 2)).toBe(false)
  })

  it('lists violations and tells traces with Raft roles apart', () => {
    const parsed = trace(
      { t: 3, kind: 'violation', description: 'lost write: a' },
      { t: 9, kind: 'violation', description: 'lost write: b' },
    )
    expect(violations(parsed)).toEqual([
      { t: 3, description: 'lost write: a' },
      { t: 9, description: 'lost write: b' },
    ])
    expect(hasRoles(parsed)).toBe(false)
    expect(hasRoles(trace({ t: 0, kind: 'role_changed', node: 1, role: 'leader', term: 1 }))).toBe(true)
  })

  it('lists only the events up to the given time', () => {
    const parsed = trace({ t: 0, kind: 'node_started', node: 1 }, { t: 7, kind: 'node_started', node: 2 })
    expect(snapshotAt(parsed, 6).past).toHaveLength(1)
    expect(eventTimes(parsed)).toEqual([0, 7])
    expect(endTime(parsed)).toBe(7)
  })
})

describe('membership events', () => {
  it('describes them, and shows a removed node as down', () => {
    const parsed = trace(
      { t: 0, kind: 'node_started', node: 1 },
      { t: 1, kind: 'configuration_changed', node: 1, index: 0, voters: [1, 2, 3], learners: [] },
      { t: 2, kind: 'configuration_changed', node: 1, index: 5, voters: [1, 2, 3], learners: [4] },
      { t: 3, kind: 'configuration_changed', node: 1, index: 0, voters: [], learners: [] },
      { t: 4, kind: 'node_removed', node: 1 },
    )
    expect(parsed.events.slice(1).map(describeEvent)).toEqual([
      'node 1 uses voters 1, 2, 3',
      'node 1 uses voters 1, 2, 3, learners 4',
      'node 1 does not know the members',
      'node 1 left the cluster and stopped',
    ])
    expect(snapshotAt(parsed, 2).nodes[0].up).toBe(true)
    expect(snapshotAt(parsed, 4).nodes[0].up).toBe(false)
  })
})

describe('sample election trace', () => {
  const parsed = parseTrace(electionTrace)

  it('ends with node 3 as the only leader, in term 2', () => {
    const nodes = snapshotAt(parsed, endTime(parsed)).nodes
    expect(nodes.filter((node) => node.role === 'leader').map((node) => node.id)).toEqual([3])
    expect(nodes.every((node) => node.up && node.term === 2)).toBe(true)
  })

  it('never has two leaders in the same term', () => {
    for (const time of eventTimes(parsed)) {
      const leaders = snapshotAt(parsed, time).nodes.filter((node) => node.up && node.role === 'leader')
      const terms = leaders.map((node) => node.term)
      expect(new Set(terms).size).toBe(terms.length)
    }
  })
})

describe('reference trace of the simulator, seed 42', () => {
  const parsed = parseTrace(simulatorTrace)

  it('is read, every event described', () => {
    expect(parsed.header).toEqual({
      format: 'drest-trace',
      version: 4,
      nodes: [1, 2, 3],
      seed: 42,
      protocol: 'naive',
    })
    expect(parsed.events.every((event) => describeEvent(event) !== 'unknown event')).toBe(true)
  })

  it('shows a crashed node as down', () => {
    const crash = parsed.events.find((event) => event.kind === 'node_crashed')
    expect(crash).toBeDefined()
    const node = snapshotAt(parsed, crash!.t).nodes.find((n) => n.id === crash!.node)
    expect(node?.up).toBe(false)
  })
})
