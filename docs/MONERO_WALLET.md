# Desktop Monero Money panel

The utility pane follows Android `WalletActivity`: wallet selection and a selected
3D card, balance, Add funds / Send, scan control and transaction activity. It uses
real wallet data; unknown balances show an em dash. Precision toggles display the
actual twelve-decimal balance rather than inventing digits. Only the selected
card is mounted. Accounts and networks have independent wallet registries.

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
refresh. An incomplete scan cannot enable Send.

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
interaction/visual acceptance is also pending. Online fiat estimates, chat payment
requests/claims/deposits, and wallet removal remain separate tracked parity gaps;
the panel does not substitute demo data or pretend those operations are available.

Sources: [pinned wallet API](https://codeberg.org/Monfluo/monero/src/commit/9c2e01c6599d11b6283cb4789b943eaa6c854e97/src/wallet/api),
[public Monero recovery vector](https://codeberg.org/Monfluo/monero/src/commit/9c2e01c6599d11b6283cb4789b943eaa6c854e97/tests/functional_tests/wallet.py),
[Polyseed vectors](https://github.com/tevador/polyseed/blob/dfb05d8edb682b0e8f743b1b70c9131712ff4157/tests/tests.c).
