# Desktop Monero Money panel

The utility pane follows Android `WalletActivity`: wallet selection and a selected
3D card, balance and selected fiat estimate, Add funds / Send / Request, scan control and transaction activity. It uses
real wallet data; unknown balances show an em dash. Precision toggles display the
actual twelve-decimal balance rather than inventing digits. Only the selected
card is mounted. Accounts and networks have independent wallet registries. Cards show the saved wallet name and actual shortened receiving identity; the preview holder/address artwork is not drawn.

## Engine and storage

`native/wallet/lock.json` pins the same Monfluo Monero source as Android:
`9c2e01c6599d11b6283cb4789b943eaa6c854e97` (Monfluo 0.9.7). The Linux SDK and small
JSON-over-private-pipes helper build separately with Nix. Upstream licenses are
bundled. Cryptography, recovery checksums, scanning, fees and signing remain in
the upstream wallet engine. No wallet RPC service listens on a port.

Wallet passwords are random and held in Secret Service. Encrypted `.keys` and the
native cache live in private account/network/slot directories. Recovery supports
16-word Polyseed and 25-word Monero seeds, optional seed passphrases and restore
heights. Imported encrypted keys are staged and synced before linking into place;
existing keys are never overwritten. The expected primary address is checked by
the native engine. The same authenticated Device Sync capsule format is reused,
including the highest receiving-address index; approvals and caches stay local.
Registry updates preserve address high-water marks transactionally. A larger
paired range locks the current session and requires a checkpointed rescan so
older payments to newly derived addresses cannot be skipped.

The helper has a separate mount/process namespace, read-only Nix libraries, one
writable wallet directory, a temporary HOME, no session bus and no inherited GUI
or credential environment. It shares networking for the user-selected node. Core
dumps and SDK logs are disabled. Parent-pipe closure stops and saves on the wallet
actor; there is no forced parent-death kill during a cache save. Node credentials
are endpoint-bound in Secret Service. Legacy unbound node passwords are retained
but must be re-entered for use by this new backend.

The pinned API ignores its SSL argument by default. This build patches only its
initialization to require TLS with system CA and hostname verification, with an
untrusted daemon. There is no permissive TLS fallback or HTTP node path.

## Scan and payment lifecycle

All engine work runs outside GTK. Progress events are throttled to four per second;
the UI shows immediate feedback, block counts and a Stop control. Native work is
limited to two CPU threads. Refresh stops at a block boundary roughly every 30
seconds, returns, then saves on the same actor. Cache serialization never races
refresh. An incomplete scan cannot enable Send. Opening Money unlocks the selected wallet through Secret Service and starts its configured HTTPS scan automatically. Successful scans refresh every 30 seconds; Stop pauses automatic work and Resume re-enables it. Lock, account/network changes and disable stop the controller. Reviews pause background refresh. A retired session cannot be reused, and an exclusive per-wallet file lock prevents concurrent helpers from touching the same cache.

Amounts use checked integer arithmetic with twelve decimal places. Preparing a
payment constructs the exact native transaction(s) without broadcasting, verifies
the amount and unlocked total, and returns real fees and transaction hashes. A
three-minute review binds the native quote; confirmation sends its identifier,
not editable replacement amounts. Cancellation disposes it. Missing/expired or
locked-wallet reviews are reported as not sent. Before committing, an immutable
private journal containing the reviewed hashes/amount/fee is fsynced. Broadcast
results are saved separately. An uncertain result stays visible in Activity and
blocks another payment until a chain scan confirms its hashes. There is no
automatic resubmission. Balances and activity come from native snapshots; history
is paged in batches of 200.

## Verification and remaining gaps

The authorized isolated checks use a temporary private HOME, public upstream test
vectors and no accounts, funds or broadcasts. They cover exact amount boundaries,
16/25-word recovery, primary-address identity, persisted fresh addresses,
open/close/wrong-password behavior, unscanned-spend rejection and rejection of an
untrusted local HTTPS certificate before HTTP. Native/desktop packaging and final
outcomes are recorded with the private delivery evidence.

A funded transaction and actual remote chain scan have not been performed. UI
interaction/visual acceptance is also pending. Background authorized deposits,
fee history charts, wallet removal and cross-device fiat preference sync remain
tracked parity gaps. No live funds or messages are used by the isolated fixtures.

## Send, Request and deposit in chat

The Money Send action selects a direct chat and an exact XMR amount plus optional
note. It creates a separate Legacy 25-word claim wallet, durably stores its
protected keys, and generates a fresh funding subaddress. The source wallet's
native quote supplies the amount and fee for explicit confirmation. Funding state
and hashes are retained before broadcast. Only an accepted broadcast queues the
mobile v1 claim body into encrypted chat. Closing a review does not send anything.
An uncertain broadcast is retained for inspection and never automatically retried.
Payment links in the wallet menu can re-share the same funded wallet or open its
deposit flow; this never funds another link. Scanning an uncertain retained link
can establish observed funds before re-sharing. Main recovery words are never
included in a link. Outbox and transport both refuse plaintext bearer bodies,
including after the chat's encryption setting changes.

Request reserves a fresh, persisted receiving subaddress, then sends the mobile
`XMR payment request` body and standard `monero:` URI using normal chat policy.
Native request cards prefill the requested destination/amount for actual native
fee review. Requests to recorded local addresses have no Pay action.

Claim cards implement the mobile v1 bearer URI and its deterministic Cake/manual
restore compatibility section. Checksums, networks, duplicate fields, UTF-8,
amount bounds and the appended restore details are validated before projecting a
card. Invalid messages remain readable text. Deposit opens a separate wallet,
checks its expected primary address and scans on its actor. Locked outputs show
observed and spendable amounts while waiting. The selected Money wallet supplies
a fresh destination, and a native full-sweep quote requires explicit amount/fee
confirmation. Closing, locking or changing account stops the scan; payment review
never authorizes an unattended future broadcast. Empty balance alone does not
establish that a link was claimed; confirmed outgoing history is required.

These are the existing mobile wire formats documented in `docs/protocols/MONERO.md`
and its proposed XEPs `xep-monero-payment-messages.xml` and
`xep-monero-bearer-wallet-links.xml` in the Android repository. No new namespace or
claim of XMPP standardization is introduced.

## Fiat value

The account-local currency picker shows approximate CoinGecko XMR values using
the same public simple-price endpoint as mobile. Only the currency code is sent;
wallet identities, addresses and recovery material never enter price queries.
Responses are bounded, HTTPS-only with no redirects, timestamp checked and cached
for 15 minutes. Unavailable/stale rates are labeled; signing still uses exact XMR
integer amounts, never a floating-point fiat conversion.

## Reproducing isolated protocol checks

`nix build --impure --file tests/wallet/wire.nix` runs the production parser and
amount functions against public mobile address vectors, exact limits, Unicode
notes, claim/restore roundtrips and tampered compatibility text. The native script
`tests/wallet/native.py` additionally checks independent Legacy claim creation,
restore identity/height, rejection of unscanned sweeps and preservation of existing
keys. It requires the packaged helper, OpenSSL and an optional Bubblewrap path;
all fixtures use a temporary private HOME. These checks do not prove funded
cross-client settlement or visual acceptance.

Sources: [pinned wallet API](https://codeberg.org/Monfluo/monero/src/commit/9c2e01c6599d11b6283cb4789b943eaa6c854e97/src/wallet/api),
[public Monero recovery vector](https://codeberg.org/Monfluo/monero/src/commit/9c2e01c6599d11b6283cb4789b943eaa6c854e97/tests/functional_tests/wallet.py),
[Polyseed vectors](https://github.com/tevador/polyseed/blob/dfb05d8edb682b0e8f743b1b70c9131712ff4157/tests/tests.c).
