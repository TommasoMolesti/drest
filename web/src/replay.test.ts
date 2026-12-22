import { describe, expect, it } from 'vitest'
import {
  NOMINAL_TRIP_MS,
  changesMembers,
  describe as describeEvent,
  endTime,
  eventTimes,
  hasRoles,
  labels,
  membership,
  placesOf,
  separated,
  snapshotAt,
  violations,
  visibleMessages,
  visibleNodes,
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
    const unseen = { started: false, removed: false, members: null }
    expect(snapshot.nodes).toEqual([
      { id: 1, up: false, role: 'follower', term: 0, applied: 0, snapshot: 0, ...unseen },
      { id: 2, up: false, role: 'follower', term: 0, applied: 0, snapshot: 0, ...unseen },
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
      started: true,
      removed: false,
      members: null,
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

describe('members of the cluster', () => {
  const HEADER_5 = '{"format":"drest-trace","version":4,"nodes":[1,2,3,4,5],"seed":null,"protocol":"raft"}'
  const start = (t: number, node: number) => ({ t, kind: 'node_started', node })
  const uses = (t: number, node: number, index: number, voters: number[], learners: number[] = []) => ({
    t, kind: 'configuration_changed', node, index, voters, learners,
  })
  const leads = (t: number, node: number, term: number) => ({ t, kind: 'role_changed', node, role: 'leader', term })
  const run = (...events: object[]) =>
    parseTrace([HEADER_5, ...events.map((event) => JSON.stringify(event))].join('\n'))

  // Node 4 joins as a learner and gets a vote, node 1 leaves while it
  // leads, node 5 takes its place.
  const changing = run(
    start(0, 1), uses(0, 1, 0, [1, 2, 3]),
    start(0, 2), uses(0, 2, 0, [1, 2, 3]),
    start(0, 3), uses(0, 3, 0, [1, 2, 3]),
    leads(10, 1, 1),
    start(20, 4),
    uses(30, 1, 5, [1, 2, 3], [4]),
    uses(40, 1, 9, [1, 2, 3, 4]),
    uses(41, 2, 9, [1, 2, 3, 4]),
    uses(50, 1, 12, [2, 3, 4]),
    uses(51, 2, 12, [2, 3, 4]),
    { t: 60, kind: 'node_removed', node: 1 },
    leads(70, 2, 2),
    start(80, 5),
  )
  const at = (time: number) => {
    const snapshot = snapshotAt(changing, time)
    return Object.fromEntries(
      visibleNodes(snapshot, placesOf(changing), true).map((node) => [
        node.id,
        node.removed ? 'removed' : membership(snapshot.members, node.id),
      ]),
    )
  }

  it('follow the latest leader: outside, learner, voter, and out again', () => {
    expect(at(5)).toEqual({ 1: 'voter', 2: 'voter', 3: 'voter' })
    expect(at(20)).toEqual({ 1: 'voter', 2: 'voter', 3: 'voter', 4: 'outside' })
    expect(at(30)).toEqual({ 1: 'voter', 2: 'voter', 3: 'voter', 4: 'learner' })
    expect(at(40)).toEqual({ 1: 'voter', 2: 'voter', 3: 'voter', 4: 'voter' })
    expect(at(50)).toEqual({ 1: 'outside', 2: 'voter', 3: 'voter', 4: 'voter' })
  })

  it('show a removed node until another one takes its place', () => {
    expect(at(60)).toEqual({ 1: 'removed', 2: 'voter', 3: 'voter', 4: 'voter' })
    expect(at(80)).toEqual({ 2: 'voter', 3: 'voter', 4: 'voter', 5: 'outside' })
    expect(placesOf(changing)).toEqual({ size: 4, of: new Map([[1, 0], [2, 1], [3, 2], [4, 3], [5, 0]]) })
  })

  it('ignore a leader of an older term, which may have members nobody else uses', () => {
    const split = run(
      uses(0, 1, 0, [1, 2, 3]),
      uses(0, 2, 0, [1, 2, 3]),
      leads(10, 1, 1),
      leads(20, 2, 2),
      uses(30, 1, 7, [1, 2, 3], [4]),
    )
    expect(snapshotAt(split, 30).members).toEqual({ voters: [1, 2, 3], learners: [] })
  })

  it('stay those of the highest term when an older leader is reported later', () => {
    const late = run(
      uses(0, 1, 0, [1, 2, 3]),
      uses(0, 2, 0, [1, 2, 3]),
      leads(10, 2, 2),
      uses(20, 2, 7, [2, 3, 4]),
      leads(30, 1, 1),
    )
    expect(snapshotAt(late, 30)).toMatchObject({ leader: 2, members: { voters: [2, 3, 4] } })
  })

  it('tell a leader that removes itself from an old one removed by the others', () => {
    const line = (trace: ReturnType<typeof run>, time: number, id: number) => {
      const snapshot = snapshotAt(trace, time)
      return labels(snapshot, snapshot.nodes.find((node) => node.id === id)!, true)
    }
    expect(line(changing, 40, 1)).toEqual(['leader · term 1', 'applied 0'])
    expect(line(changing, 50, 1)).toEqual(['leader, leaving · term 1', 'not a member'])
    expect(line(changing, 60, 1)).toEqual(['removed'])
    expect(line(changing, 30, 4)).toEqual(['learner · term 0', 'applied 0'])

    const old = run(
      start(0, 1), uses(0, 1, 0, [1, 2, 3]),
      start(0, 2), uses(0, 2, 0, [1, 2, 3]),
      leads(10, 1, 1),
      leads(20, 2, 2),
      uses(30, 2, 7, [2, 3, 4]),
      { t: 40, kind: 'role_changed', node: 1, role: 'candidate', term: 3 },
    )
    expect(line(old, 20, 1)).toEqual(['leader · term 1', 'applied 0'])
    expect(line(old, 30, 1)).toEqual(['old leader · term 1', 'not a member'])
    expect(line(old, 40, 1)).toEqual(['candidate · term 3', 'not a member'])
  })

  it('hide messages to a removed node whose place was taken', () => {
    const events = [
      start(0, 1), uses(0, 1, 0, [1, 2, 3]), start(0, 2), start(0, 3),
      uses(5, 1, 4, [2, 3, 4]),
      { t: 10, kind: 'node_removed', node: 1 },
      { t: 11, kind: 'message_sent', id: 1, node: 2, to: 1, type: 'RequestVote' },
      { t: 11, kind: 'message_sent', id: 2, node: 2, to: 3, type: 'RequestVote' },
      { t: 12, kind: 'node_started', node: 4 },
    ]
    const parsed = run(...events)
    const drawn = (time: number) => {
      const snapshot = snapshotAt(parsed, time)
      return visibleMessages(snapshot, visibleNodes(snapshot, placesOf(parsed), true)).map((message) => message.id)
    }
    expect(drawn(11)).toEqual([1, 2])
    expect(drawn(12)).toEqual([2])
  })

  it('are not taken from a node that does not know them yet', () => {
    const joining = run(uses(0, 4, 0, []), uses(0, 1, 0, [1, 2, 3]))
    expect(snapshotAt(joining, 0).members).toEqual({ voters: [1, 2, 3], learners: [] })
  })

  it('reuse the place that has been free for the longest', () => {
    const two = run(
      start(0, 1), uses(0, 1, 0, [1, 2, 3]), start(0, 2), start(0, 3),
      uses(5, 1, 4, [1]),
      { t: 10, kind: 'node_removed', node: 3 },
      { t: 20, kind: 'node_removed', node: 2 },
      start(30, 4),
      start(40, 5),
    )
    expect(placesOf(two).of).toEqual(new Map([[1, 0], [2, 1], [3, 2], [4, 2], [5, 1]]))
  })

  it('go back when a change leaves the leader\'s log', () => {
    const undone = run(
      uses(0, 1, 0, [1, 2, 3]),
      leads(10, 1, 1),
      uses(20, 1, 7, [1, 2, 3], [4]),
      uses(30, 1, 0, [1, 2, 3]),
    )
    expect(snapshotAt(undone, 25).members).toEqual({ voters: [1, 2, 3], learners: [4] })
    expect(snapshotAt(undone, 30).members).toEqual({ voters: [1, 2, 3], learners: [] })
  })

  it('leave traces with fixed members as they were', () => {
    const fixed = trace({ t: 0, kind: 'node_started', node: 1 })
    expect(changesMembers(fixed)).toBe(false)
    expect(placesOf(fixed)).toEqual({ size: 2, of: new Map([[1, 0], [2, 1]]) })
    const snapshot = snapshotAt(fixed, 0)
    expect(snapshot.members).toBeNull()
    expect(visibleNodes(snapshot, placesOf(fixed), false)).toHaveLength(2)
    expect(membership(null, 1)).toBe('voter')

    // Since version 4 every Raft run names the members it starts with.
    const raft = run(start(0, 1), uses(0, 1, 0, [1, 2, 3, 4, 5]))
    expect(changesMembers(raft)).toBe(false)
    expect(placesOf(raft).size).toBe(5)
  })
})
