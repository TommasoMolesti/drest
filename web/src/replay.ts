// Computes what the cluster looks like at a given simulated time.

import type { NodeId, Role, Trace, TraceEvent } from './trace'

/** Trip time assumed for messages that never arrive or get lost in the trace. */
export const NOMINAL_TRIP_MS = 12
const MAX_UNFINISHED_PROGRESS = 0.9

/** Whether a node votes, only receives the log, or is not in the cluster. */
export type Membership = 'voter' | 'learner' | 'outside'

export interface Members {
  voters: NodeId[]
  learners: NodeId[]
}

export interface NodeState {
  id: NodeId
  up: boolean
  role: Role
  term: number
  /** Index of the last log entry the node applied, 0 before the first. */
  applied: number
  /** Index of the last entry its snapshot covers, 0 without a snapshot. */
  snapshot: number
  /** False until the node first starts, which may be when it joins. */
  started: boolean
  /** True once the simulator stopped it because it left the cluster. */
  removed: boolean
  /** The members the node knows: null until the trace names them. */
  members: Members | null
}

export interface InFlightMessage {
  id: number
  from: NodeId
  to: NodeId
  type: string
  /** Share of the trip already travelled, from 0 to 1. */
  progress: number
  /** True when the network will lose this message. */
  doomed: boolean
}

export interface Snapshot {
  nodes: NodeState[]
  messages: InFlightMessage[]
  /** The two sides of the network while it is split, otherwise null. */
  partition: NodeId[][] | null
  /**
   * The members as the latest leader knows them, even if it crashed since;
   * before the first leader, those the cluster starts with. Null when the
   * trace does not name them.
   */
  members: Members | null
  /** The leader of the highest term so far, even if it crashed since. */
  leader: NodeId | null
  /** Events that happened up to and including the current time. */
  past: TraceEvent[]
}

interface MessageLife {
  id: number
  from: NodeId
  to: NodeId
  type: string
  sentAt: number
  endedAt: number | null
  dropped: boolean
}

export function endTime(trace: Trace): number {
  return trace.events.length === 0 ? 0 : trace.events[trace.events.length - 1].t
}

/** Times at which at least one event happens, in increasing order. */
export function eventTimes(trace: Trace): number[] {
  return [...new Set(trace.events.map((event) => event.t))]
}

export function snapshotAt(trace: Trace, time: number): Snapshot {
  const nodes = new Map<NodeId, NodeState>(
    trace.header.nodes.map((id) => [id, { id, up: false, role: 'follower', term: 0, applied: 0, snapshot: 0, started: false, removed: false, members: null }]),
  )
  const lives = new Map<number, MessageLife>()
  const past: TraceEvent[] = []
  let partition: NodeId[][] | null = null
  let leader: NodeState | undefined
  let leaderTerm = 0
  let initial: Members | null = null

  for (const event of trace.events) {
    if (event.t <= time) {
      past.push(event)
      applyToNode(nodes, event)
      if (event.kind === 'network_partitioned') {
        partition = event.groups
      } else if (event.kind === 'network_healed') {
        partition = null
      } else if (event.kind === 'role_changed' && event.role === 'leader') {
        const elected = nodes.get(event.node)
        if (elected && event.term > leaderTerm) {
          leader = elected
          leaderTerm = event.term
        }
      } else if (event.kind === 'configuration_changed' && event.voters.length > 0) {
        initial ??= { voters: event.voters, learners: event.learners }
      }
    }
    trackMessage(lives, event)
  }

  const messages: InFlightMessage[] = []
  for (const life of lives.values()) {
    if (life.sentAt > time || (life.endedAt !== null && life.endedAt <= time)) {
      continue
    }
    // A message with no outcome was still in flight when the trace ended:
    // it moves at a nominal speed and stops just short of its recipient.
    const progress =
      life.endedAt === null
        ? Math.min((time - life.sentAt) / NOMINAL_TRIP_MS, MAX_UNFINISHED_PROGRESS)
        : (time - life.sentAt) / Math.max(life.endedAt - life.sentAt, 1)
    messages.push({
      id: life.id,
      from: life.from,
      to: life.to,
      type: life.type,
      progress,
      doomed: life.dropped,
    })
  }

  return { nodes: [...nodes.values()], messages, partition, members: leader?.members ?? initial, leader: leader?.id ?? null, past }
}

/** What `node` is in the cluster with these members. */
export function membership(members: Members | null, node: NodeId): Membership {
  if (members === null || members.voters.includes(node)) {
    return 'voter'
  }
  return members.learners.includes(node) ? 'learner' : 'outside'
}

/** The two lines under a node: what it does, and how far it is. */
export function labels(snapshot: Snapshot, node: NodeState, roles: boolean): string[] {
  if (node.removed) {
    return ['removed']
  }
  const member = membership(snapshot.members, node.id)
  if (!node.up) {
    return [member === 'learner' ? 'learner, crashed' : 'crashed']
  }
  if (!roles) {
    return ['up']
  }
  if (member === 'outside') {
    // A leader that removes itself leads until that is committed. One of an
    // older term was removed by the others and does not know it.
    const role = node.role !== 'leader' ? node.role : node.id === snapshot.leader ? 'leader, leaving' : 'old leader'
    return [`${role} · term ${node.term}`, 'not a member']
  }
  return [
    `${member === 'learner' ? 'learner' : node.role} · term ${node.term}`,
    `applied ${node.applied}${node.snapshot > 0 ? ` · snapshot ${node.snapshot}` : ''}`,
  ]
}

/** Whether the members of the cluster change during the trace. */
export function changesMembers(trace: Trace): boolean {
  return trace.events.some((event) => event.kind === 'configuration_changed' && event.index > 0)
}

/** Where each node is drawn: its place on a circle of `size` places. */
export interface Places {
  size: number
  of: Map<NodeId, number>
}

/**
 * Gives every node a place it keeps for the whole trace. When members
 * change, a node takes a place when it starts: a new one while fewer were
 * needed than at the busiest moment, then the one free for the longest.
 */
export function placesOf(trace: Trace): Places {
  if (!changesMembers(trace)) {
    return { size: trace.header.nodes.length, of: new Map(trace.header.nodes.map((id, index) => [id, index])) }
  }
  let running = 0
  let size = 0
  for (const event of trace.events) {
    if (event.kind === 'node_started') {
      running++
      size = Math.max(size, running)
    } else if (event.kind === 'node_removed') {
      running--
    }
  }
  const of = new Map<NodeId, number>()
  const free = Array.from({ length: size }, (_, place) => place)
  for (const event of trace.events) {
    if (event.kind === 'node_started') {
      of.set(event.node, free.shift()!)
    } else if (event.kind === 'node_removed') {
      free.push(of.get(event.node)!)
    }
  }
  return { size, of }
}

/**
 * The nodes to draw: those that have a place and have started, if members
 * change. A removed node stays until another one takes its place.
 */
export function visibleNodes(snapshot: Snapshot, places: Places, changing: boolean): NodeState[] {
  if (!changing) {
    return snapshot.nodes
  }
  const present = snapshot.nodes.filter((node) => node.started)
  const taken = new Set(present.filter((node) => !node.removed).map((node) => places.of.get(node.id)))
  const latest = new Map(present.filter((node) => node.removed).map((node) => [places.of.get(node.id), node.id]))
  return present.filter((node) => {
    const place = places.of.get(node.id)
    return !node.removed || (!taken.has(place) && latest.get(place) === node.id)
  })
}

/** The messages to draw: those between two nodes that are drawn. */
export function visibleMessages(snapshot: Snapshot, nodes: NodeState[]): InFlightMessage[] {
  const drawn = new Set(nodes.map((node) => node.id))
  return snapshot.messages.filter((message) => drawn.has(message.from) && drawn.has(message.to))
}

/** Whether `a` and `b` are on different sides of the split network. */
export function separated(partition: NodeId[][] | null, a: NodeId, b: NodeId): boolean {
  if (partition === null) {
    return false
  }
  const side = (id: NodeId) => partition.findIndex((group) => group.includes(id))
  return side(a) !== side(b)
}

/** Whether the trace comes from a protocol with Raft roles. */
export function hasRoles(trace: Trace): boolean {
  return trace.events.some((event) => event.kind === 'role_changed')
}

/** The violations the checker reported, in order. */
export function violations(trace: Trace): { t: number; description: string }[] {
  return trace.events.flatMap((event) =>
    event.kind === 'violation' ? [{ t: event.t, description: event.description }] : [],
  )
}

function applyToNode(nodes: Map<NodeId, NodeState>, event: TraceEvent) {
  if (event.node === undefined) {
    return
  }
  const node = nodes.get(event.node)
  if (!node) {
    return
  }
  switch (event.kind) {
    case 'node_started':
      node.up = true
      node.started = true
      break
    case 'node_restarted':
      // Only the term, the log and the snapshot survive a crash: every
      // node restarts as a follower, starts from its snapshot and applies
      // its committed entries after it again.
      node.up = true
      node.role = 'follower'
      node.applied = node.snapshot
      break
    case 'node_crashed':
      node.up = false
      break
    case 'node_removed':
      node.up = false
      node.removed = true
      break
    case 'configuration_changed':
      node.members = { voters: event.voters, learners: event.learners }
      break
    case 'role_changed':
      node.role = event.role
      node.term = event.term
      break
    case 'entry_applied':
      node.applied = event.index
      break
    case 'snapshot_taken':
      node.snapshot = event.index
      break
    case 'snapshot_installed':
      // The leader's snapshot replaces the node's state machine.
      node.snapshot = event.index
      node.applied = event.index
      break
    default:
      break
  }
}

function trackMessage(lives: Map<number, MessageLife>, event: TraceEvent) {
  if (event.kind === 'message_sent') {
    lives.set(event.id, {
      id: event.id,
      from: event.node,
      to: event.to,
      type: event.type,
      sentAt: event.t,
      endedAt: null,
      dropped: false,
    })
  } else if (event.kind === 'message_delivered' || event.kind === 'message_dropped') {
    const life = lives.get(event.id)
    if (life) {
      life.endedAt = event.t
      life.dropped = event.kind === 'message_dropped'
    }
  }
}

export function describe(event: TraceEvent): string {
  switch (event.kind) {
    case 'node_started':
      return `node ${event.node} started`
    case 'node_crashed':
      return `node ${event.node} ${event.power_loss ? 'lost power' : 'crashed'}`
    case 'node_restarted':
      return `node ${event.node} restarted`
    case 'message_sent':
      return `${event.node} → ${event.to}: ${event.type} #${event.id}`
    case 'message_delivered':
      return `#${event.id} delivered to ${event.node}`
    case 'message_dropped':
      return `#${event.id} to ${event.node} lost`
    case 'role_changed':
      return `node ${event.node} is ${event.role} in term ${event.term}`
    case 'client_request':
      return `client ${event.client} → ${event.node}: ${event.op} ${event.key}${event.value === undefined ? '' : ` = ${event.value}`}`
    case 'client_response':
      if (event.leader !== undefined) {
        return `${event.node} → client: not leader, try ${event.leader}`
      }
      return `${event.node} → client: ${event.ok ? 'ok' : 'error'}${event.value == null ? '' : ` ${event.value}`}`
    case 'entry_applied':
      return `node ${event.node} applied entry ${event.index} (term ${event.term})`
    case 'snapshot_taken':
      return `node ${event.node} took a snapshot up to entry ${event.index} (term ${event.term})`
    case 'snapshot_installed':
      return `node ${event.node} installed the leader's snapshot up to entry ${event.index} (term ${event.term})`
    case 'configuration_changed': {
      if (event.voters.length === 0) {
        return `node ${event.node} does not know the members`
      }
      const learners = event.learners.length === 0 ? '' : `, learners ${event.learners.join(', ')}`
      return `node ${event.node} uses voters ${event.voters.join(', ')}${learners}`
    }
    case 'node_removed':
      return `node ${event.node} left the cluster and stopped`
    case 'network_partitioned':
      return `network split: ${event.groups.map((group) => `{${group.join(', ')}}`).join(' | ')}`
    case 'network_healed':
      return 'network healed'
    case 'violation':
      return `violation: ${event.description}`
    default:
      return 'unknown event'
  }
}
