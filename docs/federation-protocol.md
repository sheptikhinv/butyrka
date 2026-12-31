# Federation protocol — v0.2

This is the proposed wire contract for [federation between friends](federation.md).
A **home** server handles a listener's requests. An **origin** owns the
library being read. The same two instances can exchange roles. A connection
identifies the pair. Each grant belongs to one origin, one connection and
one library.

## Identity and transport

Generate a UUIDv4 and an [Ed25519](https://www.rfc-editor.org/rfc/rfc8032#section-5.1)
keypair once. Persist them together in the instance settings under `/data`.
Use a maintained library for key generation, signing and strict verification.
Restrict the database, backups and private key to the service account.
Restore the identity with the database. If the key is missing or inconsistent,
disable federation until restored or explicitly reset. A reset requires
new invitations. Never run two live servers with the same identity.

Pin each peer's UUID and 32-byte public key. Display the SHA-256 digest of
the raw public key as lowercase hex for comparison. Store the reachable
base URL separately. A URL change requires admin approval and a successful
signed ping with the pinned identity. Reject self-connections, conflicting
keys and a second active connection to the same instance.

- Use HTTPS with certificate and hostname verification. Allow HTTP only
  when an admin explicitly configures a protected network that authenticates
  endpoints and protects traffic. Request signatures alone leave responses
  and invitation secrets exposed on an unprotected connection.
- Accept an absolute origin URL with scheme, host and optional port only.
  Reject user information, paths beyond `/`, queries, fragments and redirects.
  Require admin approval before contacting a supplied address, including
  a reciprocal address. Check all resolved addresses against the configured
  network policy on each connection and connect to a checked address.
  Deny loopback, link-local, metadata services, unspecified and multicast
  destinations. Allow private networks only by explicit subnet and port.
  Apply the same rules to IPv4-mapped IPv6 addresses. See the
  [OWASP guidance on outbound requests](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html).
- Mount every route below at `/api/federation/v1`. Accept UTF-8
  `application/json` objects for POST and no body for GET. Disable content
  coding. Reject duplicate JSON keys, unknown enum values and malformed
  required fields. Ignore additional response fields. Limit POST bodies
  to 64 KiB before parsing. Use `Cache-Control: no-store` on all responses.
  The optional application audio cache has its own rules below.
- Encode binary fields as unpadded [base64url](https://www.rfc-editor.org/rfc/rfc4648#section-5).
  Use lowercase hyphenated UUIDs for instance, invitation, connection and
  grant IDs. Catalog IDs and source versions are opaque ASCII strings
  matching `[A-Za-z0-9_-]{1,128}`. Never reuse a catalog ID for a different
  object of the same kind. Use whole Unix seconds for times, unsigned
  decimal strings for cursors and integer JSON numbers for counts and sizes.
  All decimal forms omit leading zeros except `0`.

## Request authentication

Sign every request, including invitation acceptance. Send exactly one of
each header below. Reject missing or duplicate values.

| Header | Value |
| --- | --- |
| `X-Butyrka-Instance-Id` | Sender UUID |
| `X-Butyrka-Connection-Id` | Invitation UUID, retained for the life of this connection |
| `X-Butyrka-Timestamp` | Sender time in Unix seconds |
| `X-Butyrka-Nonce` | 16 fresh random bytes, base64url |
| `X-Butyrka-Signature` | 64-byte Ed25519 signature, base64url |

Join the following ten lines with a single LF byte, without a final LF.
Replace each bracketed field with its value. Sign the resulting UTF-8
bytes directly with Ed25519.

```text
butyrka-request-v1
<sender UUID>
<recipient UUID>
<connection UUID>
<uppercase method>
<path and query>
<timestamp>
<nonce>
<range or ->
<lowercase hex SHA-256 of body bytes>
```

The recipient supplies its own UUID. Include the full path starting with
`/api/federation/v1/` and the literal query in transmitted order, without
scheme, authority or fragment. Use the exact route spellings below. Reject
escaped path segments, dot segments, duplicate slashes, trailing slashes,
extra parameters and reordered query keys. Reverse proxies must preserve
the request target. Use the exact single `Range` value defined below or
a literal hyphen when absent. Reject `Range` elsewhere. Hash the transmitted
body before JSON decoding. For GET the last line is
`e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`.

For example, B requests the first 500 change groups after cursor 42
from A. The fixed nonce and timestamp are for fixtures only.

```text
butyrka-request-v1
bb000000-0000-4000-8000-000000000002
aa000000-0000-4000-8000-000000000001
aa100000-0000-4000-8000-000000000001
GET
/api/federation/v1/libraries/rap/changes?since=42&limit=500
1800000010
AAECAwQFBgcICQoLDA0ODw
-
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
```

Verify requests in this order.

1. Find the connection by sender and connection ID. Use the pinned sender
   key, except for the first acceptance described below. Require an absolute
   clock difference of at most 60 seconds.
2. Verify the signature and atomically insert `(sender, connection, nonce)`
   into a replay table shared by all request handlers. Keep the entry
   through `timestamp + 60`, including across restarts. A future timestamp
   can require 120 seconds of retention. Reject a duplicate even if the
   original request failed after authentication. Fail closed if storage
   is unavailable. Rate-limit before verification and never evict a live
   nonce to make space. See [replay considerations](https://www.rfc-editor.org/rfc/rfc9421#section-7.2.2).
3. Check current connection state and grants before serving any resource.
   A retry always uses a new nonce and signature. A valid signature alone
   cannot restore a revoked connection.

For successful acceptance and ping, also require a response header
`X-Butyrka-Signature`. Sign these seven lines by the same joining rule.
This proves possession of the expected responding key and binds the
answer to one request. Verify before applying the response.

```text
butyrka-response-v1
<responder UUID>
<request sender UUID>
<connection UUID>
<request nonce>
200
<lowercase hex SHA-256 of response body bytes>
```

## Invitations and handshake

An admin on A chooses one or more locally owned libraries. Create a fresh
invitation UUID, a 32-byte random secret and a 15-minute expiry. Allocate
a new grant UUID for each offer. The token is one ASCII string.

```text
bty1.<base64url(payload bytes)>.<base64url(secret)>.<base64url(signature)>
```

Sign the ASCII string consisting of the first three components, including
the two dots. The payload is a UTF-8 JSON object. The example uses a
placeholder for the public key.

```json
{
  "invite_id": "aa100000-0000-4000-8000-000000000001",
  "issuer": {
    "instance_id": "aa000000-0000-4000-8000-000000000001",
    "name": "Home archive",
    "base_url": "https://a.example",
    "public_key": "<base64url of 32 bytes>"
  },
  "expires_at": 1800000900,
  "offers": [
    {
      "grant_id": "aa200000-0000-4000-8000-000000000001",
      "library_id": "rap",
      "name": "Rap",
      "cache": "deny"
    }
  ]
}
```

`cache` is either `deny` or `bounded`. Both require online authorization.
Use this grant shape throughout. Limit each direction to 64 distinct
libraries. Store the exact offer, expiry, SHA-256 of the secret and state
on A. Return the token once. Never log the token, POST body, signatures
or secret. Exchange it privately. Anyone who has it can accept. The
embedded key cannot establish who sent the token. Verify the issuer and
fingerprint over a trusted channel before sending the secret.

### POST /api/federation/v1/invites/accept

B checks token structure, signature, expiry, issuer and destination policy.
Its admin can choose zero or more locally owned libraries to share back.
Persist the pending identity, invitation ID and reciprocal choices before
sending the signed request. Use the invitation ID as the connection ID.

```json
{
  "invite_id": "aa100000-0000-4000-8000-000000000001",
  "secret": "<base64url of 32 bytes>",
  "peer": {
    "instance_id": "bb000000-0000-4000-8000-000000000002",
    "name": "Yuki",
    "base_url": "https://b.example",
    "public_key": "<base64url of 32 bytes>"
  },
  "reciprocal": []
}
```

1. A requires matching header and body IDs. Verify with the supplied peer
   key and compare the secret digest in constant time. Check any existing
   pin. Do not fetch the supplied URL during acceptance.
2. In one transaction require an unused, uncancelled invitation with
   `now < expires_at`. Recheck ownership and policy. Cancel a stale offer
   instead of substituting libraries. Consume the invitation, pin B, create
   the connection, activate A's stored grants and record B's announced
   grants as pending verification. Concurrent claims yield one winner.
3. Return a signed `200` with the ping body below. B verifies A's signature
   with the invitation key and checks both IDs and the offered grants.
   In one transaction pin A, activate the connection and commit B's chosen
   outbound grants. A confirms them with a ping to B once the address is
   approved. Neither side automatically grants local listeners access.
4. If the response is lost, B sends a fresh signed ping with the pending
   connection ID. A successful pinned response proves A committed this
   connection. Finish once using the pending choices and current grants.
   If a cancelled or abandoned pending connection later proves active,
   disconnect it without publishing the reciprocal choices.
   If A never committed, retry acceptance while the token is valid. A
   timeout leaves the pending state intact. A consumed token can never
   create a second connection. Discard the secret after success or expiry.
   Keep its digest on A while reporting consumed or expired state.

## Grants and discovery

### GET /api/federation/v1/ping

Return `200` for an active connection, including one with no outbound
grants. A response from A to B lists only what A currently shares with B.

```json
{
  "instance_id": "aa000000-0000-4000-8000-000000000001",
  "connection_id": "aa100000-0000-4000-8000-000000000001",
  "name": "Home archive",
  "grant_revision": "3",
  "libraries": [
    {
      "grant_id": "aa200000-0000-4000-8000-000000000001",
      "library_id": "rap",
      "name": "Rap",
      "cache": "deny",
      "cursor": "42"
    }
  ]
}
```

Measure latency locally. Ping on connection, on recovery and every 30
seconds while connected. Back off transient failures with jitter up to
5 minutes. Allow a manual retry. Serialize reconciliation per connection.
`grant_revision` increases on every outbound set or policy change. Ignore
older revisions. A cursor can advance without a revision change.

Treat the list as authoritative for this direction. A missing grant removes
access immediately. A new library or replacement grant starts a snapshot.
Use a fresh grant ID on regrant or policy change. Invalidate the old one
first. Apply withdrawals before additions. Never let a delayed response
revive a retired ID. Retain the origin and local mapping for unavailable
references. A grant change is observable even when no catalog row changed.

## Catalog sync

Only export published, locally owned rows with local sources. Scope all
references, including credits and artwork, to the requested library.
Assign library-specific export IDs for shared objects when needed. Use
`(origin UUID, kind, remote ID)` to map to stable home IDs. Attach the
library and current grant to every imported source. Reuse mappings across
snapshots. Keep separate releases and different origins distinct.

### GET /api/federation/v1/libraries/{id}/snapshot

Return a single `200` JSON snapshot. Read the library, records and high
water cursor from the same database snapshot. Stream the records array
incrementally. A grant check precedes the read. Cancel on withdrawal.

```json
{
  "library_id": "rap",
  "grant_id": "aa200000-0000-4000-8000-000000000001",
  "cursor": "42",
  "records": [
    {"kind": "artist", "id": "a1", "name": "North"},
    {"kind": "artwork", "id": "c1", "mime": "image/jpeg"},
    {
      "kind": "release", "id": "r1", "title": "Night train",
      "credits": [{"artist_id": "a1", "name": "North", "role": "artist"}],
      "year": 1998, "artwork_id": "c1", "musicbrainz_release_id": null
    },
    {
      "kind": "track", "id": "t1", "title": "Platform",
      "release_id": "r1", "disc": 1, "number": 2,
      "credits": [{"artist_id": "a1", "name": "North", "role": "artist"}],
      "duration_ms": 248000, "genre": "Rap", "artwork_id": "c1",
      "musicbrainz_recording_id": null, "available": true,
      "source": {
        "version": "v7", "codec": "flac", "mime": "audio/flac",
        "bitrate_kbps": 854, "size_bytes": 26474000
      }
    }
  ]
}
```

The example defines the four record shapes. Preserve credit order. Allow
null for unknown year, artwork, external IDs, release, disc, track number,
genre, duration and bitrate. Use an empty array for unknown credits.
Expose the primary source only. Keep its description when temporarily
unavailable. Change the version whenever the selected bytes change,
including tag writes. Never reuse a version for different bytes of a track.

Stage the stream outside the visible index. Validate unique IDs, references,
types and the complete JSON document. Recheck the active grant and swap
the staged generation, search entries and cursor atomically. Keep the
previous authorized generation on interruption. Tombstone missing objects
while preserving user references. Then request changes after the captured
cursor, including changes made during transfer.

### GET /api/federation/v1/libraries/{id}/changes?since={cursor}&limit={n}

Maintain a monotonic unsigned 64-bit sequence per library, starting at
zero. Append a change group in the same commit as each catalog mutation.
Never put ranges of partially committed work behind a cursor. Require both
parameters, with `limit` from 1 to 500 groups. Return `200` in ascending
order, strictly after `since`. This example continues from cursor `42`.

```json
{
  "library_id": "rap",
  "grant_id": "aa200000-0000-4000-8000-000000000001",
  "changes": [
    {
      "cursor": "43",
      "upserts": [{"kind": "artist", "id": "a1", "name": "North Line"}],
      "deletes": [{"kind": "track", "id": "t1"}]
    }
  ],
  "next_cursor": "43",
  "has_more": false
}
```

Upserts replace complete records. Deletes identify kind and ID. Include
dependent changes so references resolve after each group. A group cannot
both replace and delete the same object. The next cursor is the last
returned sequence or the input cursor for an empty batch. Repeat while
`has_more` is true. Do not jump to the latest ping cursor.

Commit the ordered batch, search updates and cursor together only if
the stored cursor still equals `since` and the grant ID is current.
Discard duplicate or stale responses. Invalidate changed source versions
and deleted resources in the same commit. A cursor below the retained
floor or ahead of the current sequence returns `410 cursor_expired`.
Fetch a new snapshot. Check the grant before revealing cursor status.
A revoked grant returns `403 grant_revoked` even with an expired cursor.

## Artwork and playback

The home server resolves a local ID, checks the listener and current
library access, then signs its own request. Check direct ID requests as
strictly as browse results. At the origin resolve IDs through current
outbound grants. Never follow an imported source or serve cached peer
bytes through a federation endpoint. Return the same `404 not_found` for
unknown and inaccessible track or artwork IDs.

### GET /api/federation/v1/artwork/{id}

Require a visible reference to the artwork in a granted library. Return
`200` with `Content-Type` of `image/jpeg`, `image/png` or `image/webp`,
`Content-Length` and the image bytes. Fetch on demand. Validate type and
size before displaying. Use a home placeholder on failure. Do not retain
peer artwork between requests in v0.2.

### GET /api/federation/v1/tracks/{id}/stream

Serve the current original representation. Support one byte range in
the form `bytes=start-end`, `bytes=start-` or `bytes=-length`. Use decimal
integers with a positive suffix length. Reject malformed or multiple ranges
with `400 invalid_range`. Follow [HTTP range semantics](https://www.rfc-editor.org/rfc/rfc9110#section-14)
for clipping and inclusive end offsets.

| Request | Response |
| --- | --- |
| No range | `200` with the whole representation |
| Satisfiable range | `206` with `Content-Range: bytes start-end/total` |
| No satisfiable bytes | `416` with `Content-Range: bytes */total` |

For `200` and `206`, send the audio MIME type, exact response length,
`Accept-Ranges: bytes`, current `X-Butyrka-Grant-Id` and these matching
version headers for a source such as `v7`.

```http
X-Butyrka-Source-Version: v7
ETag: "v7"
```

Open a stable source for the response. Abort if the source changes during
the read. The home server verifies grant, version, lengths and range
before forwarding. On a mismatched version discard old ranges, refresh
metadata and retry once against the new version. Never concatenate bytes
across versions. On a truncated response terminate the downstream read.

Use bounded buffers and propagate backpressure and disconnects. Transcode
at home when needed. A seek in transcoded output must not become the same
byte offset in the original. Never persist remote transcodes in v0.2.

Build the Subsonic response locally. Forward only validated media bytes,
type, length and applicable range headers. Generate local URLs, IDs and
errors. Strip upstream headers, redirects, paths and diagnostics. Keep
origin addresses, invitation data, credentials and signatures out of
player responses. Do not send listener credentials, IP forwarding headers,
favorites, playlists or history to the origin.

### POST /api/federation/v1/grants/check

Before **each** cached playback or seek, send one to 64 checks. Each
describes a specific cached source. This request checks a single track.

```json
{
  "checks": [{
    "library_id": "rap",
    "grant_id": "aa200000-0000-4000-8000-000000000002",
    "track_id": "t1",
    "source_version": "v7"
  }]
}
```

Return `200` with exactly one result per item in input order. The example
assumes a replacement grant that permits caching.

```json
{
  "results": [{"status": "allowed", "size_bytes": 26474000}]
}
```

| Status | Origin condition and home action |
| --- | --- |
| `allowed` | Active matching grant, bounded caching, available local track in that library and matching version. Require matching total size before reading. |
| `denied` | Grant absent, replaced or caching forbidden. Block cached reads, invalidate that grant's cache and reconcile with ping. |
| `stale` | Grant valid but track removed, moved or changed. Invalidate this track and refresh metadata. |
| `unavailable` | Grant valid but source temporarily unreadable. Keep references and fail playback. |

Only `allowed` includes `size_bytes`. Check the grant before revealing
track state. A result authorizes only the live request that triggered it.
Never save positive answers for later requests or use ping as a substitute.
Reject an incomplete, malformed or timed-out reply. Recheck local access
and the current grant before serving bytes. On network failure, return
temporary unavailability even for a complete file. A cache miss can use
the authenticated stream endpoint directly. It checks access itself.

### Bounded cache

- Default to zero bytes. Retain audio only if the local limit is positive
  and the current grant permits `bounded`. With `deny` use transient
  stream buffers only. Keep the cache separate from originals.
- Key entries by origin, grant, library, track and source version. Record
  total length and durable half-open byte intervals. For example,
  `bytes 100-199/1000` contributes `[100,200)`. Write and flush the bytes
  before recording coverage. Discard unconfirmed writes on interruption.
  Merge adjacent and overlapping intervals. A file is complete only when
  their union equals `[0,total)`. Sparse file length proves nothing.
- Serve a verified hit only if confirmed intervals cover the entire
  requested span. Otherwise fetch that span from the origin. Reserve
  space for pending writes. Evict least recently used unpinned entries
  before exceeding the cap. Bypass caching if space cannot be reserved.
  Lowering the limit stops new writes until usage fits. At zero, invalidate
  all entries and reclaim disk space.
- Check grant and version again when committing a fill. Retire access
  transactionally before asynchronous deletion. A late write cannot
  recreate a retired entry. Local account revocation stops that account's
  reads without changing another listener's grants.

## Revocation

### POST /api/federation/v1/peers/revoke

The sender first commits its local decision. Send a best-effort signed
notification to shorten the delay before the other server learns of it.
The signed connection ID scopes both forms.

```json
{
  "scope": "grants",
  "grant_revision": "4",
  "grant_ids": ["aa200000-0000-4000-8000-000000000001"]
}
```

For `grants`, retire only the listed grants previously issued **by the
sender**. Leave the opposite direction intact. Schedule ping for the full
current set. Never advance the last reconciled revision from a partial
notification. For `{"scope":"connection"}`, retire both directions.
Either admin can disconnect. Return `204` with no body for success or a
repeat against a known retired ID. Keep a tombstone with the old peer key
and connection ID for authenticated repeats. A new invitation always has
a different ID. A late notification cannot remove the new connection.

At the origin stop authorizing new reads as soon as the withdrawal
commits. Cancel active streams and sync jobs. On confirmed revocation
at home, atomically block affected reads and hide catalog rows from
search, browse, counts and direct lookup. Cancel active reads, transcodes
and sync work, then purge affected cache entries. Keep unavailable
playlist and favorite references. Never relabel a peer source as local.

Notification delivery is optional. Reconcile on ping and on access errors.
A transport failure leaves the last index available to authorized local
users with an offline indication. It never authorizes playback. For a
long cached response, repeat the grant check at least every 30 seconds
from the start of the previous check, using a monotonic clock. Set a
5-second timeout per check. Pause output at the 30-second deadline until
revalidated and abort on failure.
A new seek always checks immediately. A missed notification can therefore
leave up to 30 seconds of already authorized cached output in flight.
Revocation cannot recall delivered bytes or force a dishonest peer to
delete copies.

## Errors and interoperability checks

Return errors as JSON, for example
`{"error":{"code":"cursor_expired"}}`. Do not include internal error
strings. After response bytes have started, abort the stream on failure.

| HTTP status | Codes and recovery |
| --- | --- |
| 400, 413, 415 | `invalid_request`, `invalid_range`, `body_too_large`, `unsupported_media_type`. Correct the request. |
| 401 | `invalid_signature`, `clock_skew`, `replay`, `invalid_invite`. Check identity and clocks. Never replace a key automatically. |
| 403 | `grant_revoked` or `connection_revoked`. Block the affected scope immediately. |
| 404 | `not_found`. Reconcile grants and catalog before retrying. |
| 409 | `identity_conflict` or `invite_used`. Check the pending connection. |
| 410 | `invite_expired`, `invite_cancelled` or `cursor_expired`. Replace the invitation or snapshot. |
| 416 | `range_unsatisfiable`. Refresh the known length. |
| 429, 503 | `rate_limited` or `unavailable`. Honor `Retry-After` in seconds if present. |

Verify a known retired connection's signature before returning
`connection_revoked`. Treat unknown identities as unauthenticated.
For acceptance, return invitation state errors only after verifying the
secret and signature.

- Exchange requests across two independent implementations. Change the
  recipient, query, range or a JSON byte after signing and require rejection.
  Replay a nonce concurrently and across a restart. Test ±60 and ±61 seconds.
- Race two acceptances and drop the winning response. Recover by ping.
  Verify zero reciprocal grants and a later independent return grant.
- Change a track during snapshot transfer, replay a batch and expire its
  cursor. Verify stable local IDs, one visible generation and no missed edits.
- Seek across a gap, truncate a download and replace a source mid-fill.
  Verify that no partial file becomes complete. Test a zero budget.
- Block notifications, revoke during cached playback and reconnect with
  a new invitation. Check the old grant, old notification and direct IDs.
  Confirm that a third peer cannot discover or play imported material and
  that no player response contains an origin URL or credential.
