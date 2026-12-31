<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { api, message, type Account, type Grant } from '../lib/api'
  import { app, sourceName } from '../lib/state.svelte'
  let accounts = $state<Account[]>([])
  let original = $state<Record<string,string[]>>({})
  let draft = $state<Record<string,string[]>>({})
  const access = new URLSearchParams(app.query).get('access')
  let heading: HTMLHeadingElement
  let selected = $state(access ?? '')
  let narrow = $state(false)
  let busy = $state(false)
  let error = $state('')
  let notice = $state('')
  let ready = $state(false)
  const columns = $derived(app.libraries.filter(lib => (!narrow && !access) || lib.id === selected))
  const changes = $derived(app.libraries.map(lib => {
    const before = original[lib.id] ?? []
    const after = draft[lib.id] ?? []
    return { lib, add:after.filter(id => !before.includes(id)), remove:before.filter(id => !after.includes(id)) }
  }).filter(c => c.add.length || c.remove.length))
  const sum = (field:'add'|'remove') => changes.reduce((total,c) => total + c[field].length,0)
  async function load(keep = false) {
    const pending = new Set(changes.map(change => change.lib.id))
    error = ''
    try {
      const result = await api.users()
      accounts = result.users
      const next: Record<string,string[]> = {}
      for (const lib of app.libraries) {
        next[lib.id] = accounts.filter(a => a.grants.some(g => g.library_id === lib.id)).map(a => a.user.id)
      }
      original = next
      if (!keep) draft = structuredClone(next)
      else {
        const valid = new Set(accounts.map(a => a.user.id))
        for (const [id, users] of Object.entries(next)) {
          draft[id] = pending.has(id) ? draft[id].filter(user => valid.has(user)) : users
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
  function toggle(lib:string, id:string, checked:boolean) {
    const ids = draft[lib] ?? []
    draft[lib] = checked ? [...ids,id] : ids.filter(user => user !== id)
    notice = ''
    app.dirty = !!changes.length
  }
  async function save() {
    if (busy) return
    busy = true
    error = notice = ''
    try {
      const current = new Map<string, Grant[]>()
      for (const {lib} of changes) {
        const { grants } = await api.access(lib.id)
        const ids = original[lib.id] ?? []
        if (grants.length !== ids.length || grants.some(g => !ids.includes(g.user_id))) {
          await load(true)
          error = 'Access changed on the server. Review your selections against the current grants before saving.'
          return
        }
        current.set(lib.id,grants)
      }
      for (const [id, grants] of current) {
        const result = await api.saveAccess(id, draft[id].map(user_id => {
          const grant = grants.find(g => g.user_id === user_id)
          return { user_id, can_curate:grant?.can_curate ?? false, can_delete_originals:grant?.can_delete_originals ?? false }
        }))
        original[id] = result.grants.map(g => g.user_id)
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
        <thead><tr><th>Account</th>{#each columns as lib}<th class="text-center">{sourceName(lib)}</th>{/each}</tr></thead>
        <tbody>
          {#each accounts as {user} (user.id)}
            <tr>
              <th scope="row">{user.username}{#if user.role === 'admin'}<small class="block">Admin · inherited</small>{/if}</th>
              {#each columns as lib (lib.id)}
                {const admin = $derived(user.role === 'admin')}
                {const before = $derived(original[lib.id]?.includes(user.id) ?? false)}
                {const after = $derived(draft[lib.id]?.includes(user.id) ?? false)}
                <td>
                  <label class="check justify-center">
                    <input type="checkbox" aria-label={user.username+' · '+sourceName(lib)} disabled={admin || busy} checked={admin || after}
                      onchange={e => toggle(lib.id,user.id,e.currentTarget.checked)}/>
                    {#if !admin && before !== after}<small class="text-accent">{after ? 'Add' : 'Remove'}</small>{/if}
                  </label>
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="between">
      <p role="status">{notice || (sum('add') + ' additions · ' + sum('remove') + ' removals')}</p>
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
