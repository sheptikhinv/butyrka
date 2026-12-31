# Admin interface

The bundled Svelte 5 app helps an owner answer three questions. What is
in my collection? Who can hear it? What needs my attention? Use the
[release plan](roadmap.md) to gate navigation and actions. Ship each
milestone without placeholders for later ones.

## Visual identity

Use the warm charcoal of a receiver faceplate, bone lettering and the
honey color of a lit selector. Set **Butyrka** in a heavy, slightly
condensed face. Reserve large type for the name of the collection,
artist or release being examined. Let the sleeves supply most of the
color. Keep covers square, show the whole image and use a typeset artist
and title on a plain sleeve when art is missing.

Give each library a **spine**. A 6 px strip down the left edge of its
row continues beside the title when the library opens. Cut one horizontal
notch into the strip for a local mount, two for a peer and three for a
managed library. Pair it with a written source label, e.g. “Peer · Yuki /
City pop”. Repeat the small mark beside a track in mixed results and in
the player. Keep it visible during errors. A separate status line says
“Mount unavailable” or “Review needed”. This keeps ownership legible
even when an album appears twice.

Use continuous lists with inset rules, aligned columns and one accent
action per working area. Reserve raised surfaces for menus, dialogs and
the player. Avoid simulated grain, spinning discs and decorative meters.

### Tokens

Define these once in the app stylesheet. Map Tailwind utilities and
shadcn-svelte component variables to these properties. Use the same
tokens in component styles. Bundle fonts locally with Latin and Cyrillic
coverage and use system fallbacks for additional scripts.

```css
:root {
  color-scheme: dark;
  --surface-base: #1c1b19;
  --surface-panel: #252421;
  --surface-raised: #32302c;
  --surface-selected: #42392a;
  --ink: #f5efdf;
  --ink-muted: #c9c1b3;
  --ink-quiet: #aca497;
  --border: #48443d;
  --border-control: #958d80;
  --accent: #f3c477;
  --accent-hover: #ffda98;
  --ink-on-accent: #231d14;
  --focus: #ffe2a8;
  --source-local: #9bd5bc;
  --source-peer: #9dccec;
  --source-managed: #d3b9eb;
  --status-ok: #9bd5bc;
  --status-active: #f3c477;
  --status-review: #ffb594;
  --status-error: #ff9a97;
  --status-offline: #c9c1b3;

  --font-display: "Oswald", "Arial Narrow", sans-serif;
  --font-ui: "PT Sans", system-ui, "Noto Sans CJK JP", sans-serif;
  --font-mono: "IBM Plex Mono", ui-monospace, monospace;
  --type-title: 600 2rem/2.5rem var(--font-display);
  --type-section: 700 1.25rem/1.625rem var(--font-ui);
  --type-body: 400 1rem/1.5rem var(--font-ui);
  --type-label: 700 0.875rem/1.25rem var(--font-ui);
  --type-data: 400 0.8125rem/1.25rem var(--font-mono);

  --space-1: 4px;
  --space-2: 8px;
  --space-3: 12px;
  --space-4: 16px;
  --space-6: 24px;
  --space-8: 32px;
  --space-12: 48px;
  --radius-cover: 2px;
  --radius-control: 4px;
  --radius-dialog: 8px;
  --motion-feedback: 100ms;
  --motion-panel: 180ms;
  --ease-out: cubic-bezier(0.2, 0, 0, 1);
}
```

- Use body type for metadata and form fields. Keep names in their original
  case. Right-align track numbers, durations, bitrates, byte counts and
  distances in data type with `font-variant-numeric: tabular-nums lining-nums`.
  Show `03`, `4:08`, `1:02:09`, `320 kbps` and `1.4 GiB`. Use a dash for
  missing values. Provide absolute local time alongside relative timestamps.
- Use 8 px between related controls, 16 px inside panels and 32 px between
  sections. Rows start at 48 px and grow for wrapped text. Give controls
  a 44 px hit area. Use the stronger border on inputs, a 2 px focus outline
  with 3 px offset and dark ink on filled accent buttons. Pair every state
  color with text and an icon or shape.
- Transition background and border for feedback. Open a drawer with an
  8 px slide and fade over the panel duration. Use the shared easing.
  With reduced motion, switch instantly and show a static activity label.
  Never let animation delay input or imply measured progress.

## Shell and interaction

```text
Butyrka        | Catalog / City pop                         Account
Home archive   | Search artists, releases and tracks…    All libraries
               |
Dashboard      | ▌▌ Peer · Yuki / City pop             Last sync 14:32
Libraries      | [cover]  Pacific / Studio ensemble              1978
Catalog        |          01   Opening                 FLAC      3:46
Accounts       |          02   Night train             FLAC      4:08
Federation     |
Inbox          |
---------------+------------------------------------------------------
Home archive   | Scanning Rap · 842 files                  View jobs
[cover]  Night train · Yuki     Pause   1:12 ━━━━━────── 4:08   Close
```

- At 1200 px and up use a 232 px sidebar, 32 px gutters and a flexible
  main column up to 1440 px wide. Keep navigation fixed and scroll the
  document. Use 24 px gutters and a 72 px icon rail at 768–1199 px.
  Show labels on focus and hover and offer an expanded drawer.
- Below 768 px use a menu button, the page title and account menu. Use
  16 px gutters. Stack filters and turn rows into labeled lists. At
  320 px keep the name and primary action visible, move secondary fields
  into row details and wrap long names. Collapse the player to play,
  title and expand. Keep status and player space in document padding,
  including the device safe area, so focused controls remain visible.
- Route setup and sign-in outside the shell. Inside, use `/dashboard`,
  `/libraries`, `/catalog`, `/accounts`, then `/federation` in v0.2 and
  `/inbox` in v0.3. Give detail views stable local ID routes. Restore
  filters, scroll and selection on Back. Do not put credentials, invitation
  text or filesystem paths in URLs.
- Render only authorized destinations. Admins manage the server. Listeners
  use a Subsonic player. Curators land in their assigned inbox in v0.3.
  Enforce the same scope on every management request. On session expiry,
  stop audio, clear private data and return to sign-in.
- Keep one status bar above the optional player. Show the server name,
  connection state and oldest active job plus a count of the others.
  **View jobs** opens a drawer with library, phase, counters, elapsed time,
  last error and a link to each job. Poll every 2 seconds while active,
  every 30 seconds when idle and on regaining focus. Mark stale values
  with the last successful refresh time. Announce phase changes and
  failures through a polite live region. Keep individual counter updates
  silent.
- Keep one audio element in the Svelte shell across route changes. Start
  only on **Preview**. Show cover, title, source, play/pause, elapsed and
  total time, seek slider, volume, delivery mode and **Close**. Support
  arrow keys on sliders. Stop the previous request on replacement or
  close. Disable seeking with a reason when the output cannot seek.
  Preview uses the home session and does not report a listen.
- Use native links, buttons, tables and labeled fields. Mark the current
  page, provide a skip link and focus the heading on navigation. Dialogs
  trap focus, support Escape and return focus to the opener. Confirm
  discarding edits. Keep failed forms open, associate errors with fields
  and focus the first error. Disable repeat submission while saving.
  Persist actionable failures inline even after a notification disappears.

## v0.1 — Standalone server

### First run and sign-in

Use a single 440 px column. Ask the server for setup state before showing
either form. Show a retry action if the server cannot answer.

1. **Name this server** — Show the name as it will appear to listeners.
   Explain that music folders are added after setup.
2. **Create administrator** — Collect username, password and confirmation.
   Support password managers and a show-password button. Registration
   stays closed. Show the server name and username for review. Create the
   first account atomically. If another session finished first, switch to
   sign-in. Never save passwords in draft state.
3. **Add your music** — With an authenticated session, open the external
   library form or skip to the empty dashboard. A failed mount check can
   be retried without repeating account creation.

**Sign in** shows the server name, username and password. Distinguish an
unreachable server from invalid credentials without identifying which
field failed. Restore the requested authorized page after sign-in. For a
listener, show the home server address and how to connect a player.

### Dashboard

Lead with a shelf of libraries ordered by failures, active scans and then
name. Each row shows the spine, name, albums, tracks, last successful scan
and one action such as **Check mount**. Show missing files and unreadable
tags separately. Link counts to filtered details. With no libraries, show
**Add library** and a read-only mount example.

Below the shelf, list active jobs and recent failures. Show used and free
space per filesystem where known. Separate indexed audio size from space
used under `/data` for the database, artwork and caches. Count shared
volumes once. Show “Unknown” when capacity cannot be read. After the first
scan, offer **Open catalog** and a copyable home URL for Subsonic setup.

### Libraries

**Add library** asks for a name and a server directory, e.g. `/music/rap`.
Explain container paths and read-only access. Check readability, allowed
roots and overlapping mounts on the server. Show the resolved root and
any conflict before **Save and scan**. Only admins see filesystem paths.

- **Scan** shows queued, discovering, reading tags and completed or failed.
  During discovery show files found. Once the total is known show processed
  over discovered, including unchanged files. Summarize added, updated,
  missing and failed files. **Rescan** skips unchanged files and links to
  the existing job if one is active. Leaving the page keeps the job running.
- On a failed scan or missing mount keep the last catalog, show the affected
  root and offer **Check again**. Only a completed scan can confirm missing
  files. Keep playlist and favorite references.
- **Access** shows accounts down the left and libraries across the top.
  Pin names and use labeled checkboxes. On narrow screens pick one library
  and list accounts. Show inherited admin rights as read-only. Summarize
  additions and removals before **Save access**.

### Accounts and permissions

List username, display name, role, status and accessible libraries.
**Create account** defaults to Listener with no grants. Collect username
and password, then select libraries. The account detail edits the same
grants as the library matrix. Reject stale saves and reload current grants
for comparison. Explain that disabling an account ends its sessions.
Prevent disabling or demoting the last active admin. Keep local permissions
separate from peer grants.

### Catalog and search

Start with a library selector and artist index. Follow artist → album →
tracks, with cover, year, all credits and disc groups. Provide a track
detail panel for codec, bitrate, duration, availability and source.
Keep separate releases and repeated tracks visible.

Search after 200 ms of quiet input or immediately on Enter. Wait for IME
composition to finish. Cancel superseded requests and discard late results.
Group matches by artist, album and track with independent **Show more**
actions. Apply permissions before counts and pagination. Offer **Clear
filters** for no matches and **Retry** for failed requests.

Use the management session to call the same core operations as Subsonic
`getArtists`, `getArtist`, `getAlbum`, `search3`, `getCoverArt` and `stream`.
Show live results and a **Preview** button per track. Offer original audio
or a supported server transcode with a bitrate choice. Display the actual
output, e.g. “FLAC → MP3 · 192 kbps”. On unsupported browser audio offer
a transcode if available. On a busy encoder offer retry. Never embed player
credentials in the page.

## v0.2 — Federation

Use **Peers**, **Grants** and **Cache** tabs. Follow the
[federation protocol](federation-protocol.md) for all network decisions.

### Peers and invitations

- Give each peer a compact card with its local name, key fingerprint,
  measured ping round trip, last contact, last completed sync and library
  counts in each direction. Show “Connecting”, “Syncing”, “Current”,
  “Behind”, “Offline” or “Access revoked”. Expand for per-library progress,
  errors, **Check now** and **Retry sync**. Show old latency as stale.
  During an outage keep indexed results and flag playback as unavailable.
- **Create invitation** opens a 560 px dialog. Select at least one owned
  library. List the name, size and **Allow bounded audio caching** switch
  for each, off by default. Display the server address and 15-minute
  expiry. After creation show **Copy invitation** once, a countdown and
  **Cancel invitation**. Explain that anyone with the token can claim it.
  Closing clears the text. List pending offers with expiry and cancellation.
- **Accept invitation** takes a pasted token. Decode and validate before
  dialing. Show the issuer address, fingerprint, expiry, offered libraries
  and policies. Prompt the admin to verify the sender and address. Offer
  **Share back** with the same owned-library controls, initially empty.
  Review both directions before **Connect**. Distinguish expired, used,
  invalid, unreachable and identity mismatch. Resolve uncertain delivery
  with **Check connection**. Never silently replace a pinned key.
- After acceptance show initial sync and a link to **Assign local access**.
  New peer libraries start with no listener grants. If the peer address
  needs approval for outgoing connections, show that action to the admin.

### Directional grants and cache

Write each direction in words, e.g. **You share with Yuki** and **Yuki
shares with you**. Each row lists one library, caching policy and status.
Edit only outgoing grants. For incoming libraries show local assignments
and the owner’s policy. Keep remote rows out of every share picker.

**Stop sharing** names the library and peer and leaves the other direction
intact. **Disconnect** lists both directions and affected cache usage.
Confirm before applying locally. Show notification failure separately
from local completion. Hide revoked content, stop affected previews and
leave unavailable references in playlists.

**Cache** shows bytes used against the instance limit, complete files and
partial ranges per peer and library. A zero limit disables retention.
Offer **Clear cached audio** per scope with reclaimable bytes and a
separate action to lower the limit. Explain that cached playback still
needs the owner online. Distinguish “Owner disallows caching”, “Cache
disabled here” and “Cannot verify access”. Clearing bytes keeps grants
and catalog entries.

## v0.3 — Managed libraries

### Library settings and upload

Add **Managed** to the library form. Show writable destination, inbox,
layout template and a live sample path. Validate collisions and containment
on the server. Keep tag writing, external lookups, fingerprint submission
and automatic acceptance off until explicitly enabled. Explain what data
leaves the server. Manual import works without the metadata worker.

Grant **Curate** per managed library. Curators can upload, review and
correct assigned material. **Delete originals** is a separate unchecked
permission with its own confirmation. Hide server settings and unrelated
jobs. External and peer libraries cannot receive uploads.

**Upload** requires a destination. Offer a dropzone and keyboard-accessible
file picker. List relative names, sizes, validation errors and per-file
transfer progress. Group files into an import job. Retry failed transfers
by file ID. Explain that leaving interrupts unfinished browser transfers.
Only acknowledged files enter the server queue.

### Inbox and review

List the library, uploader, group name, track count, age and next action.
Filter by uploading, queued, inspecting, matching, needs review, applying,
published, skipped or failed. Check file hashes before external lookups.
Allow splitting a mixed folder or reviewing a single track. If the worker
fails, offer **Retry matching**, **Edit manually** and **Import as-is**.

Open a group at a stable job URL. Keep the decision bar visible above the
player. On wide screens use a 256 px candidate list and two equal comparison
columns. At smaller widths put the candidate picker above the comparison.
Below 768 px stack original and proposed values together for each field.

```text
Candidates              Original tags             Proposed release
1978 LP     0.08        Pacific                   Pacific
1990 CD     0.13        Artist unknown            Studio ensemble
                        1978                      1990   Changed
File                    Original                  Map to
01.flac                 01 Opening       3:46     1.01 Opening       +0:01
02.flac                 02 Night train   4:08     Unmapped           Choose
```

1. Rank candidates by increasing beets distance. Label it “Lower is a
   closer match”. Show edition, country, year, medium, release ID,
   recommendation and missing or extra tracks. Never show a percentage.
   Keep the source column fixed when switching candidates.
2. Compare title, credits, date, disc, track, recording ID and destination
   path. Mark changed, added and removed values in words. **Changes only**
   hides equal fields. **Preview** plays the staged input for the curator.
   Use one mapping selector per file with proposed disc, track, title and
   signed duration difference. Flag repeated targets. Require explicit
   resolution of unmatched inputs and acknowledgement of missing tracks.
3. **Edit manually** starts from the selected proposal or original tags.
   Allow per-field restore, reordering and credit edits. Save a versioned
   draft on the server and warn before replacing edits. Keep original
   values and the worker suggestion available. **Import as-is** uses
   original tags. **Skip** keeps originals and records the decision.
4. For a duplicate show the existing and incoming versions side by side
   with hash match, edition, codec, bitrate, duration and preview. Offer
   **Keep both sources**, **Prefer existing**, **Prefer incoming** or
   **Skip incoming**. Preference changes playback order while preserving
   both sources. Different releases can remain separate. Resolve path
   conflicts before applying. No match or preference deletes a file.
5. **Apply import** summarizes files, metadata changes, tag writes,
   destination and duplicate decisions. Submit the job ID and decision
   revision once. Show durable steps for source recheck, staging, placement
   and publication. On restart load the last confirmed step. **Retry import**
   reconciles staged and placed files under the same job ID before resuming.
   If a source changed, return it to review. A completed retry links to
   the existing release. Publish to search and peers only after completion.

## Acceptance checks

- Complete setup, a scan, account restriction, mixed-script search and
  direct and transcoded preview using only the keyboard. Repeat at 320 px
  with reduced motion. Unmount a library mid-scan and verify recovery.
- Connect two servers with a one-way offer. Add a return grant, seek in
  a cached track, disconnect the network and then revoke one direction.
  Verify the other direction and playlist references survive.
- Review two editions, resolve a duplicate and interrupt import after
  placement. Reload as the assigned curator and retry. Verify one published
  release, intact originals and no access from an unrelated account.
