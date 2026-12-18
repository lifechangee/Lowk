# Slow first token of AI answers: instrumentation and prompt-size analysis (2026-12)

Symptom: on real calls an answer sometimes starts only after 30 s or more. This note covers what is now logged per answer, what the prompt looks like at different call lengths (offline numbers), which client settings affect latency, and a ranked list of fixes. Nothing here comes from a live provider: every number is either computed offline from the real prompt builder or read from the code. What only a live measurement can tell is listed at the end.

## 1. One timing line per answer

Every Ask (hint, complement, recap) now writes one `ask timing` line to the app log, from the moment `Session::ask` is entered to the last token, a cancel or an error. The client keeps its own per-request line (`llm request finished`, also used by summaries); the ask line merges the session phases, the prompt build and the request record. Sizes and durations only: no transcript, document, prompt, answer text or key is logged (tests assert this).

Example (offline mock provider, 20 ms between tokens; `pre_other_ms` includes a deliberate 30 ms sleep):

```
ask timing qa=01M9MR215A7Q... template=brief outcome="ok" first_turn=true reasoning=false max_tokens=1024
  provider=OpenRouter model=mock-model pool="cold" attempts=1 fallback=false got_token=true
  ask_to_first_token_ms=139 ask_to_done_ms=245 ours_ms=36 net_ms=209
  pre_ms=36 preflight_ms=1 shots_ms=2 retrieval_ms=3 route_ms=0 image_encode_ms=0 prompt_build_ms=0 compact_ms=0 pre_other_ms=30 serialize_ms=0
  retry_ms=0 connect_ms=26 headers_ms=26 wait_first_token_ms=77 gen_ms=61
  est_prompt_tokens=551 prompt_chars=1909 body_bytes=2263 turn_chars=384
  sections=template=200c/57t transcript=92c/26t typed=52c/14t
  system_chars=1482 history_msgs=1 history_chars=1522 history_screenshots=0
  transcript_lines=1 transcript_chars=29 chunks=0 screenshots=0 screenshot_bytes=0
  prompt_tokens=120 cached_tokens=64 output_tokens=30 output_chars=26
```

How to read it (all milliseconds):

| field | meaning |
|---|---|
| `ask_to_first_token_ms`, `ask_to_done_ms` | the user-visible numbers, from the ask trigger |
| `ours_ms` | our own time: `pre_ms` + `serialize_ms` |
| `net_ms` | network and provider time: request start to end of stream, minus serialization |
| `pre_ms` | trigger to request start. Parts: `preflight_ms` (policy and key check), `shots_ms` (queued screenshots or a screen grab), `retrieval_ms` (index lookup, query embedding), `route_ms`, `image_encode_ms` (decode, resize, JPEG and PNG encode), `prompt_build_ms`, `compact_ms` (inline compaction, which can be a whole LLM call); `pre_other_ms` is the remainder (thread start, locks, settings) |
| `retry_ms` | time lost in failed attempts and back-off before the final attempt |
| `connect_ms` / `headers_ms` | final attempt: request sent to response headers / the same from the start of the request. With a cold pool this contains DNS, TCP, TLS; with a warm one, mostly the provider's queue |
| `wait_first_token_ms` | headers to first token (provider prefill) |
| `gen_ms` | first to last token |
| `pool` | `warm`/`cold`: estimated, see section 4 (ureq does not expose connection reuse) |
| `prompt_tokens`, `cached_tokens`, `output_tokens` | provider usage; `cached_tokens / prompt_tokens` is the prompt-cache hit rate |
| `output_chars` vs `output_tokens` | a large token count for a short visible answer means hidden reasoning |
| `sections` | chars and estimated tokens per section of the new turn |
| `history_*`, `system_chars` | what was re-sent from earlier turns; `history_screenshots` counts earlier turns still carrying a screenshot |

`outcome` is `ok`, `cancelled` or the error code; an error before any token has `got_token=false` and `ask_to_first_token_ms=0`.

Before this change the client line already had the request-level numbers (`connect_ms` = headers, `ttft_ms`, `total_ms`, `prompt_chars`) but nothing about the session phases, section sizes, usage, pool state, the retry/back-off share or the moment of the trigger.

Code: `crates/lowk-llm/src/timing.rs` (`RequestTiming`, `OpenAiClient::complete_timed`), `crates/lowk-app/src/m2/ask_timing.rs` (the ask line), `AskPhases` in `lowk-session`. Tests: `crates/lowk-llm/tests/timing_log.rs` (monotonic values, cancel, error, retry, no text in the log) and `crates/lowk-app/tests/ask_timing.rs` (the ask line end to end against a mock provider, including cancel and error).

## 2. Prompt anatomy

`PromptBuilder` produces a static system prompt (1482 chars) and then append-only turns. A turn is one user message: folder instructions and pinned documents (first turn only), template text and a repeated direct-answer reminder, retrieved chunks not yet sent, the transcript since the previous answer, typed text, "my answer", screenshots. Answers are appended verbatim. The prefix of request n+1 is byte-identical to request n, which is what provider prompt caches need. Good.

Numbers below come from `cargo run -p lowk-llm --example prompt_size` (synthetic Russian speech, 130 words per minute, about 1270 chars per minute; `est` = the app's 3.5 chars per token budget estimate, `ru` = 2.6 chars per token, closer to BPE tokenizers on Cyrillic; real counts will be in `prompt_tokens`).

### The first Ask sends the whole transcript so far

The cursor starts at 0, so the first Ask of a call carries every line spoken before it (and so does any Ask after a long pause), with no cap.

| first Ask at | documents | transcript chars | total chars | est tokens | ru tokens |
|---|---|---:|---:|---:|---:|
| minute 5 | none | 6,396 | 8,168 | 2,333 | 3,141 |
| minute 5 | folder + 2 pinned docs + 5 chunks | 6,413 | 34,990 | 9,997 | 13,457 |
| minute 60 | none | 75,902 | 78,270 | 22,362 | 30,103 |
| minute 60 | folder + 2 pinned docs + 5 chunks | 75,796 | 104,909 | 29,974 | 40,349 |

Section sizes with documents at minute 5: system 1,482; folder instructions 932; pinned 18,240 (the default pinned budget of 6000 tokens); template and reminder 200; retrieved chunks 7,547; transcript 6,413.

### Growth over a 60-minute call, Ask every 5 minutes

| ask # (minute) | new turn, no docs | total, no docs (est / ru tokens) | total, with docs (est / ru tokens) |
|---|---:|---:|---:|
| 1 (5) | 6,588 | 2,305 / 3,103 | 10,001 / 13,463 |
| 5 (25) | 6,621 | 10,511 / 14,150 | 26,899 / 36,211 |
| 9 (45) | 6,684 | 18,716 / 25,195 | 43,768 / 58,918 |
| 12 (60) | 6,646 | 24,877 / 33,488 | 56,514 / 76,076 |

The new turn stays near 6.6k chars (5 minutes of speech) plus about 7k chars of fresh chunks when documents are attached; the history grows linearly, because every earlier delta, chunk and answer stays in the conversation. All 12 requests together send about 570k chars (no docs) or 1.4M chars (docs) of input. The conversation is only compacted at 60% (soft, background) and 85% (hard, inline) of an assumed 128k window, i.e. at about 77k and 109k estimated tokens, so a long call can legitimately reach prompts of 70k+ tokens before anything is trimmed.

The compaction budget uses the same 3.5 chars per token estimate. For Russian text that under-counts by roughly a third (`ru` column), so "77k estimated" is about 100k real tokens and the hard limit of about 108k estimated is about 145k real, above the 128k window the budget assumes. A request can hit the provider's context limit before the inline compaction triggers.

### A screenshot stays in the conversation

The turn with the screenshot is appended to the ledger as is. A 1568 px screenshot is about 250 KB of JPEG, 333k chars of base64 in the JSON body. Every later Ask of the call re-uploads it (verified by `a_screenshot_stays_in_the_history_of_later_asks`, which documents today's behaviour):

| ask | request body |
|---|---:|
| 1, 2 (text) | 12.8 KB, 25 KB |
| 3 (screenshot) | 371 KB |
| 4 (text only) | 383 KB |
| 5 (text only) | 395 KB |

The compaction estimate charges an image a flat 1000 tokens, which is not what a provider bills for a full-size screenshot, so the budget does not see the real size either.

### Scenarios

Listen (`explain`), Assist (`brief`) and Run (`say`) differ only by a 55 to 114 character instruction, so their prompt size is the same for the same delta. Run's recap template sends the last 5 minutes (6,300 chars) with a fresh single-message ledger every time and stores nothing, so it never benefits from a cached conversation prefix beyond the system prompt, and always sends the full 5 minutes.

### Waste and risks found in the prompt

1. Unbounded first delta (above): at minute 60 the first answer carries 22k to 30k estimated tokens that are mostly irrelevant to the question.
2. Screenshots persist in history (above).
3. Pinned documents (up to 18k chars) are sent in full on the first turn. This is intended context, but it is what makes the first Ask the slowest one, and it is sent before the model has been warmed for this prefix.
4. The system prompt is 1482 chars and the direct-answer reminder (about 140 chars) is repeated on every turn by design. Small, not worth touching.
5. The Anthropic route puts `cache_control` on the system message only. The system prompt (about 570 tokens) is below the provider's minimum cacheable length, so no breakpoint is effective, and the growing history gets no breakpoint. This affects only the Claude vision fallback route, not the default model.
6. Token estimation under-counts Cyrillic (above).
7. Provider prompt caching is relied on but unmeasured: the stable prefix is in place and `session_id` is sent for sticky routing, but nothing has verified the hit rate. `cached_tokens` is now in the log.

## 3. Client settings that affect latency

| setting | value | effect |
|---|---|---|
| streaming | on (`stream: true`, `include_usage`), SSE parsed incrementally | good |
| `max_tokens` (Ask) | 1024 | fine for short answers; not a latency cause |
| reasoning | OpenRouter body carries `reasoning: {enabled: false}` unless `llm.reasoning` or the template override is on. Reasoning deltas are dropped, so with reasoning on the user sees nothing until the thinking ends | now logged as `reasoning=`; compare `output_tokens` with `output_chars` |
| HTTP | ureq 3, HTTP/1.1 only, blocking, one agent per proxy; no HTTP/2 | each request needs its own connection; no multiplexing, no benefit from a shared connection |
| connection reuse | pool `max_idle_age` is ureq's default of 15 s. The warm-up (`spawn_ask_warmup`: app start, call start, key saved) opens one connection | a connection warmed at call start is gone 15 s later. The first Ask of a call, and any Ask after a pause above 15 s, pays DNS + TCP + TLS again (typically 0.3 to 1 s, more through a proxy or a slow network). The setting is now explicit (`POOL_IDLE_AGE`) and `pool=warm/cold` is logged |
| `connect_timeout` | 10 s | fine |
| `first_token_timeout` | 45 s, also used as the response-header timeout | a provider that accepts the request and goes quiet is waited for 45 s |
| `max_retries` | 2 (3 attempts), back-off 300 ms then 600 ms, before the first token only | see worst case below |
| fallback model | `anthropic/claude-haiku-5.5` for OpenRouter, tried only after the primary failed | sequential: starts after the primary has used up all its attempts |
| `idle_timeout` | 30 s between bytes after the first token | a stalled stream is cut after 30 s with a partial answer |
| `total_timeout` | 300 s | safety net |
| provider pin | `pinned_provider` plus `allow_fallbacks: false` once probed | no OpenRouter-side fallback; a slow single upstream is the only route |

Worst case before the fallback model even starts, for a provider that stays silent: 3 attempts x 45 s + 0.9 s back-off = about 136 s. Each timed-out attempt is a "slow answer" of 45 s that ends in a retry. A single hung request therefore already produces the reported "30+ s" and then more; this matches the earlier observation of two failed attempts followed by the fallback model. Whether it is what happens in practice is what the new `retry_ms`, `attempts` and `fallback` fields will show.

## 4. Ranked fixes (not applied; behaviour is unchanged except logging)

Expected impact is stated for a bad case and is an estimate until measured live.

1. **Fail fast on a silent first token, and race a second request.** Use a first-token deadline of about 8 to 10 s for Asks (p95 TTFT of a flash-class model is a few seconds), at most one retry, and start the fallback model (or a second request to the same model) in parallel when the first token has not arrived after about 5 to 6 s; the first one to produce a token wins and the other is dropped. Expected: worst case drops from about 136 s to about 15 s, and the typical stall from 45 s to 6 to 10 s. Highest impact if the logs show `retry_ms` or `attempts > 1` on slow answers.
2. **Pre-send the transcript during long calls (not lectures).** Every few minutes of new speech, append the transcript since the last send to the call's conversation as a background request with `max_tokens` of 1, so the provider's prompt cache already holds the whole call and an Ask only pays for the last minute plus the question. The pre-sent turns become part of the stored ledger, so the next Ask's prefix matches exactly. Costs: one small request per interval (input mostly cached); skip it while idle and in Listen calls of lectures. Measure time to first token and `cached_tokens` with and without, per provider.
3. **Cap the transcript delta of an Ask** where pre-sending is off (lectures). Send at most the last N minutes or about 3k tokens of transcript (a marker line says that earlier speech was omitted; the full call stays in the vault and in retrieval). First Ask at minute 60: 22k to 30k tokens becomes about 2.5k to 3.5k. Cheap to do in `Session::ask`/`snapshot_for_ask`. Impact: large for the first answer of a long call and for Asks after pauses.
4. **Do not keep screenshots in the history.** After an answer, replace the image parts of that turn in the stored ledger by a short text marker (for example `[screenshot 1 omitted]`), keeping the exact bytes of everything before it. One-time cache miss from that turn on; afterwards each Ask is 330 KB lighter on the wire and 1k to 2k tokens lighter. Impact: removes about 0.3 to 1.5 s of upload per later Ask on a slow uplink plus the image prefill if the provider does not cache it.
5. **Keep the connection warm.** Raise the agent `max_idle_age` to about 60 s (below typical server idle closes) and send a cheap keep-alive (`GET models/...`, the same as the warm-up) every 10 to 12 s while a call is recording, or at least re-warm right before the first Ask. A stale pooled connection must then be retried transparently (to be verified: a request on a connection the server has already closed must be retried transparently). Impact: 0.3 to 1 s less on every Ask after a pause; nothing else.
6. **Fix the token estimate for Cyrillic** (about 2.6 chars per token for non-ASCII text, 3.5 for ASCII) so compaction triggers before the provider's context limit, and charge screenshots by their dimensions. Prevents a context-length error (a 400 that sends the Ask to the fallback model) on very long calls.
7. **Lower the soft compaction point for long calls** (for example 30k real tokens) or compact ahead of time while idle. A long conversation is cheap only while the provider cache holds; after a cache expiry the whole history is prefilled again. Impact depends on `cached_tokens`.
8. **Anthropic route: put a `cache_control` breakpoint on the last stable message each turn** and note that the default 5 minute cache lifetime is shorter than the typical gap between Asks. Only the Claude fallback route.
9. **Do the screenshot encode off the critical path**: `prep::prepare` decodes the PNG and encodes both a JPEG and a PNG per image and keeps the smaller. Start it when the screenshot is queued instead of when the Ask runs, and skip the PNG encode for photographic content. Size of the gain is unknown until `image_encode_ms` is read from a real log (a full-resolution Retina capture is the expensive case).
10. **HTTP/2** (one multiplexed connection, no per-request TLS) would need another HTTP client; not worth it before items 1 to 5.

## 5. What is unknown without a live measurement

- The real time to first token of the default model (and of the pinned upstream) for prompts of 3k, 10k, 30k and 60k tokens, warm and cold, with and without a prompt-cache hit. The estimates above show how large the prompts are, not how long the provider takes.
- The real `cached_tokens / prompt_tokens` ratio on consecutive Asks of one call (is the cache hit at all with `session_id` and the pinned provider?).
- Whether slow answers seen in real calls are provider stalls (`attempts > 1`, `retry_ms` near 45000), a long first delta (`transcript_chars` large), a cold connection (`pool=cold`, `connect_ms` large), hidden reasoning (`output_tokens` far above `output_chars / 3`), or our own time (`ours_ms`, `retrieval_ms`, `image_encode_ms`).
- How much time passes between the key press and `Session::ask`. The trigger moment of the line is the entry of `ask`; the hotkey and the UI hop are not included.
- Real token counts for Russian prompts (`ru` and `est` columns are estimates).
- How much of the 15 s idle limit actually matters: whether the OS or the proxy closes idle connections earlier or later.

To collect the data: run a few real calls on the bundled app, then read the `ask timing` lines in `lowk.log`. The columns to look at first are `ask_to_first_token_ms`, `ours_ms` against `net_ms`, `attempts`, `retry_ms`, `pool`, `cached_tokens` against `prompt_tokens`, and `transcript_chars`.
