# Milestone 1: Single node, in memory

**Status:** done on 2026-12-14.

## Goal

A single Drest node that stores keys and values in memory and answers `put`, `get` and `delete`, plus a small command-line client to try it.

The point of this milestone is not the map itself, which is trivial, but the **shapes** every later milestone reuses: the commands Raft will replicate, the state machine every node applies them to, and the storage interface the LSM-tree will implement in milestone 2.

## Design

```text
client ──Command──▶ StateMachine ──▶ Storage
        ◀─Response─                  (MemStorage now, LSM-tree in milestone 2)
```

### Data

- **Keys and values are byte strings** (`Vec<u8>`), not text, like etcd and Redis. The command-line client shows them as UTF-8 text when they are valid UTF-8.
- **Limits:** a key is 1 to 1024 bytes; a value is 0 to 1 MiB. Anything outside is rejected with an error and changes nothing. Fixed now so that the on-disk format of milestone 2 and the messages of milestone 4 can rely on them.

### Commands and responses (`drest-core`)

```text
Command::Put { key, value }   → Response::Ok
Command::Get { key }          → Response::Value(Some(value)) or Response::Value(None)
Command::Delete { key }       → Response::Deleted(true) if the key existed, Deleted(false) otherwise
invalid key or value          → Error::KeyTooLong, Error::EmptyKey or Error::ValueTooLarge
```

- `Get` is a command like the others, so that later it can go through Raft for linearizable reads (milestone 5).
- Commands and responses are plain data that can be serialized, because from milestone 4 they travel in Raft messages and appear in traces.

### State machine (`drest-core`)

- `StateMachine` applies one command at a time to a storage and returns the response.
- It is deterministic: the same sequence of commands always produces the same responses and the same final state. This is what Raft relies on: every node applies the same log and ends up with the same data.

### Storage (`drest-storage`)

- A `Storage` trait with `get`, `put` and `delete` on byte strings.
- `MemStorage`: the in-memory implementation, backed by a `BTreeMap` so that iteration order is always the same (determinism rules in `AGENTS.md`).
- Milestone 2 adds the LSM-tree as a second implementation of the same trait, and the same tests run against both.

### Command-line client (new crate `drest-cli`, binary `drest`)

An interactive shell, because data lives only as long as the process:

```text
$ drest
drest> put x 1
OK
drest> get x
"1"
drest> delete x
deleted
drest> get x
(nil)
drest> exit
```

- Commands: `put <key> <value>`, `get <key>`, `delete <key>`, `help`, `exit`. Values with spaces are written in double quotes.
- Reads from standard input, so it can also be scripted: `printf 'put x 1\nget x\n' | drest`.

## Oracle

The human owns these; agents may not weaken them.

1. **Model test (property-based, with `proptest`):** generate random sequences of up to 1,000 commands over a small key space, apply them both to the state machine and to a plain `BTreeMap` reference, and require identical responses after every command and identical contents at the end. Thousands of sequences per CI run.
2. **Determinism test:** applying the same random sequence twice to two fresh state machines gives identical responses and state.
3. **Limits:** keys of 0, 1, 1024 and 1025 bytes, values of 0 bytes, 1 MiB and 1 MiB + 1 byte, each with the expected result, and no change to the state on error.
4. **Command-line client:** an integration test runs the `drest` binary with a scripted session on standard input and checks the output line by line.

## Out of scope

Persistence (milestone 2), networking, multiple nodes, the simulator, traces from real runs, range scans and transactions.

## Done when

- [x] The oracle above is implemented and passes in CI.
- [x] `drest` runs the example session above.
- [x] The issue for this milestone is closed by a pull request that went through the review flow (#7 → #8, two review rounds).
