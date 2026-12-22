/// <reference types="node" />

// Oracle 1 of milestone 3 and oracle 6 of milestone 4, WebAssembly part:
// the simulator compiled to WebAssembly reproduces the reference traces of
// the native build, byte for byte. Owned by the maintainer (ADR 2); do not
// weaken it.

import { readFileSync } from 'node:fs'
import { beforeAll, describe, expect, it } from 'vitest'
import referenceTrace from '../../crates/drest-sim/tests/reference/seed-42.jsonl?raw'
import raftReferenceTrace from '../../crates/drest-sim/tests/reference/raft-seed-42.jsonl?raw'
import { findBug, initSync, maxSeed, simulate } from './wasm/drest_wasm.js'
import { parseTrace } from './trace'

beforeAll(() => {
  initSync({ module: readFileSync(new URL('./wasm/drest_wasm_bg.wasm', import.meta.url)) })
})

describe('simulator in WebAssembly', () => {
  it('reproduces the reference trace for seed 42 exactly', () => {
    // The reference run: default settings, one simulated second.
    expect(simulate(42, 3, 1000, 'naive')).toBe(referenceTrace)
  })

  it('reproduces the Raft reference trace for seed 42 exactly', () => {
    expect(simulate(42, 3, 1000, 'raft')).toBe(raftReferenceTrace)
  })

  it('gives the same trace twice', () => {
    for (const protocol of ['raft', 'naive']) {
      expect(simulate(7, 3, 2000, protocol)).toBe(simulate(7, 3, 2000, protocol))
    }
  })

  it('finds the first seed with a lost write, and its trace shows the violation', () => {
    const hasViolation = (seed: number) =>
      parseTrace(simulate(seed, 3, 10_000, 'naive')).events.some((event) => event.kind === 'violation')
    for (const start of [0, 1, 2, 500]) {
      const seed = findBug(start, 100, 'naive')
      expect(seed).toBeTypeOf('number')
      expect(hasViolation(seed!)).toBe(true)
      for (let earlier = start; earlier < seed!; earlier++) {
        expect(hasViolation(earlier), `seed ${earlier} was skipped`).toBe(false)
      }
    }
    expect(findBug(0, 0, 'naive')).toBeUndefined()
  })

  it('finds no violation with Raft in the first seeds', () => {
    expect(findBug(0, 50, 'raft')).toBeUndefined()
  })

  it('adds and removes nodes when asked, with no violation, and only with Raft', () => {
    const changing = simulate(17, 3, 3000, 'raft', true)
    expect(changing).toBe(simulate(17, 3, 3000, 'raft', true))
    expect(changing).not.toBe(simulate(17, 3, 3000, 'raft'))
    expect(simulate(17, 3, 3000, 'raft', false)).toBe(simulate(17, 3, 3000, 'raft'))
    expect(findBug(0, 20, 'raft', true)).toBeUndefined()
    expect(() => simulate(17, 3, 3000, 'naive', true)).toThrow(/only Raft/)
  })

  it('refuses an unknown protocol', () => {
    expect(() => simulate(1, 3, 1000, 'paxos')).toThrow(/unknown protocol/)
    expect(() => findBug(1, 1, 'paxos')).toThrow(/unknown protocol/)
  })

  it('refuses seeds that are not whole numbers in range', () => {
    expect(maxSeed()).toBe(2 ** 53 - 1)
    for (const bad of [-1, 0.5, Number.NaN, 2 ** 53]) {
      expect(() => simulate(bad, 3, 1000, 'raft')).toThrow(/whole number/)
    }
  })
})
