// Types and parser for the Drest trace format, versions 2 to 4
// (docs/trace-format.md). Version 3 only adds the snapshot events and
// version 4 those about the members, so older traces read the same.

export const SUPPORTED_VERSION = 4
/** Older versions this visualizer still reads. */
const OLDER_VERSIONS = [2, 3]

export type NodeId = number
export type Role = 'follower' | 'candidate' | 'leader'

export interface TraceHeader {
  format: 'drest-trace'
  version: number
  nodes: NodeId[]
  seed: number | null
  /** The replication protocol, such as `"raft"` or `"naive"`. */
  protocol: string
}

interface BaseEvent {
  t: number
  node: NodeId
}

/** Events that belong to the whole cluster carry no node. */
interface ClusterEvent {
  t: number
  node?: undefined
}

export type TraceEvent =
  | (BaseEvent & { kind: 'node_started' | 'node_restarted' })
  | (BaseEvent & { kind: 'node_crashed'; power_loss?: boolean })
  | (BaseEvent & { kind: 'message_sent'; id: number; to: NodeId; type: string })
  | (BaseEvent & { kind: 'message_delivered' | 'message_dropped'; id: number })
  | (BaseEvent & { kind: 'role_changed'; role: Role; term: number })
  | (BaseEvent & {
      kind: 'client_request'
      id: number
      client: number
      seq: number
      op: 'put' | 'get' | 'delete'
      key: string
      value?: string
    })
  | (BaseEvent & {
      kind: 'client_response'
      id: number
      ok: boolean
      value?: string | null
      /** The leader `node` names when it answers that it is not the leader. */
      leader?: NodeId
    })
  | (BaseEvent & { kind: 'entry_applied'; index: number; term: number })
  | (BaseEvent & { kind: 'snapshot_taken'; index: number; term: number })
  | (BaseEvent & { kind: 'snapshot_installed'; index: number; term: number })
  | (BaseEvent & { kind: 'configuration_changed'; index: number; voters: NodeId[]; learners: NodeId[] })
  | (BaseEvent & { kind: 'node_removed' })
  | (ClusterEvent & { kind: 'network_partitioned'; groups: NodeId[][] })
  | (ClusterEvent & { kind: 'network_healed' })
  | (ClusterEvent & { kind: 'violation'; description: string })

export interface Trace {
  header: TraceHeader
  events: TraceEvent[]
}

export class TraceError extends Error {}

export function parseTrace(text: string): Trace {
  const lines = text.split('\n').filter((line) => line.trim() !== '')
  if (lines.length === 0) {
    throw new TraceError('The trace is empty.')
  }

  const header = parseLine(lines[0], 1) as TraceHeader
  if (header.format !== 'drest-trace') {
    throw new TraceError('Line 1 is not a drest-trace header.')
  }
  if (header.version !== SUPPORTED_VERSION && !OLDER_VERSIONS.includes(header.version)) {
    throw new TraceError(
      `Unsupported trace version ${header.version}; this visualizer reads versions ${[...OLDER_VERSIONS, SUPPORTED_VERSION].join(", ")}.`,
    )
  }

  const events = lines.slice(1).map((line, index) => parseLine(line, index + 2) as TraceEvent)
  for (let i = 1; i < events.length; i++) {
    if (events[i].t < events[i - 1].t) {
      throw new TraceError(`Line ${i + 2}: time goes backwards.`)
    }
  }

  return { header, events }
}

function parseLine(line: string, lineNumber: number): unknown {
  try {
    return JSON.parse(line)
  } catch {
    throw new TraceError(`Line ${lineNumber} is not valid JSON.`)
  }
}
