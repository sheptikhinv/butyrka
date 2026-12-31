<script lang="ts">
  import { tick, untrack } from 'svelte'
  import { api, ApiError, message, type CreatedInvitation, type FederationStatus, type InvitationPreview,
    type OfferInput, type Peer, type PeerDetails, type Shelf } from '../lib/api'
  import { duration, timestamp } from '../lib/format'
  import { cachePolicy, syncStatus } from '../lib/federation'
  import CopyButton from './CopyButton.svelte'
  import Dialog from './Dialog.svelte'
  import LibraryOffers from './LibraryOffers.svelte'

  let { mode, status, owned, peers, now, refresh, close }: {
    mode: 'create' | 'accept'; status: FederationStatus; owned: Shelf[]; peers: PeerDetails[]
    now: number; refresh: () => Promise<void>; close: () => void
  } = $props()
  let address = $state(untrack(() => status.public_url || location.origin))
  let offers = $state<OfferInput[]>([])
  let created = $state<CreatedInvitation>()
  let token = $state('')
  let preview = $state<InvitationPreview>()
  let connected = $state<Peer>()
  let busy = $state(false)
  let verified = $state(false)
  let uncertain = $state(false)
  let error = $state('')
  let feedback = $state<HTMLParagraphElement>()
  const pasted = $derived(mode === 'accept' && !preview)
  const expires = $derived((created?.invitation.expires_at ?? preview?.expires_at ?? 0) * 1000)
  const expired = $derived(now >= expires)
  const incoming = $derived(peers.find(p => p.peer.connection_id === connected?.connection_id)?.inbound_grants)
  const known = $derived(peers.find(p => p.peer.peer_instance_id === preview?.issuer.instance_id && p.peer.status === 'active'))
  const mismatch = $derived(peers.some(p => p.peer.peer_instance_id === preview?.issuer.instance_id &&
    p.peer.public_key_b64 !== preview?.issuer.public_key))

  function dismiss() {
    created = preview = undefined
    token = ''
    close()
  }
  async function run(action: () => Promise<void>) {
    if (busy) return
    busy = true
    error = ''
    try { await action() }
    catch (e) {
      error = message(e)
      if (preview && e instanceof ApiError) {
        uncertain = e.status === 0 || e.status >= 500 || e.message.includes('invite_used')
        if (e.message.includes('invite_used')) error = 'This invitation has already been used.'
        else if (e.message.includes('invite_cancelled')) error = 'The issuer cancelled this invitation.'
        else if (e.message.includes('invite_expired')) error = 'This invitation has expired.'
        else if (e.message.includes('invalid_invite')) error = 'The issuer rejected this invitation as invalid.'
        else if (e.status === 401) error = 'Identity mismatch. The issuer signature could not be verified.'
        else if (e.status === 503) error = 'Cannot reach the issuer. Check the server address and connection.'
      }
      await tick()
      feedback?.focus()
    } finally { busy = false }
  }
  async function submit() {
    if (mode === 'create') {
      if (!offers.length) return
      created = await api.createInvitation({ base_url: address.trim(), ttl_secs: 900, offers })
      await refresh()
    } else if (!preview) {
      token = token.trim()
      preview = await api.previewInvitation(token)
    } else if (!expired && verified && !known && !mismatch) {
      const result = await api.acceptInvitation({ token, base_url: address.trim(), reciprocal: offers })
      connected = result.peer
      token = ''
      await refresh()
    }
  }
  async function checkConnection() {
    const { peers } = await api.listPeers()
    const match = peers.find(p => p.peer.connection_id === preview?.invite_id && p.peer.status === 'active')
    if (!match) throw new Error('No connection recorded here. Ask the issuer to check whether the invitation was used.')
    if (match.peer.public_key_b64 !== preview?.issuer.public_key || match.peer.peer_instance_id !== preview.issuer.instance_id) {
      throw new Error('Identity mismatch. Verify the fingerprint with the issuer.')
    }
    await api.pingPeer(match.peer.connection_id)
    connected = match.peer
    token = ''
    await refresh()
  }
  async function cancel() {
    if (!created) return
    await api.cancelInvitation(created.invitation.invite_id)
    dismiss()
    await refresh()
  }
</script>

<Dialog wide title={connected ? 'Connected to ' + connected.peer_name : mode === 'create' ? 'Create invitation' : 'Accept invitation'}
  close={dismiss} {busy}>
  <div class="stack">
    {#if connected}
      <p>New peer libraries start with no listener access. Choose who can listen on this server.</p>
      <h3>Initial sync</h3>
      <div class="list">
        {#each incoming ?? [] as grant}
          <div class="item between">
            <div><strong>{grant.library_name}</strong><p>{syncStatus(grant)}</p>
              {#if grant.last_error}<p class="error">{grant.last_error}</p>{/if}
            </div>
            <a class="button" href={'/libraries?access='+grant.local_library_id}>Assign local access</a>
          </div>
        {:else}
          <p class="item">Waiting for library details. <a href="/libraries?access=all">Assign local access</a></p>
        {/each}
      </div>
      <div class="actions"><button onclick={dismiss}>Done</button></div>
    {:else if created}
      {#if expired}<p role="status">This invitation has expired.</p>
      {:else}
        <p>Anyone with this invitation can claim it once. Send it privately. Closing this dialog clears the token.</p>
        <label>Invitation token
          <textarea rows="4" readonly value={created.token} onclick={e => e.currentTarget.select()}></textarea>
        </label>
        <div class="between">
          <span class="data">Expires in {duration(Math.ceil((expires-now)/1000))}</span>
          <CopyButton label="Copy invitation" value={created.token}/>
        </div>
        <div class="actions"><button class="danger" disabled={busy} onclick={() => run(cancel)}>Cancel invitation</button></div>
      {/if}
    {:else}
      <form onsubmit={e => { e.preventDefault(); void run(submit) }}>
        {#if pasted}
          <label>Invitation token
            <textarea required rows="5" autocomplete="off" spellcheck="false" placeholder="bty1.…" bind:value={token} disabled={busy}></textarea>
          </label>
          <p>This server checks the signature locally. It contacts the issuer only when you connect.</p>
          <div class="actions"><button class="primary" disabled={!token.trim() || busy}>Decode &amp; verify</button></div>
        {:else}
          {#if preview}
            <div>
              <h3>{preview.issuer.name}</h3>
              <code class="block">{preview.issuer.base_url}</code>
              <small>Public key · SHA-256</small>
              <code class="block select-all">{preview.fingerprint_sha256}</code>
              <p>Expires {timestamp(new Date(expires).toISOString(),now)}</p>
            </div>
            <div class="list">
              {#each preview.offers as offer}
                <div class="item between"><strong>{offer.name}</strong><small>{cachePolicy(offer.cache)}</small></div>
              {/each}
            </div>
            {#if expired}<p class="error">This invitation has expired. Ask for a new one.</p>
            {:else if mismatch}<p class="error">Identity mismatch. The key differs from the pinned key for this server.</p>
            {:else if known}<p class="error">Already connected to this server. Manage its libraries in Grants.</p>
            {:else}
              <label class="check"><input type="checkbox" required disabled={busy} bind:checked={verified}/>
                I verified the sender, address and fingerprint with the owner and approve this connection.
              </label>
            {/if}
          {:else}
            <p>Select at least one local library. Anyone with the invitation can claim it once within 15 minutes.</p>
          {/if}
          {#if !preview || (!expired && !known && !mismatch)}
            <label>Your server base URL
              <input type="url" required bind:value={address} disabled={busy}/>
            </label>
            <small>Use an address the other server can reach.{status.allow_insecure_http ? '' : ' HTTPS is required.'}</small>
            <fieldset disabled={busy}>
              <LibraryOffers libraries={owned} bind:offers legend={preview ? 'Share back (optional)' : 'Libraries to share'}/>
            </fieldset>
            {#if preview}
              <p>You receive {preview.offers.map(o => o.name).join(', ')}.
                {offers.length ? 'You share ' + offers.map(o => owned.find(l => l.id === o.library_id)?.name).join(', ') + '.' : 'You share no libraries.'}</p>
            {/if}
          {/if}
          <div class="between">
            {#if preview}
              <button type="button" disabled={busy} onclick={() => {
                preview = undefined; verified = uncertain = false; error = ''; offers = []
              }}>Back</button>
              {#if uncertain}<button type="button" disabled={busy} onclick={() => run(checkConnection)}>Check connection</button>{/if}
              <button class="primary" disabled={busy || expired || !verified || !!known || mismatch}>{busy ? 'Connecting…' : 'Connect'}</button>
            {:else}
              <button class="primary ml-auto" disabled={busy || !offers.length}>Create invitation</button>
            {/if}
          </div>
        {/if}
      </form>
    {/if}
    {#if error}<p class="error" role="alert" tabindex="-1" bind:this={feedback}>{error}</p>{/if}
  </div>
</Dialog>

<style>
  textarea { display:block; margin-top:6px; width:100%; padding:12px; background:var(--surface-base); border:1px solid var(--border-control); border-radius:var(--radius-control); font:var(--type-data); overflow-wrap:anywhere; resize:vertical }
</style>
