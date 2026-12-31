import type { CachePolicy, CacheStats, CacheUsage, InboundGrant, PeerDetails, Shelf } from './api'
import { isRemote } from './state.svelte'

export function ownedLibraries(libraries: Shelf[], instance: string) {
  return libraries.filter(lib => !isRemote(lib) && lib.owner_instance_id === instance)
}

export function activeGrants(details: PeerDetails): PeerDetails {
  return {
    peer: details.peer,
    inbound_grants: details.inbound_grants.filter(g => g.status === 'active'),
    outbound_grants: details.outbound_grants.filter(g => g.status === 'active')
  }
}

export function cachePolicy(policy: CachePolicy) {
  return policy === 'bounded' ? 'Bounded audio caching' : 'Owner disallows caching'
}

export function syncStatus(grant: InboundGrant) {
  return grant.last_error ? 'Sync failed' : grant.last_synced_at ? 'Current' : 'Awaiting sync'
}

export function peerUsage(stats: CacheStats, connection: string): CacheUsage {
  const total = { used_bytes: 0, complete_entries: 0, partial_entries: 0 }
  for (const grant of stats.grants) {
    if (grant.connection_id !== connection) continue
    total.used_bytes += grant.used_bytes
    total.complete_entries += grant.complete_entries
    total.partial_entries += grant.partial_entries
  }
  return total
}
