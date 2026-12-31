# Federation between friends

The v0.2 design assumes a few independently administered servers that can
reach one another over HTTP(S). Each owner stores their own collection.
The home server is the only server a player signs in to or contacts.

## Trust and access

A connection allows two admins to grant access independently. Sharing is
explicit, scoped to libraries and limited to direct peers. A server may
offer its own libraries to several friends. Receiving a library grants no
right to publish it to another peer.

For example, A shares 100 GB of rap with B and C. B shares 200 GB of
Japanese music with A. C shares 50 GB of jazz with A. Assuming full local
access and distinct collections, A can browse 350 GB, B can browse 300 GB
and C can browse 150 GB. B and C have no relationship through A.

1. The inviting admin selects libraries and creates a short-lived, single-use
   invitation. The issuer stores the grants and expiry.
2. The other admin accepts the invitation and optionally shares libraries
   in return. Both instances retain the peer identity independently of its URL.
3. On each request the origin authenticates the peer and checks its grant.
   The home server also checks the listener's local permissions.
4. Either admin can remove the connection. The origin stops serving revoked
   content and the home server invalidates affected catalog and cache access
   when it learns of the change.

Use HTTPS across the public internet. Plain HTTP is an option inside an
already protected network. The exact peer authentication and invitation
exchange still need a protocol design. Keep listener credentials, favorites,
playlists and playback history on the home instance.

## Catalog sync

Fetch a snapshot of permitted libraries, artists, releases, tracks, credits,
durations, formats and available identifiers. Keep an origin-scoped mapping
to stable local IDs. Fetch artwork on demand through the home server.

Follow the snapshot with cursor-based changes covering additions, updates,
deletions and access changes. Commit each batch with its cursor so interrupted
sync can resume safely. Allow replay and refresh the snapshot if a cursor
expires. Search and browsing read the local index without contacting peers.

## Playback and failures

```mermaid
sequenceDiagram
    participant P as Player
    participant H as Home server
    participant O as Origin server
    P->>H: Search
    H-->>P: Local and shared results
    P->>H: Play or seek
    H->>H: Check listener access and resolve source
    H->>O: Request range on cache miss
    O->>O: Check peer and library grant
    O-->>H: Audio bytes
    H-->>P: Forward bytes as they arrive
```

- Propagate cancellation and backpressure. Keep origin URLs and credentials
  out of client responses and redirects.
- Make the disk cache optional, bounded and configurable down to zero.
  Respect the owner's caching policy. Track source versions and complete
  ranges so a partial download cannot masquerade as a full file.
- Preserve playlist entries and favorites during an outage. Surface temporary
  unavailability where the client supports it and retry after recovery.
- Proposed conservative default for v0.2 — require a valid origin grant for
  cached playback. If the grant cannot be verified, mark playback unavailable.
  Decide how to bound revocation delay before supporting offline cache use.

Permanent replication, pooled storage, torrent distribution and onward
sharing of cached audio fall outside the small-group use case.

## Connectivity deferred

Start with reachable URLs. Friends behind NAT can connect their servers
through an existing private network such as [Warren](https://github.com/slopworks-org/warren).
Warren's documented shared-LAN path is direct. Its blind UDP relay carries
encrypted traffic when peers use the fallback path. Account for relay
bandwidth when streaming between homes.

If setup proves difficult, evaluate [iroh](https://docs.rs/iroh/latest/iroh/)
for embedded QUIC connections, hole punching and relay fallback. Test two
real CGNAT networks, blocked UDP, seeking, reconnects and relay traffic
before choosing a transport. A self-hosted relay is an option to evaluate.
The first federation release assumes no built-in NAT traversal or central
Butyrka service.
