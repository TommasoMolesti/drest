import type { NodeId } from './trace'
import { separated, type Snapshot } from './replay'

const SIZE = 480
const CENTER = SIZE / 2
const ORBIT = 160
const NODE_RADIUS = 34
/** Room below the drawing for the labels of the lowest node. */
const LABEL_ROOM = 24

function positions(ids: NodeId[]): Map<NodeId, { x: number; y: number }> {
  return new Map(
    ids.map((id, index) => {
      const angle = -Math.PI / 2 + (2 * Math.PI * index) / ids.length
      return [id, { x: CENTER + ORBIT * Math.cos(angle), y: CENTER + ORBIT * Math.sin(angle) }]
    }),
  )
}

export function ClusterView({ snapshot, roles }: { snapshot: Snapshot; roles: boolean }) {
  const places = positions(snapshot.nodes.map((node) => node.id))

  return (
    <svg className="cluster" viewBox={`0 0 ${SIZE} ${SIZE + LABEL_ROOM}`} role="img" aria-label="Cluster state">
      {snapshot.nodes.map((a) =>
        snapshot.nodes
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

      {snapshot.nodes.map((node) => {
        const { x, y } = places.get(node.id)!
        const state = !node.up ? 'down' : roles ? node.role : 'up'
        return (
          <g key={node.id} className={`node ${state}`}>
            <circle cx={x} cy={y} r={NODE_RADIUS} />
            <text x={x} y={y + 6} className="node-id">
              {node.id}
            </text>
            <text x={x} y={y + NODE_RADIUS + 20} className="node-label">
              {!node.up ? 'crashed' : roles ? `${node.role} · term ${node.term}` : 'up'}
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
