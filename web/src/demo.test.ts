/// <reference types="node" />

// The demos of milestone 5, checked on real runs of ten simulated seconds.
//
// 5a, on the run the page shows first, Raft with seed 42: nodes take snapshots, a restarted node
// catches up from the leader's snapshot, and reads are answered without
// new log entries.
//
// 5b, on seed 17 with nodes that join and leave: the cluster grows from 3
// to 5 voters and shrinks back, a new node catches up before it votes, a
// removed leader hands over, and clients get answers throughout.

import { readFileSync } from 'node:fs'
import { beforeAll, describe, expect, it } from 'vitest'
import { describe as describeEvent, membership, placesOf, snapshotAt, visibleNodes } from './replay'
import { parseTrace, type Trace } from './trace'
import { initSync, simulate } from './wasm/drest_wasm.js'

let demo: Trace
let members: Trace

beforeAll(() => {
  initSync({ module: readFileSync(new URL('./wasm/drest_wasm_bg.wasm', import.meta.url)) })
  demo = parseTrace(simulate(42, 3, 10_000, 'raft'))
  members = parseTrace(simulate(17, 3, 10_000, 'raft', true))
})

describe('milestone 5a demo, Raft seed 42', () => {
  it('is a version 4 trace with every event described', () => {
    expect(demo.header.version).toBe(4)
    expect(demo.events.filter((event) => describeEvent(event) === 'unknown event')).toEqual([])
  })

  it('shows nodes taking snapshots', () => {
    const taken = demo.events.find((event) => event.kind === 'snapshot_taken')
    expect(taken).toBeDefined()
    const node = snapshotAt(demo, taken!.t).nodes.find((n) => n.id === taken!.node)
    expect(node?.snapshot).toBe(100)
  })

  it('shows a restarted node catching up from the leader snapshot', () => {
    // Nodes back up after a restart, and not crashed since.
    const restarted = new Set<number>()
    const install = demo.events.find((event) => {
      if (event.kind === 'node_restarted') {
        restarted.add(event.node)
      } else if (event.kind === 'node_crashed') {
        restarted.delete(event.node)
      }
      return event.kind === 'snapshot_installed' && restarted.has(event.node)
    })
    if (install?.kind !== 'snapshot_installed') {
      throw new Error('no restarted node installed a snapshot')
    }
    const node = snapshotAt(demo, install.t).nodes.find((n) => n.id === install.node)
    expect(node).toMatchObject({ up: true, snapshot: install.index, applied: install.index })
  })

  it('answers reads without new log entries, confirmed by read heartbeats', () => {
    // A read through the log is answered only after its entry is applied,
    // so a read with no entry applied anywhere between its request and its
    // answer skipped the log.
    const sentAt = new Map<number, number>()
    let lastApplied = -1
    let withoutLog = 0
    for (const event of demo.events) {
      if (event.kind === 'client_request' && event.op === 'get') {
        sentAt.set(event.id, event.t)
      } else if (event.kind === 'entry_applied') {
        lastApplied = event.t
      } else if (event.kind === 'client_response' && event.ok && sentAt.has(event.id)) {
        if (lastApplied < sentAt.get(event.id)!) {
          withoutLog++
        }
      }
    }
    expect(withoutLog).toBeGreaterThan(0)
    expect(demo.events.some((event) => event.kind === 'message_sent' && event.type === 'ReadHeartbeat')).toBe(
      true,
    )
  })
})

describe('milestone 5b demo, Raft seed 17 with nodes that join and leave', () => {
  /** The number of voters over time, each time it changes. */
  const sizes = () => {
    const found: { t: number; voters: number }[] = []
    for (const event of members.events) {
      if (event.kind === 'configuration_changed' || event.kind === 'role_changed') {
        const voters = snapshotAt(members, event.t).members!.voters.length
        if (found.at(-1)?.voters !== voters) {
          found.push({ t: event.t, voters })
        }
      }
    }
    return found.map(({ voters }) => voters)
  }

  it('grows from 3 to 5 voters and shrinks back to 3', () => {
    const voters = sizes()
    expect(voters[0]).toBe(3)
    expect(voters.slice(voters.indexOf(5))).toContain(3)
    expect(members.events.some((event) => event.kind === 'violation')).toBe(false)
    expect(members.events.filter((event) => describeEvent(event) === 'unknown event')).toEqual([])
  })

  it('shows every new node as a learner that applies entries before it votes', () => {
    const joined = members.events.filter((event) => event.kind === 'node_started' && event.t > 0)
    let voted = 0
    for (const { node, t } of joined) {
      const vote = members.events.find(
        (event) => event.t > t && event.kind === 'configuration_changed' &&
          membership(snapshotAt(members, event.t).members, node!) === 'voter',
      )
      if (vote) {
        voted++
        const before = snapshotAt(members, vote.t - 1)
        expect(membership(before.members, node!), `node ${node}`).toBe('learner')
        expect(before.nodes.find((n) => n.id === node)!.applied, `node ${node}`).toBeGreaterThan(0)
      }
    }
    expect(voted).toBeGreaterThanOrEqual(2)
  })

  it('shows a leader that leaves, and another one after it', () => {
    const left = members.events.find(
      (event) =>
        event.kind === 'node_removed' &&
        members.events.findLast((e) => e.kind === 'role_changed' && e.role === 'leader' && e.t <= event.t)?.node === event.node,
    )
    expect(left).toBeDefined()
    const next = members.events.find((e) => e.t > left!.t && e.kind === 'role_changed' && e.role === 'leader')
    expect(next).toBeDefined()
    expect(next!.node).not.toBe(left!.node)
  })

  it('answers clients in every simulated second', () => {
    for (let second = 0; second < 10; second++) {
      const answers = members.events.filter(
        (event) => event.kind === 'client_response' && event.ok && Math.floor(event.t / 1000) === second,
      )
      expect(answers.length, `second ${second}`).toBeGreaterThan(0)
    }
  })

  it('never draws two nodes in the same place', () => {
    const places = placesOf(members)
    for (let t = 0; t <= 10_000; t += 50) {
      const drawn = visibleNodes(snapshotAt(members, t), places, true).map((node) => places.of.get(node.id))
      expect(drawn).not.toContain(undefined)
      expect(new Set(drawn).size, `at ${t} ms`).toBe(drawn.length)
    }
  })
})
