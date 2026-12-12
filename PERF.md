# Performance investigations

## Resizing while loading desktop data — 2026-12-12

These are native GTK tests on a private Xvfb display with Cairo, a private
session bus and synthetic local accounts. The machine had a Ryzen 9 7900.
The toolchain matches the desktop investigation below. No real account or
Wayland compositor was used. The tests time a paint at the requested size.
Changing only the outer window dimensions does not satisfy the check.

- Switch accounts on a worker connection. Show progress immediately and
  retain the current session until the new history is ready. A cancelled
  switch or a result from a previous connection cannot replace the view.
- Index the existing chats once during a full roster import. Save changed
  contacts in one transaction. For existing rows only update the roster's
  name and contact flag, preserving newer local drafts and unread counts.
- Before applying incoming history, check for a SQLite writer without
  waiting. During contention retain the head event, keep subsequent events
  in channel order and retry on the existing 30 ms poll. Show progress after
  150 ms. On reconnect discard events from the previous generation. Another
  writer can still acquire the lock between this check and the actual
  transaction, which keeps its normal error handling.

Three runs used the unoptimized native test binary. The same 6,000-contact
test previously took 235 ms on first import and 224 ms for an identical
update. It took 23–38 ms and 4–6 ms after the change. The test
compares a new contact after deserialization with the model and checks that
an independently saved draft and unread count survive.

| Action during loading | Slowest resize paint across three runs |
| --- | ---: |
| Switch account with a writer held for 700 ms, then cancel | 50.0 ms |
| Import 6,000 contacts and repeat the same update | 73.1 ms |
| Load 500 archive rows, then receive ten more during a 750 ms lock | 34.3 ms |
| Scroll and resize four times through a long conversation with 140 unread messages | 111.4 ms |

With the lock held, the previous handler spent 253 ms in one event and
reported a failed save. The new handler's longest main-loop iteration
during contention was 9.1 ms. The fixture verified all 510 rows on disk,
restoration of the normal SQLite timeout and rejection of an old event
after a connection change.

The native probes are part of the desktop Nix checks. Run each ignored GTK
test in its own process. `tests/startup_responsiveness.py` additionally
checks the actual pixels in the loading window at four different sizes
while another connection owns the database writer lock.

## Desktop startup, navigation and history — 2026-12-12

Measurements used the desktop release build, private HOME/XDG directories, a
private D-Bus session and Xvfb with GTK's Cairo renderer. Rust 1.99.1, GTK 4.24.1,
gtk4-rs 0.11.5, libadwaita 1.10.0, rusqlite 0.41.1 and SQLite 3.54.0 were used.
The comparison build was `bb5b1a7`. All accounts and messages were synthetic.
The measurements exclude network login, real accounts and the Wayland compositor.

### What changed

- Paint the startup window while a worker opens SQLite, upgrades older archives
  and loads the active conversation. Retry a busy database on the worker for up
  to five seconds and offer Try Again when it stays locked.
- Keep the existing conversation list and recently visited timelines. Build
  missing rows in short batches and discard stale work after a folder, search,
  chat or account change. Load the visible page first.
- Save drafts, navigation and outgoing items independently of the visible
  message list. Coalesce pending navigation writes during contention and retry
  with the latest drafts and selection. Leave unrelated delivery state intact.
- Use partial unread indexes and an account-wide recency index for search.
  Interrupt superseded searches. Only decode possible text matches and structured
  polls before checking the final searchable content.
- Record completion of the legacy unread and message-base upgrade transaction.
  Use indexed references to skip unrelated action replays. Preserve a full
  replay for edits, reactions, retractions, ballots and ambiguous targets.
- Reuse prepared text and link ranges, lay out long lists incrementally and
  remove continuous frame callbacks from idle URLs. Drain queued history in
  four-millisecond turns while allowing GTK to dispatch input and draw frames.

### Measurements

Startup times are measured from application entry until the first paint of the
main interface. The first sidebar rows are present at that point. More rows
can still arrive. The 300-chat fixture includes a 5,000-message chat with
10,000 references and 299 additional conversations. Each of four trials starts
with a fresh copy of the pre-upgrade database and opens it twice.

| Median to main UI (ms) | Before | After | New first loading paint (ms) |
| --- | ---: | ---: | ---: |
| No saved account | 155 | 154 | 93 |
| One chat, 5,000 messages | 173 | 145.5 | 89 |
| 300 chats, first launch | 654 | 178 | 94 |
| 300 chats, reopen | 458.5 | 144.5 | 97 |
| 300 chats at 4K and 2×, first launch | 708.5 | 268.5 | 158.5 |
| 300 chats at 4K and 2×, reopen | 524.5 | 273.5 | 176 |
| 2,500 edits and reactions, first launch | 462 | 361 | 126 |
| 2,500 edits and reactions, reopen | 427 | 210 | 127 |

The default display was 1650 × 990 at 1×. The 4K runs used 3840 × 2160 at
2×. The action fixture used three trials with 5,000 messages in a single
conversation. Every trial resolved all 2,500 edits and reactions.

- Switching to an uncached chat took 294.4 → 27.3 ms to show the completed
  viewport. Returning to a cached chat took 42.9 → 19.2 ms and reused the
  same widget. Both figures are medians of three release test runs.
- The 501-row sidebar produced its first batch in 5.0 ms and finished in
  455 ms. Its longest measured main-loop iteration took 20.4 ms. A contact
  search matching 1,500 names returned the first batch in 4.4 ms. A rapid
  scroll test recorded a maximum GTK gap of 67.2 ms across 121 bursts.
- An incoming batch of 500 history events showed its first update in 29.4 ms
  and finished in 486 ms. The longest measured main-loop iteration took
  11.8 ms. With another SQLite connection holding the write lock, two chat
  switches returned in 1.2 and 0.9 ms. Both drafts and the final selection
  were verified on disk after releasing the lock.
- In an isolated SQL probe on 100,299 messages the first 100 rows in archive
  order took 159 → 0.23 ms (median of three samples). This measures the
  index and ordering, excluding search matching and GTK. A query with no
  matches still scans the account on the worker. Updating read status for
  an already read conversation took under 1 ms across messages and bases,
  down from roughly 150 ms.
- The one-time migration with 100,299 messages took
  1040 ms to the main interface and 169 ms to reopen in a separate
  unsampled run. With frame sampling the main interface took
  1119–2153 ms in two runs. Both showed feedback within
  155 ms of starting the process. The longest unchanged interval was
  85 ms. A busy startup screen remains visible during the migration.
- With a 1.3-second writer lock, first feedback took 137–161 ms from
  process launch and the longest unchanged sampled interval was
  184 ms across three trials. With a lock past the five-second timeout,
  Try Again brought up the main interface in 171 ms after release.

These are isolated observations on a Ryzen 9 7900. Time to a first batch,
time to a painted frame, and time to finish a background task measure
different things. Drawing and scheduling can vary under a real compositor.

### Regression coverage

The Nix desktop checks run the GTK cases in separate processes and D-Bus
sessions. The startup regression holds a writer lock for 1.3 seconds in a
temporary history database and compares successive frame hashes on its own
Xvfb display. It checks first feedback and the longest unchanged sampled
interval against 400 ms. It keeps no screenshots.

The storage tests check SQLite work counts for old read messages, preserve
draft formatting and unrelated records, and verify chronological search,
cancellation, Unicode, polls and account scope. Native checks exercise
generation changes during fills, rapid scrolling, cached and cold navigation,
long formatted articles, incoming history, stale search results and saving
multiple drafts after contention.

The focused runs passed 127 unit checks and 48 standalone GTK checks.
Release-mode tests included 66 unit checks and 27 GTK invocations, including
repeat trials. Those sets overlap. Some narrow preview fixtures still produce
a GTK minimum-size warning also present in the comparison build. The preview
containment and resize stability assertions passed. No live account was
opened for measurement.

## Startup and uploads — 2026-11-30

Measured in private HOME/XDG, Xvfb/DBus/Secret Service fixtures with Rust 1.98.1,
GTK 4.22.4, libadwaita 1.9.3 and SQLite 3.53.3. Each startup sample receives a
fresh clone of the same fictional 5,000-message, 10,000-reference database;
the new index is absent from every starting clone. Existing history is retained.

| Experiment | Before → after | Decision |
| --- | --- | --- |
| Cover `action_refs(account, peer, message)` for startup orphan lookup | 5,000-message SQL: 1,462 → 2 ms on SQLite 3.51.2; actual-profile-shaped 2,942-message fixture: 524 → 1.7 ms | Kept; query-plan/VM-work regression checks linear work |
| Join pre-ranked legacy unread rows instead of a correlated lookup per updated row | Persisted 5,000-message fixture median 28,472 → 49.25 ms; mixed incoming/outgoing fixture 31,240 → 41.26 ms | Kept; full resulting message bodies match |
| Construct media panel only when requested, then populate the emoji catalog in bounded idle batches | UI-only populated startup median 409 → 193 ms, maximum initial gap 267 → 68 ms | Kept; native shell appears first, full catalog remains available |
| Combine indexed lookup and deferred panel | Same populated fixture startup median 2,001 → 285 ms; initial gap 1,722 → 87 ms (three runs each) | Kept; final on-demand source, same fixture and absent starting index |
| Reuse upload-service discovery within the account/connection for 60 seconds | Four sequential lookups at controlled 100 ms RTT: 12 IQs / 808 ms → 3 IQs / 202 ms, including the cold lookup; subsequent warm lookup 0 ms | Kept; concurrent discovery coalesces, failures/expiry/session changes refresh |
| Defer the entire emoji panel without splitting its initial catalog work | Complete-smoke maximum gap 575 ms | Rejected; replaced with shell-first catalog batches |
| Refactor existing chat-row reuse | Cold switch median 291 ms, warm 29 ms, first feedback about 10 ms | Not justified by the measured fixture |
| Replace idle backend/avatar polling | No repeatable idle stall attributed to callbacks | Unchanged |
| Validate a portal camera descriptor before starting `pipewiresrc` | Non-socket and already-closed socket cases exceeded a 12-second native timeout → immediate error; three focused checks complete in under 10 ms | Kept; open sockets and queued protocol bytes are preserved |

The covering index costs approximately 635 KiB per 10,000 references; measured
insert overhead was about 0.48 µs/reference. Upload reuse caches provider
metadata only: every upload still obtains its own slot and performs unchanged
size, encryption and integrity checks. No keys, ciphertext or permissions are
cached by this change. A two-thread/two-runtime cancellation regression guards
against retaining a Tokio timer from a cancelled upload's destroyed runtime.

The separate legacy unread migration only touches rows lacking the JSON field.
With the existing image-metadata invalidation trigger present, SQLite 3.53.3
repeatedly scanned the ranked CTE in the correlated update. `UPDATE ... FROM`
with a materialized ranked relation restores an automatic covering lookup while
retaining that trigger. Existing true/false/null values, account/chat boundaries,
incoming-only ranks and timestamp/ID ties are preserved; subsequent opens skip
ranking when no legacy rows exist. A 10,000-row mixed fixture completed in
81.5–83.7 ms; the original was interrupted at 45 seconds, so that original value
is a lower bound. Adding `AS MATERIALIZED` alone still took about 6.3 seconds
and was rejected. Native VM-step guards fail on the old query and bound the new
migration's work without relying on a wall-clock threshold.

The first full Nix check also exposed an existing native camera failure path.
With GStreamer 1.28.7/PipeWire 1.6.9, invalid descriptors blocked inside the
transition to Playing, before the fixture could enforce its collection timeout.
The parallel suite terminated with SIGSEGV; a serial run excluding only camera
passed 628 tests. Validate socket metadata and zero-time poll error/hangup flags
before entering GStreamer. The probe never reads protocol bytes, and interrupted
polls alone do not classify a live socket as disconnected. The unchanged real
streaming path remains available. All 639 non-ignored tests then passed together
in 6.73 seconds with no exclusions; 349 tests still require their documented
native/isolated fixtures. Invalid-descriptor timings do not establish a startup
deadline for every possible live PipeWire server.

The retained optimized binary isolated a separate Nix fixture problem: its
ordinary GTK test ran before Xvfb was started in `postCheck`. A genuinely empty
runtime directory reproduced GTK initialization failure and SIGSEGV in CSS
initialization; the same exact binary/test passed under private Xvfb. Earlier
display-unset probes could still auto-discover the host's Wayland socket through
its runtime directory. The Nix fixture now starts and waits for its private
display in `preCheck`, with an isolated runtime directory. Every ordinary and
native test remains enabled; no GUI test was waived to pass packaging.
The strict build also exposed fixture dependencies masked by the development
host: image tests need both Glycin configs and the shared MIME database in
`XDG_DATA_DIRS`, the DST test needs its explicit pinned zone file, and the
descriptor test must allocate non-CLOEXEC descriptors above stdio from a file
present in the sandbox. Those corrections affect test setup only; image
sandboxing, production date handling and descriptor confinement stay intact.

All panel entry paths initialize explicitly: shortcuts, emoji button, GIF
preferences, pack-file activation and `--show-media`. Account switches cannot
populate an unbuilt stack or duplicate named pages. Revision-fenced catalog jobs
stop when a query/category changes; reopening retains the existing widgets.
Native checks cover these paths, alternate panes, high contrast and 200% scale.

Exact final populated startup samples were 383/278/285 ms, with loading feedback
268/194/197 ms and initial gaps 114/83/87 ms. Final complete native UI smoke,
three runs: ready 270/260/249 ms, initial gaps
68/55/54 ms, maximum interaction gaps 112/86/89 ms. Earlier pure-deferral and
delayed-warmup experiments are not the final implementation. Controlled upload
RTT results do not claim a public server's transfer speed. Live-account startup,
GPU performance and physical-device energy use require separate field evidence.

See the mobile repository's `docs/PERFORMANCE.md` for the matching Android
history-query and emulator investigation. Full feature parity remains
tracked in [the ledger](docs/FEATURE_PARITY.md).

## History responsiveness — 2026-11-14

Runtime: Rust 1.98.1, gtk-rs 0.11.5 / GTK 4.22.4, libadwaita 1.9.3.
A private Xvfb/DBus/keyring fixture uses Cairo, 900×520, 720 archived messages,
140 unread, and a 350-item Markdown list in every ninth message. After opening
the latest page it sends upward scroll bursts for three seconds, samples the
main loop every 4 ms, and checks the retained window against the current screen
plus two screens on each side. The archive keeps all 720 messages.

The comparison used the same final sources and fixture; only the long-list
virtualization block was temporarily removed for the baseline and then restored.

| Case | Worst main-loop gap | Retained message rows |
| --- | ---: | ---: |
| Eager list items | 225.24 ms | 5 |
| Recycled list items | 137.16 ms | 21 |

These are single-run measurements, not a general hardware guarantee. A normal
short-text burst previously measured 12.40 ms. The reported complete freeze was
not reproduced in this fixture; it now guards the expensive long-list path and
the 400 ms responsiveness limit. Production GPU/live-account acceptance remains
separate from this Cairo fixture.

Changes retained: lists with more than 16 items recycle rows through the existing
native block scroller. One huge list can no longer bypass the article's top-level
block limit. Sticker decoder disposal sends process reaping to a worker instead
of waiting on GTK. Focus/send read-state archive updates also run on workers.

Additional native production checks cover focused older-history arrival/read
receipts, typing subtitle transitions, icon lookup/preferences/node selection,
whole fitting URLs, compact file rows, and actual asynchronous inline-emoji
texture loading plus renderer disposal. The earlier inline visual probe kept an
Rc renderer in the test itself and therefore could not catch production's
premature renderer disposal; the new test uses the production widget-only API.

A link-only preview regression reproduced 26 px of unused trailing space beyond
the preview's outer edge (48 px if counting only its content). The bubble clamp
now uses the actual allocated preview edge; its content width is 366 px in the
same fixture, matching the card rather than its 392 px width request. Ordinary
bubble padding is unchanged. The regression runs in the native GTK fixture.

Full native smoke also reproduced a 65 px gap after a photo at a narrower
allocation. Aspect images and the bubble clamp now report no fixed vertical
minimum without a width and use the same width cap for height measurement and
allocation. The unchanged 30 px adjacency assertion passes at 1920/960/460 px.
Opening the requested media sidebar after the first conversation paint reduced
the same startup fixture's maximum heartbeat gap from 448 ms to 193 ms; the
complete multi-step native smoke measured 288 ms. Its 4 ms heartbeat is enabled
only by `--smoke-test` and asserts the 400 ms limit.

Reply quotes fill the available card width and elide at a whole-word boundary
with `...`, falling back to a mid-word cut only when that word exceeds the line.
A stable source layout keeps truncation from shrinking and re-expanding the
parent bubble. Preview shaping is bounded to 4096 Unicode scalars. The native
regression exercises the production reply row, ordinary words and one over-wide
word rather than estimating width from a character count.

Like mobile ChatMessageCell's `AndroidUtilities.replaceNewLines`, desktop reply
previews fold source line breaks into spaces. The message itself and stored
reply target/fallback stay intact. The native fixture includes the screenshot's
line break after the parenthetical phrase and verifies it does not force a
short line in the card.
