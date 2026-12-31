# Monogram desktop tasks

## Calls and screen sharing — implementation checklist

Delivery order: direct audio → video → screen sharing → MUJI group calls.
All implementation and acceptance tasks below remain open.

### 1. Review the mobile reference and define compatibility

- [ ] Use `/home/cat/devs/monogram` as the mobile reference (not the missing `../mobile` path).
- [ ] Review `xmpp-core/src/main/java/com/negzero/monogram/xmpp/calls/{XmppCalls,JingleCodec,JingleSdp}.java`, mobile call media/privacy/service handling, and their tests.
- [ ] Review `/home/cat/devs/monogram/docs/MUJI_GROUP_CALLS.md`; distinguish documented behavior, synthetic SDP tests, and unverified live interoperability.
- [ ] Record supported peer clients, codecs, server capabilities, and direct/group call acceptance criteria.

### 2. Define the protocol and security model

- [ ] Reference XEP-0166 (Jingle), XEP-0167 (RTP), XEP-0176 (ICE), XEP-0320 (DTLS-SRTP), XEP-0215 (external STUN/TURN discovery), and XEP-0353 (call initiation); check current versions/status and mobile compatibility.
- [ ] Evaluate XEP-0338 (grouping), XEP-0293 (RTP feedback), and XEP-0294 (RTP header extensions) as required by the chosen media profile.
- [ ] Define peer/resource/session binding, blocked-contact handling, trust policy, replay protection, rate limits, and downgrade prevention.
- [ ] Specify authenticated DTLS fingerprint binding before claiming verified end-to-end security. DTLS-SRTP alone does not authenticate peers against a malicious signaling server; do not invent a cryptographic protocol or treat deferred JET/OMEMO proposals as a ready-made solution.
- [ ] Define IP-disclosure policy, relay-only behavior, and proxy/Tor handling; never silently bypass a configured privacy policy.

### 3. Select and isolate the media backend

- [ ] Evaluate GStreamer WebRTC for codec support, Jingle interoperability, packaging, and sandbox constraints.
- [ ] Define a confined media worker, minimal plugin allowlist, bounded IPC, and resource limits; remote media decoding must remain outside GTK.
- [ ] Confirm required runtime libraries/plugins and package them with actionable missing-dependency errors.

### 4. Implement the call state machine

- [ ] Model outgoing, incoming, ringing, connecting, active, terminating, and ended states.
- [ ] Handle busy, reject, cancel, timeout, simultaneous initiation, multi-device answering, and duplicate/out-of-order events.
- [ ] Fence events by account, peer resource, session ID, and connection generation; define one-active-call behavior.

### 5. Implement Jingle signaling and discovery

- [ ] Add bounded Jingle parsing/serialization and validate sender, session ownership, content names, and allowed transitions.
- [ ] Implement capability discovery and advertise only features that actually work.
- [ ] Integrate XEP-0353 initiation with resource selection and Jingle session establishment; reject stale/archive/carbon events except explicitly authorized own-device coordination.

### 6. Implement secure media connectivity

- [ ] Discover authorized STUN/TURN services, handle credential expiry, and keep credentials/candidates out of ordinary logs.
- [ ] Implement ICE negotiation and trickle candidates with session scoping and bounded candidate handling.
- [ ] Require DTLS-SRTP, validate negotiated fingerprints and roles, and reject plaintext or weakened fallback.
- [ ] Implement relay-only mode; if TURN is unavailable, fail visibly instead of exposing direct candidates.

### 7. Deliver direct audio calls

- [ ] Connect consented microphone capture, Opus encoding, transport, sandboxed decoding, and playback.
- [ ] Implement mute, audio route/device selection, device-loss handling, and microphone privacy controls.
- [ ] Release capture, playback, sockets, credentials, and worker resources on every exit path.

### 8. Replace the call preview with native UI

- [ ] Replace `src/dialogs.rs::call_preview` with real incoming/outgoing call surfaces following `docs/GNOME_UI_GUIDELINES.md`.
- [ ] Add Answer, Decline, Cancel, Hang Up, and accessible microphone/output controls.
- [ ] Keep active calls visible while navigating chats; distinguish ringing, connecting, active, and failed states.
- [ ] Show transport encryption and peer verification status honestly; sanitize remote names/errors.

### 9. Add direct video calls

- [ ] Reuse camera portal permissions; never activate capture merely by opening a prompt or receiving an offer.
- [ ] Add local preview, sandboxed remote video, camera selection, and camera-off behavior.
- [ ] Implement negotiated track changes without restarting audio where peers support them; handle unsupported changes explicitly.
- [ ] Bound resolution, frame rate, bitrate, buffering, and decoded frame dimensions.

### 10. Add desktop screen sharing

- [ ] Use the ScreenCast portal with explicit source selection and the granted PipeWire connection; no unrestricted screen-capture fallback.
- [ ] Define and verify interoperable screen-track signaling using Jingle content negotiation; negotiate screen video separately from camera video.
- [ ] Add a persistent sharing indicator and immediately available Stop Sharing control.
- [ ] Stop capture on portal revocation, source loss, call termination, account teardown, or worker failure; never silently resume capture.
- [ ] Treat mobile screen-sharing reception/dynamic content support as an explicit compatibility gap, not an already implemented feature.

### 11. Implement MUJI group calls

- [ ] Provide one joinable voice session per existing MUC, not separate voice channels; joining/leaving voice is independent of text-room membership.
- [ ] Do not ring every room member. Show an active-voice indicator, participant count, and explicit Join/Leave actions.
- [ ] Provide pre-join device selection and microphone mute state; camera and screen sharing remain off until explicitly enabled.
- [ ] Show participants with speaking, muted, and deafened states where reliably available; do not infer or falsely claim remote device state.
- [ ] Keep a persistent call bar while browsing other chats, with microphone, deafen, and disconnect controls; require confirmation before switching to another call.
- [ ] Add push-to-talk and per-person local volume/mute. Deafening also mutes outgoing audio and restores the previous microphone mute state when disabled.
- [ ] Add camera/screen-share tiles, explicit click-to-watch stream selection, focused/fullscreen viewing, and simultaneous camera/screen sharing where negotiated and supported.
- [ ] Show connecting, reconnecting, poor connectivity, and disconnected states distinctly; never silently restart capture after leaving.
- [ ] Keep local mute distinct from moderator enforcement. Removal, banning, or loss of room access must promptly revoke affected media connections.
- [ ] Follow mobile's XEP-0272 version 0.2.0 mesh behavior, including echoed preparing/ready presence and deterministic leg establishment.
- [ ] Validate current room membership, full real JIDs/resources, readiness, blocking, and room-scoped leg authorization; reject outsiders and unsupported anonymous/public rooms.
- [ ] Initially enable Join Voice only in supported private, non-anonymous MUCs, matching mobile. Explain why calling is unavailable in unsupported rooms rather than exposing a nonfunctional Join button.
- [ ] Track anonymous-room calling as a separate future task: preserve real-JID anonymity with an appropriate addressing/conferencing design, evaluate relay-only IP protection, and define identity and abuse controls before enabling it. Do not reveal real JIDs merely to make MUJI work.
- [ ] Match the documented eight-participant limit, Opus audio, optional VP8 video, shared capture, resource grouping, and per-leg privacy enforcement.
- [ ] Show the initial participant limit and transport-encryption/identity-verification status before joining. Discord-like interaction does not imply Discord-scale capacity.
- [ ] Tear down affected legs on identity changes, departure, blocking, or disconnect without ending unrelated participant pairs.
- [ ] Preserve honest security labels: mobile currently has encrypted transport but no OMEMO-authenticated DTLS fingerprints.
- [ ] Explicitly negotiate any extension beyond mobile's current behavior: no screen sharing or dynamic content addition is currently documented there. Do not silently substitute server-readable SFU conferencing for E2EE mesh calls.
- [ ] Defer recording, remote desktop control, and server moderation until their permissions and security guarantees have been explicitly designed.

### 12. Verify lifecycle, security, interoperability, and parity

- [ ] Add regression coverage for malformed/oversized signaling, spoofing, replay, unauthorized transitions, downgrade attempts, and cross-account/session leakage.
- [ ] Cover permission denial/revocation, worker crashes, device loss, cancel/answer races, disconnect/reconnect, and complete resource cleanup.
- [ ] Verify real bidirectional audio/video and screen sharing with independent clients, through TURN, and under network interruption; synthetic SDP fixtures alone do not prove working media.
- [ ] Verify actual multi-device MUJI media and mobile/Monocles interoperability; do not claim existing mobile tests establish runtime acceptance.
- [ ] Verify keyboard/accessibility, narrow layouts, capture indicators, and call navigation.
- [ ] Define minimal durable call-history semantics matching mobile; never persist active capture authorization, session secrets, or automatic call resumption.
- [ ] Update `docs/FEATURE_PARITY.md` with verified behavior, mobile reference path, security limitations, and remaining gaps.
- [ ] Run `cargo check` for compile verification. Run `cargo test`, `cargo clippy`, or the Clippy gate only after explicit user approval, with `CARGO_BUILD_JOBS=1` for those approved commands.

## Empty folders and file transfers

- [ ] Finish diagnosing the intermittent remote/network cause of initial transfer stalls. Mobile 0.2.221 installed/published: body/response recovery plus accepted-object confirmation; user confirms quicker recovery but brief stalls remain. 21 transport + 6 picker tests pass; no further phone ADB after departure. Desktop real-world stall is not reproduced.

## Desktop sidebar follow-ups

- [ ] Make the media sidebar scroll viewport and its edge shadow span the full sidebar width; retain content padding inside it (reference: /tmp/codex-clipboard-7816YI.png).
- [ ] Make sticker-pack drag reordering show continuously interpolated real-time positions like folder reordering, without inconsistent snapping (references: /tmp/codex-clipboard-geVbGd.png, /tmp/codex-clipboard-gNurVs.png).
- [ ] Verify pack deletion/import and horizontal pack-bar order update promptly on paired clients; distinguish persisted sync state from stale visible picker state.

## Current picker/wallet/sync fixes

- [ ] Activate the already-configured Monogram system firewall module so TCP/UDP45950 survives reboot; the booted generation predates it.
- [ ] Port Android's fast post-body acknowledgement recovery to desktop uploads: one-second first ACK window, one fresh slot, five-second last ACK window, final stored-object confirmation; desktop currently waits30seconds per ACK.

## Current encrypted sending and mentions

- [ ] User acceptance of @nickname popup behavior; the last three user-sent messages were observed as sent with Legacy encryption after the automatic recipient-policy fix.

## Message pointer feedback (2026-11-24)

- [ ] Diagnose mobile replies failing to one participant in the -0 room; waiting for the current phone ADB endpoint/error detail.

## Startup responsiveness follow-up (2026-11-24)

- [ ] Profile and remove the existing live-profile startup pause: deployed e64e502 shows initial feedback at274ms but a1125ms frame gap; a9ed286 also showed a1021ms gap. Under substantial system load, identical private broad smoke measured483ms on a9ed286 and481ms on e64e502, exceeding the400ms budget. Avatar-specific/profile regressions pass; the general performance budget is not satisfied. Evidence: ~/.private/State/monogram-message-hover/avatar-delivery.json and avatar-*-smoke*.log.

## HDR media on both clients (2026-11-25)

- [ ] Reintroduce HDR screen output only after validating ordinary UI/emoji color appearance on the actual display; retaining HDR data/decoding is separate from this acceptance.

## Panel shortcuts and HDR card (2026-11-25)

- [ ] Physical media/card-only HDR output and Android wallet-renderer parity remain open; float data does not establish display luminance.

## Encryption startup recovery (2026-11-25)

- [ ] Persist the normal system launcher through ZenOS rebuild after the concurrent HDR activation lock is released.

## Sync error diagnostics (2026-11-26)
- [x] Confirm running desktop matches the latest functional source; observed failure is local rusqlite, not proven version incompatibility.
- [x] Replace blanket upgrade advice with safe cause-specific SQLite/retry messages; log numeric SQLite codes without SQL, paths or account data.
- [x] Five focused sync/error/privacy tests pass; production history quick_check passes. Existing log lacks the specific SQLite code.
- [ ] Include corrected diagnostics in an installed build and capture the next sync failure code if it recurs.
