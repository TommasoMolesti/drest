# Drest visualizer

Web visualizer for Drest simulation traces ([ADR 5](../docs/adr/0005-ship-the-visualizer-from-day-one.md), [ADR 10](../docs/adr/0010-build-the-visualizer-with-react-vite-and-typescript.md)). It replays a trace written in the [trace format](../docs/trace-format.md): nodes coloured by role, messages moving between them, and a timeline to play, pause and step through the run.

```bash
npm ci
npm run dev     # development server
npm run lint
npm run build   # static site in dist/
```

The sample trace is in `public/traces/election.jsonl`.
