import type { NodeId } from './trace'
import { membership, separated, visibleNodes, type Membership, type NodeState, type Places, type Snapshot } from './replay'

const SIZE = 480
const CENTER = SIZE / 2
const ORBIT = 160
const NODE_RADIUS = 34
/** Room below the drawing for the labels of the lowest node. */
const LABEL_ROOM = 24

function positions(places: Places): Map<NodeId, { x: number; y: number }> {
  return new Map(
    [...places.of].map(([id, place]) => {
      const angle = -Math.PI / 2 + (2 * Math.PI * place) / places.size
      return [id, { x: CENTER + ORBIT * Math.cos(angle), y: CENTER + ORBIT * Math.sin(angle) }]
    }),
  )
}

interface Props {
  snapshot: Snapshot
  /** Where each node is drawn. */
  layout: Places
  /** Whether the nodes have Raft roles. */
  roles: boolean
  /** Whether nodes join and leave during the run. */
  changing: boolean
}

export function ClusterView({ snapshot, layout, roles, changing }: Props) {
  const places = positions(layout)
  const nodes = visibleNodes(snapshot, layout, changing)
  const running = nodes.filter((node) => !node.removed)

  return (
    <svg className="cluster" viewBox={`0 0 ${SIZE} ${SIZE + LABEL_ROOM}`} role="img" aria-label="Cluster state">
      {running.map((a) =>
        running
          .filter((b) => b.id > a.id)
          .map((b) => {
            const pa = places.get(a.id)!
            const pb = places.get(b.id)!
            const cut = separated(snapshot.partition, a.id, b.id)
            return (
              <line
                key={`${a.id}-${b.id}`}
                className={cut ? 'link cut' : 'link'}
                x1={pa.x}
                y1={pa.y}
                x2={pb.x}
                y2={pb.y}
              />
            )
          }),
      )}

      {snapshot.messages.map((message) => {
        const from = places.get(message.from)
        const to = places.get(message.to)
        if (!from || !to) {
          return null
        }
        const x = from.x + (to.x - from.x) * message.progress
        const y = from.y + (to.y - from.y) * message.progress
        return (
          <circle key={message.id} className={message.doomed ? 'message doomed' : 'message'} cx={x} cy={y} r={6}>
            <title>{`${message.type} #${message.id}`}</title>
          </circle>
        )
      })}

      {nodes.map((node) => {
        const { x, y } = places.get(node.id)!
        const member = membership(snapshot.members, node.id)
        const state = node.removed ? 'removed' : !node.up ? 'down' : roles ? node.role : 'up'
        return (
          <g key={node.id} className={`node ${state} ${member}`}>
            <circle cx={x} cy={y} r={NODE_RADIUS} />
            <text x={x} y={y + 6} className="node-id">
              {node.id}
            </text>
            <text x={x} y={y + NODE_RADIUS + 20} className="node-label">
              {label(node, roles, member)}
            </text>
            {roles && node.up && (
              <text x={x} y={y + NODE_RADIUS + 38} className="node-label applied">
                applied {node.applied}
                {node.snapshot > 0 && ` · snapshot ${node.snapshot}`}
              </text>
            )}
          </g>
        )
      })}
    </svg>
  )
}

function label(node: NodeState, roles: boolean, member: Membership): string {
  if (node.removed) {
    return 'removed'
  }
  if (!node.up) {
    return member === 'learner' ? 'learner, crashed' : 'crashed'
  }
  if (!roles) {
    return 'up'
  }
  // A removed leader still leads until its own removal is committed.
  if (member === 'outside') {
    return node.role === 'leader' ? `leader, leaving · term ${node.term}` : 'not a member'
  }
  return `${member === 'learner' ? 'learner' : node.role} · term ${node.term}`
}
