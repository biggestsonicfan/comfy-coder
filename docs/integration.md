# How comfy-bot uses Coder

Three parts:

1. **The Cloud module** (comfy-cloud) starts him on the rental, next to the
   box's Ollama: it downloads this repo's release binary at a pinned version,
   checks its sha256, and runs it with `CODER_LISTEN=127.0.0.1:8091`,
   `OLLAMA_URL=http://127.0.0.1:11434` and `CODER_LIBRARY=/data/coder-library`.
   `POST /open` forwards a port to him as `coder`, like the engines'.
2. **The host** (comfy-bot) keeps that address while the rental is in use and
   forgets it on "Back home". He is on when a rental is in use and his
   `/health` answers; the Chat light is green then, red otherwise. A message
   to him while he is off is refused with the reason and never stored.
3. **He** answers steps. He has no address of the host's.

## What stays on the host

- The talk: `/coder` and `@coder` in the chats.
- His hands: git, the terminal, patches, and a person approving them.
- The lookups: match times, schedules, draws and players come from OmniView.
  The host adds OmniView's tools to a step that asks about a tournament, runs
  the calls he makes with them and sends the answers in the next step.
- The study (documents an admin gave him) is put into the messages by the host.

## A step from the host

`POST {coder}/v1/step` with no `endpoint` (he uses the box's Ollama) and the
model the rental chose for him (`coder_model`).

## A new version

Tag a release here, then put its version and sha256 in the Cloud module.
