<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { api, message, type Account, type Grant } from '../lib/api'
  import { app, sourceName } from '../lib/state.svelte'
  import LibrarySpine from './LibrarySpine.svelte'
  type Rights = Pick<Grant,'can_curate'|'can_delete_originals'>
  type Matrix = Record<string, Record<string, Rights>>
  const grantsByUser = (grants:Grant[]) => Object.fromEntries(grants.map(g => [g.user_id, {
    can_curate:g.can_curate, can_delete_originals:g.can_delete_originals
  }]))
  const same = (a?:Rights,b?:Rights) => a?.can_curate === b?.can_curate && a?.can_delete_originals === b?.can_delete_originals
  let accounts = $state<Account[]>([])
  let original = $state<Matrix>({})
  let draft = $state<Matrix>({})
  const access = new URLSearchParams(app.query).get('access')
  let heading: HTMLHeadingElement
  let selected = $state(access ?? '')
  let narrow = $state(false)
  let busy = $state(false)
  let error = $state('')
  let notice = $state('')
  let ready = $state(false)
  const columns = $derived(app.libraries.filter(lib => (!narrow && !access) || lib.id === selected))
  const changes = $derived(app.libraries.filter(lib => accounts.some(({user}) =>
    !same(original[lib.id]?.[user.id], draft[lib.id]?.[user.id]))))
  async function load(keep = false) {
    const pending = new Set(changes.map(change => change.id))
    error = ''
    try {
      const result = await api.users()
      accounts = result.users
      const next: Matrix = {}
      for (const lib of app.libraries) {
        next[lib.id] = grantsByUser(accounts.flatMap(a => a.grants.filter(g => g.library_id === lib.id)))
      }
      original = next
      if (!keep) draft = structuredClone(next)
      else {
        const valid = new Set(accounts.map(a => a.user.id))
        for (const [id, users] of Object.entries(next)) {
          draft[id] = pending.has(id) ? Object.fromEntries(Object.entries(draft[id]).filter(([user]) => valid.has(user))) : users
        }
      }
      if (!app.libraries.some(l => l.id === selected)) selected = app.libraries[0]?.id ?? ''
      ready = true
    } catch (e) { error = message(e) }
  }
  onMount(() => {
    const media = matchMedia('(max-width:767px)')
    const update = () => { narrow = media.matches }
    update()
    media.addEventListener('change', update)
    void load().then(async () => {
      if (!access) return
      await tick()
      heading?.focus()
      heading?.scrollIntoView()
    })
    return () => media.removeEventListener('change', update)
  })
  function toggle(lib:string, id:string, input:HTMLInputElement, permission?:keyof Rights) {
    const rights = draft[lib]
    if (permission === 'can_delete_originals' && input.checked &&
      !confirm('Allow this curator to permanently delete original files from this inbox?')) {
      input.checked = false
      return
    }
    if (permission) rights[id][permission] = input.checked
    else if (input.checked) rights[id] = { can_curate:false, can_delete_originals:false }
    else delete rights[id]
    notice = ''
    app.dirty = !!changes.length
  }
  async function save() {
    if (busy) return
    busy = true
    error = notice = ''
    try {
      const pending = changes
      for (const lib of pending) {
        const { grants } = await api.access(lib.id)
        const before = original[lib.id]
        if (grants.length !== Object.keys(before).length || grants.some(g => !same(before[g.user_id],g))) {
          await load(true)
          error = 'Access changed on the server. Review your selections against the current grants before saving.'
          return
        }
      }
      for (const {id} of pending) {
        const result = await api.saveAccess(id, Object.entries(draft[id]).map(([user_id, rights]) => ({ user_id, ...rights })))
        original[id] = grantsByUser(result.grants)
      }
      notice = 'Access saved.'
    } catch (e) { error = message(e) }
    finally { busy = false; app.dirty = !!changes.length }
  }
</script>

<section class="stack">
  <h2 tabindex="-1" bind:this={heading}>Library access</h2>
  {#if error}<p class="error" role="alert">{error} {#if !ready}<button onclick={() => load()}>Retry</button>{/if}</p>{/if}
  {#if ready}
    {#if narrow || access}
      <label>Library<select bind:value={selected}>{#each app.libraries as lib}<option value={lib.id}>{sourceName(lib)}</option>{/each}</select></label>
    {/if}
    <div class="overflow-auto">
      <table>
        <thead><tr><th>Account</th>{#each columns as lib}<th><LibrarySpine id={lib.id} compact/></th>{/each}</tr></thead>
        <tbody>
          {#each accounts as {user} (user.id)}
            <tr>
              <th scope="row">{user.username}{#if user.role === 'admin'}<small class="block">Admin · inherited</small>{/if}</th>
              {#each columns as lib (lib.id)}
                {const admin = $derived(user.role === 'admin')}
                {const before = $derived(original[lib.id]?.[user.id])}
                {const after = $derived(draft[lib.id]?.[user.id])}
                <td>
                  {const managed = $derived(lib.kind === 'managed' && user.role === 'curator')}
                  <label class="check justify-center">
                    <input type="checkbox" aria-label={user.username+' · '+sourceName(lib)} disabled={admin || busy} checked={admin || !!after}
                      onchange={e => toggle(lib.id,user.id,e.currentTarget)}/>
                    {#if managed}Listen{/if}
                    {#if !admin && !same(before,after)}<small class="text-accent">{!after ? 'Remove' : !before ? 'Add' : 'Changed'}</small>{/if}
                  </label>
                  {#if managed}
                    {#each ['can_curate','can_delete_originals'] as permission}
                      {const key = $derived(permission as keyof Rights)}
                      {const label = $derived(key === 'can_curate' ? 'Curate' : 'Delete originals')}
                      <label class="check justify-center">
                        <input type="checkbox" aria-label={user.username+' · '+lib.name+' · '+label}
                          disabled={busy || !after} checked={after?.[key] ?? false}
                          onchange={e => toggle(lib.id,user.id,e.currentTarget,key)}/>{label}
                      </label>
                    {/each}
                  {/if}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="between">
      <p role="status">{notice || (changes.length + ' libraries changed')}</p>
      <div class="actions">
        {#if changes.length}<button disabled={busy} onclick={() => { draft = $state.snapshot(original); app.dirty = false; error = '' }}>Discard</button>{/if}
        <button class="primary" disabled={!changes.length || busy} onclick={save}>{busy ? 'Saving…' : 'Save access'}</button>
      </div>
    </div>
  {/if}
</section>
<style>
  th:first-child { position:sticky; left:0; background:var(--surface-base); max-width:32vw }
  th:not(:first-child) { min-width:112px }
  td { padding-block:2px }
</style>
