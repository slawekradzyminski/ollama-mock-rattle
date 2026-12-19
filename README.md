# ollama-mock-rattle

A scenario-driven mock of the Ollama HTTP API, written in
[Rattle](https://github.com/anthropics/rattle), Anthropic's Rust-like language
whose builds prove programs down to the x86 machine code. It answers known
prompts from JSON scenario files with realistic streamed tokens, so tests and
demos get deterministic LLM replies without a model.

It is a drop-in replacement for
[ollama-mock-rs](https://github.com/slawekradzyminski/ollama-mock-rs): same
endpoints, same configuration, same responses byte for byte (field order
included), checked by `tests/parity.py` against the Rust image.

> Rattle is a research preview: its authors say it is not maintained, not
> security audited and not meant for production. This mock holds no secrets
> and no state, and the Rust image stays available as the rollback.

## What the build proves

The crate is written in Rattle's Rust dialect (`.rs` files). Every build of
`//:ollama_mock_rattle` checks Rattle's memory-safety proofs for the whole
program, including the hand-written HTTP server and JSON parser, against
Rattle's memory-safety contracts (no out-of-bounds access or use after free).
In the dialect, overflow,
a bad index and the like abort the process instead of being undefined
behaviour; Docker's restart policy brings the server back.

Functional correctness (that responses match Ollama's shape) is not proved;
the parity suite and the unit tests check it.

## Endpoints

| Method and path | What it does |
| --- | --- |
| `GET /api/version` | Version, default model and server time |
| `POST /api/generate` | Generate scenarios; NDJSON stream by default, one object with `"stream": false` |
| `POST /api/chat` | Dialog scenarios; requests with `tools` switch to the tool-calling flow |
| `POST /api/chat/tools` | Tool-calling conversations in stages (call a tool, read its result, answer) |
| `GET /api/chat/tools/definitions` | The tool definitions the scenarios call |

An unknown prompt is answered with the list of supported prompts. An unknown
model gets 404. Errors use Ollama's `{"error": "..."}` body; malformed JSON
gets 400, a wrong content type 415, a body over 2 MiB 413.

## Configuration

| Variable | Default |
| --- | --- |
| `PORT` | `11434` |
| `OLLAMA_MOCK_VERSION` | the crate version |
| `OLLAMA_MOCK_MODEL` | `qwen3.5:2b` |
| `OLLAMA_MOCK_MODELS` | extra accepted models, comma-separated |
| `OLLAMA_MOCK_TOKEN_DELAY` | `50ms` |
| `OLLAMA_MOCK_TOOL_DELAY` | `1s` |
| `OLLAMA_MOCK_SCENARIOS_DIR` | `scenarios` |
| `RUST_LOG` | `info` (`debug` logs every streamed line) |

## Platform

Rattle only targets x86-64 Linux, so the image is `linux/amd64` only: one
static binary of about 600 KB on `scratch`. On Apple Silicon, Docker Desktop
runs it emulated by Rosetta.

A Rattle executable touches all of its table space (the tables that generic
code builds) at start. The default is 256 MiB, so `BUILD.bazel` sets
`table_space` to 4 MiB, which keeps the mock at about 10 MiB idle and about
40 MiB with 200 streams at once. A program that fills its table space aborts;
if a change ever does that, raise the value and measure again.

## Development

The Rattle toolchain has no releases: it is bootstrapped from source, which
takes hours and 32 GiB of memory (`toolchain/README.md`). With the
`rattle-dev` container running:

```bash
scripts/build.sh --image           # prove, test, link, package
docker run --rm -p 11437:11434 -e OLLAMA_MOCK_TOKEN_DELAY=0 -e OLLAMA_MOCK_TOOL_DELAY=0 ollama-mock-rattle:local
tests/parity.py http://127.0.0.1:11436 http://127.0.0.1:11437   # against ollama-mock-rs
scripts/container-smoke.sh http://127.0.0.1:11437
```
