# ollama-mock-rattle contributor guide

A scenario-driven mock of the Ollama HTTP API in Rattle's Rust dialect (see
`README.md`). Use English for everything in this repository.

## Verification

Before every commit:

1. `scripts/build.sh --image`: the build proves memory safety and runs the
   unit tests (`#[test]` in `src/`).
2. Start the Rust reference (`slawekradzyminski/ollama-mock-rs`) and this image
   with zero delays, then `tests/parity.py <rust> <rattle>`: every case must match.
3. `scripts/container-smoke.sh <url>`: the container contract.

## Rules

- Responses are a contract (awesome-localstack's llm-service and backend, the
  frontend, the e2e suites, the AI Testers API course). Field order matters:
  build objects with `wire::object`, never with the sorted `json::Value`.
- The dialect aborts on overflow and bad indices. Handlers read client input,
  so index with `get`, slice only after checking lengths, and add a parity or
  unit case for every input shape you handle.
- Never get a build to pass with `proved = False` or `--unproved`.
