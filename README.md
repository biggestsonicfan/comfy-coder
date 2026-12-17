# comfy-coder

Coder, comfy-bot's coding chatbot, as a module of its own. He is one small
server that runs beside an Ollama on a rented machine. People talk to him on
the comfy-bot site, never here: the site (the host) calls him through a
private tunnel and shows what he says.

- **He runs on the rental.** comfy-bot's Cloud module starts him on the box
  and opens the tunnel. "Use this server" connects him, "Back home"
  disconnects him. With no rental he is off, and the site says so.
- **He holds nothing of the host's.** No login, no files, no way back in. A
  step gets messages and the list of tools; he answers with words and the
  calls he would make. The host runs those it allows (git, the terminal, a
  patch, a person approving) and looks up match times and schedules for him,
  then asks him again with the result.
- **He knows the time.** Each step tells him the time, he can read the clock
  himself (`now`), and each reply ends with a ⏱ line: when it was asked, when
  it was answered, how long that took.
- **He can look in help sets** (`CODER_LIBRARY`, [docs/library.md](docs/library.md)).

He can be wrong, and his page says so: "Coder can make mistakes. Check what
he tells you before you rely on it."

## Run him

```bash
cargo run --release          # beside an Ollama on localhost:11434
curl localhost:8091/health   # {"ok":true,"module":"coder","version":"..."}
```

| Variable | Default | What |
| --- | --- | --- |
| `CODER_LISTEN` | `0.0.0.0:8091` | Where he listens. A rental sets `127.0.0.1:8091`: only the tunnel reaches him. |
| `OLLAMA_URL` | `http://localhost:11434` | The Ollama his steps go to when a step names none. |
| `CODER_ENDPOINT` | empty | Pins the model server, whatever a step names. Ending in `/v1` it is spoken to in OpenAI's dialect. |
| `CODER_LIBRARY` | empty | A folder of help sets. |

He has no password. Do not put his port on the internet.

## The repo

| Path | What |
| --- | --- |
| `src/` | the server: http, chat (Ollama), openai, loose (calls written into the text), clock, library, pages, persona |
| `persona/coder.json` | his character card |
| `pages/` | his own page (`/`) and `/status`, built into the binary |
| `module.json` | what comfy-bot's module interface reads |
| [docs/api.md](docs/api.md) | his API |
| [docs/integration.md](docs/integration.md) | how the host and the Cloud module use him |

Tests: `cargo test` and `cargo clippy --all-targets -- -D warnings`.

A release is a tag `vX.Y.Z` equal to Cargo.toml's version. It carries the
static Linux binary a rental downloads, with its sha256, and the image.
