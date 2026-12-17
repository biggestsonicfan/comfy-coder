# Coder's API

Plain HTTP on port 8091, no sign-in: only the host calls it, through a tunnel.

## `GET /health`

`{"ok": true, "module": "coder", "version": "0.1.0"}`. It says he is up, not
that his model is.

## `POST /v1/step`

One round with the model. Nothing is kept between steps but the last 20 for
`/status`: the caller sends the whole talk each time.

| Field | | |
| --- | --- | --- |
| `model` | required | the model's name on his Ollama |
| `messages` | required | Ollama's messages: `role`, `content`, `tool_calls` |
| `tools` | `[]` | tools the model may call, in Ollama's shape |
| `num_ctx` | `8192` | the context |
| `think` | `false` | let a reasoning model think |
| `last` | none | a system line kept last, after the clock's |
| `endpoint` | none | another model server for this step; empty is his own |

Answer:

```json
{"text": "…\n\n⏱ Asked … answered …",
 "calls": [{"function": {"name": "git", "arguments": {"arguments": "status"}}}],
 "ran": [{"name": "now", "result": "…"}]}
```

`calls` are the caller's to run or refuse. For the next round it sends the
talk again with the call and a `{"role": "tool", "content": …}` after it.
`ran` is what he did himself: reading the clock.

Errors are `{"error": "…"}`: 400 when `model` is empty, 502 when the model
server did not answer or refused.

`X-Coder-From: page` marks a step as his own page's in `/status`.

## `GET /api/status`

`{name, version, ok, phase, health, ms, error, endpoint, model, uptime, steps,
failed, recent, library, time}`. `ok` is his model server's answer; `phase` is
`running`, `loading` or `down`. `X-Coder-Endpoint` asks about another Ollama.

`recent` holds the words of the last 20 steps, in memory only.

## `GET /`, `GET /status`

His page and his status card. Their links are relative, so they work under a
prefix of the host's.
