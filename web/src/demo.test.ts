/// <reference types="node" />

// The milestone 5a demo, checked on the run the page shows first: Raft,
// seed 42, ten simulated seconds. Nodes take snapshots, a restarted node
// catches up from the leader's snapshot, and reads are answered without
// new log entries.

import { readFileSync } from 'node:fs'
import { beforeAll, describe, expect, it } from 'vitest'
import { describe as describeEvent, snapshotAt } from './replay'
import { parseTrace, type Trace } from './trace'
import { initSync, simulate } from './wasm/drest_wasm.js'

let demo: Trace

beforeAll(() => {
  initSync({ module: readFileSync(new URL('./wasm/drest_wasm_bg.wasm', import.meta.url)) })
  demo = parseTrace(simulate(42, 3, 10_000, 'raft'))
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
