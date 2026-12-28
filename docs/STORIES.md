# Live stories

Desktop follows mobile `XmppStories.java` and `docs/STORIES.md` using experimental
[XEP-0501](https://xmpp.org/extensions/xep-0501.html), XEP-0472 Atom entries and the
`urn:xmpp:pubsub-social-feed:stories:0` PEP node. Each item has one HTTPS image or
video enclosure, a bounded caption and a publication timestamp. Both clients
hide active stories after 24 hours. Story media is not OMEMO encrypted.

Publication creates/configures the node for presence access, checks the server's
read-back configuration, then includes an atomic presence-access publish option.
A server that cannot confirm this policy does not receive a story publication.
The editor offers subscribed-contact visibility. Public/custom audiences are
not presented. Caption edits keep the original ID and timestamp; own-story
retraction removes the server item and the local history entry.

The live Stories hub loads an account-scoped metadata/read cache immediately and
refreshes the account plus up to 50 known contacts. Authenticated direct PEP
notifications trigger a peer refresh. Metadata, URLs, author identities, item
counts, MIME types and timestamps are bounded and checked before display.
Uploads, HTTPS downloads, hashing, decoder initialization and preview/image
work run outside GTK. Upload progress updates every 80 ms; interrupted drafts
retain their source and uploaded URL for retry. Closing the posting window
cancels pending publication. Images, animated GIF/WebP and video use the
existing bounded native media infrastructure. Navigation/closing fences stale
worker results, and unopened/loading media does not advance the story timer.

Live story avatars appear in a horizontally scrolling strip above the chat list
in the main sidebar. When the list scrolls past the strip, up to three story
avatars appear in the sidebar header as a compact peek. The primary menu's
**Stories** action also opens an independent native libadwaita dialog, so opening
the hub does not remove the sidebar strip. Its wrapping avatar grid always starts
with **Your Story**:
an empty circular plus opens posting (or recovers its pending draft), while an
active own avatar opens viewing and its separate plus badge adds another story.
Posting remains available when the last story expires. A header action opens
local **Story History**. Active contact tiles expire in place without waiting
for a network refresh. Names are sanitized, ellipsized and available in tooltips.
Rings show one segment per active story up to 64 visible segments; above that
count, contiguous groups share a segment, which stays unread if any story in
that group is unseen. This visual cap does not limit publishing or viewing.
The viewer downloads and prepares the next active story ahead of navigation:
images are decoded through the sandbox and verified videos preroll paused and
muted. Prepared media switches in immediately, without a loading flash. When
media is not ready yet, the previous frame stays visible and the next story's
timer waits until its media appears; download failures still offer Retry.
Lookahead is limited to one story, remains account-scoped, and is cancelled on
close or when superseded. Videos still downloading retain progressive playback.
The four most recently viewed decoded images are retained in a viewer-local
least-recently-used cache, so backward and repeated forward navigation can swap
them in immediately too. Cache entries match the account and story media identity,
and are released on close. Animated images restart from their cached first frame;
video players are not retained by this revisit cache.
The viewer draws its progress row within the viewer bounds and shows the local
`HH:MM` publication time next to “Today”.

Remote video stories autoplay through the app-wide sandboxed progressive player.
Stories buffer 500 ms before starting/resuming and rebuffer below 100 ms, rather
than using the ordinary video's two-second reserve that can hold short clips until
their entire media payload arrives. Story progress follows the playback clock;
pause, hold and reply focus pause the video too. Completion hands over to verified
playback at the same position. Unsupported layouts or refused tail requests still
fall back to playback after download. Regression coverage uses an unpadded short
MP4 and asserts that playback advances while its media is still downloading.

Viewed entries retain a local seen flag. Opening a story suspends read marking
for the underlying chat, and closing it resumes focused-chat read marking.
Replies are ordinary quoted-text chat messages addressed to the stable owner
JID and use that conversation's sending policy. Own history retains up to 1000
metadata entries, including expired stories; own uploads retain their local
snapshot. Remote media still depends on its upload host.

Verification includes mobile-shaped literal Atom input, expiry, malformed media,
authenticated notifications, account-isolated cache/read/history behavior, and
an IQ fixture that refuses publication when presence access was not confirmed.
Native private-display fixtures verify immediate posting feedback, prepared-URL
publication acknowledgement/cache, cancellation/recoverable drafts, off-thread
image decoding, video playback and seen state. No story was published to real
contacts during validation. Real contact/server publication acceptance remains
unverified.

Permanent remote profile-post saves, viewer receipts, story reactions and
advanced story/media editing remain outside this desktop baseline. The native
preview's local heart control is hidden for live stories.

The desktop viewer closes on a primary click anywhere outside the story card
(background margins), or Escape, including while the reply entry has focus.
Previous/Next and other controls retain their normal actions. Window typing
shortcuts stay suspended while a story is open, preserving the chat draft.

Entry and exit combine a compositor-only card scale/vertical translation with the
existing fade (200 ms entry, 180 ms exit). Layout stays fixed during the animation;
libadwaita honors the system animation setting. Dismissal during entry reverses
from the current progress. Native coverage samples rendered intermediate frames
on entry and exit, and checks immediate settling with animations disabled.
