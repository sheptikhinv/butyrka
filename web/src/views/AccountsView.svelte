<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { UserPlus, Shield, UserRound, Pencil, Trash2 } from 'lucide-svelte'
  import { api, message, type Account, type User } from '../lib/api'
  import { app, confirmLeave, expire, loadLibraries } from '../lib/state.svelte'
  import Dialog from '../components/Dialog.svelte'
  import Password from '../components/Password.svelte'
  let accounts = $state<Account[]>([])
  let ready = $state(false)
  let error = $state('')
  let mode = $state<'create'|'edit'|'delete'|null>(null)
  let target = $state<Account>()
  let username = $state('')
  let display = $state('')
  let role = $state<User['role']>('listener')
  let enabled = $state(true)
  let selected = $state<string[]>([])
  let saving = $state(false)
  let problem = $state('')
  let conflict = $state<Account>()
  let errorElement = $state<HTMLParagraphElement>()
  const admins = $derived(accounts.filter(a => a.user.role === 'admin' && a.user.is_active))
  function protectedAdmin(user:User) { return user.role === 'admin' && user.is_active && admins.length === 1 }
  const last = $derived(target && protectedAdmin(target.user))
  const ids = (a:Account) => a.grants.map(g => g.library_id).sort()
  function access(account:Account) {
    return account.user.role === 'admin' ? 'All libraries' :
      app.libraries.filter(lib => ids(account).includes(lib.id)).map(lib => lib.name).join(', ') || 'No libraries'
  }
  async function load() {
    error = ''
    try {
      const [data] = await Promise.all([api.users(), loadLibraries()])
      accounts = data.users
      ready = true
    } catch (e) { error = message(e) }
  }
  onMount(() => { void load() })
  function open(account?:Account, remove = false) {
    if (mode && conflict) {
      const field = document.querySelector<HTMLInputElement>('dialog input[name=password]')
      if (field) field.value = ''
    }
    target = account
    const user = account?.user
    username = user?.username ?? ''
    display = user?.display_name ?? ''
    role = user?.role ?? 'listener'
    enabled = user?.is_active ?? true
    selected = account ? ids(account) : []
    problem = ''
    conflict = undefined
    app.dirty = false
    mode = remove ? 'delete' : user ? 'edit' : 'create'
  }
  function close() {
    if (!confirmLeave()) return
    mode = null
    app.dirty = false
  }
  async function save(event: SubmitEvent & {currentTarget:HTMLFormElement}) {
    event.preventDefault()
    if (saving || conflict) return
    saving = true
    problem = ''
    const form = event.currentTarget
    const password = String(new FormData(form).get('password') ?? '')
    try {
      if (target) {
        const {users} = await api.users()
        accounts = users
        const current = users.find(a => a.user.id === target?.user.id)
        if (!current) throw new Error('This account has been deleted. Close this form to view current accounts.')
        if (current.user.updated_at !== target.user.updated_at || ids(current).join() !== ids(target).join()) {
          conflict = current
          throw new Error('This account changed on the server. Review the current account before saving.')
        }
      }
      // PATCH with library_ids resets per-library permissions. Preserve existing curator grants.
      const library_ids = role === 'admin' ? [] : role === 'curator' && target ? undefined : selected
      const settings = { display_name:display.trim(), role, library_ids }
      if (target) {
        if (mode === 'delete') await api.deleteUser(target.user.id)
        else {
          const result = await api.updateUser(target.user.id, { ...settings, is_active:enabled, password:password || undefined })
          if (target.user.id === app.user?.id) app.user = result.user
        }
        if (target.user.id === app.user?.id && (mode === 'delete' || !enabled || role !== 'admin')) {
          expire(true)
          return
        }
      } else {
        const result = await api.createUser({ ...settings, username:username.trim(), password })
        if (settings.library_ids?.some(id => !ids(result).includes(id))) {
          open(result)
          throw new Error('Account created. Some libraries could not be assigned. Review access and save again.')
        }
      }
      app.dirty = false
      close()
      await load()
    } catch (e) {
      problem = message(e)
      await tick()
      const field = /username/i.test(problem) ? 'username' : /password/i.test(problem) ? 'password' : ''
      const input = field ? form.querySelector<HTMLInputElement>('input[name="'+field+'"]') : null
      if (input && !input.disabled) input.focus()
      else errorElement?.focus()
    } finally { saving = false }
  }
</script>

<section class="stack">
  <div class="between">
    <h2>Server accounts</h2>
    <button class="primary" onclick={() => open()} disabled={!ready}><UserPlus size={18}/>Create account</button>
  </div>
  {#if error}<p class="error" role="alert">{error} <button onclick={load}>Retry</button></p>{/if}
  {#if ready}
    <div class="list">
      {#each accounts as account (account.user.id)}
        {const user = $derived(account.user)}
        <article class="item account">
          <div><strong>{user.username}</strong><small class="block">{user.display_name || '—'}</small></div>
          <span class={["badge capitalize", { "text-accent": user.role === 'admin' }]}>
            {#if user.role === 'admin'}<Shield size={16}/>{:else}<UserRound size={16}/>{/if}{user.role}
          </span>
          <span class={["status", { "text-ok": user.is_active, "text-quiet": !user.is_active }]}>{user.is_active ? 'Active' : 'Disabled'}</span>
          <p>{access(account)}</p>
          <div class="actions">
            <button onclick={() => open(account)} aria-label={'Edit '+user.username}><Pencil size={16}/>Edit</button>
            <button class="icon danger" disabled={protectedAdmin(user)} aria-label={'Delete '+user.username} onclick={() => open(account,true)}><Trash2 size={17}/></button>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</section>

{#if mode}
  <Dialog title={mode === 'delete' ? 'Delete account' : target ? 'Edit account' : 'Create account'} busy={saving} {close}>
    <form onsubmit={save} oninput={() => app.dirty = true}>
      {#if mode === 'delete'}
        <p>Delete {username} and end all their sessions? This cannot be undone.</p>
      {:else}
        <label>Username<input name="username" required disabled={!!target} maxlength="64" autocomplete="username" aria-describedby="account-error" bind:value={username}/></label>
        <label>Display name (optional)<input autocomplete="off" bind:value={display}/></label>
        <Password optional={!!target} error="account-error"/>
        <label>Role<select bind:value={role} disabled={last} onchange={() => selected = target ? ids(target) : []}>
          <option value="listener">Listener</option><option value="curator">Curator</option><option value="admin">Administrator</option>
        </select></label>
        {#if target}
          <div>
            <label class="check"><input type="checkbox" bind:checked={enabled} disabled={last}/>Account enabled</label>
            <small>{last ? 'The last active administrator must stay enabled and keep their role.' : 'Disabling this account ends all its sessions.'}</small>
          </div>
        {/if}
        {#if role === 'admin'}<p>Administrators have access to every library.</p>
        {:else if role === 'curator' && target}
          <p>Library access stays unchanged. Assign Curate and Delete originals separately in Libraries.</p>
        {:else}
          <fieldset>
            <legend>{role === 'curator' ? 'Curate managed libraries' : 'Library access'}</legend>
            {#if role === 'curator'}<small>Delete originals stays off. Change individual permissions in Libraries.</small>{/if}
            {#each app.libraries.filter(lib => role !== 'curator' || lib.kind === 'managed') as lib (lib.id)}
              <label class="check"><input type="checkbox" value={lib.id} bind:group={selected}/>{lib.name}</label>
            {:else}<p>No libraries yet.</p>{/each}
          </fieldset>
        {/if}
      {/if}
      {#if problem}<p class="error" id="account-error" role="alert" bind:this={errorElement} tabindex="-1">{problem}</p>{/if}
      {#if conflict}
        <p>Current access · {access(conflict)}</p>
        <button type="button" onclick={() => { if (conflict && confirmLeave()) open(conflict) }}>Reload account</button>
      {/if}
      <div class="actions">
        <button type="button" disabled={saving} onclick={close}>Cancel</button>
        <button class={mode === 'delete' ? 'danger' : 'primary'} disabled={saving || !!conflict || !username.trim()}>
          {saving ? 'Saving…' : mode === 'delete' ? 'Delete account' : target ? 'Save changes' : 'Create account'}
        </button>
      </div>
    </form>
  </Dialog>
{/if}

<style>
  .account { display:grid; align-items:center; gap:16px; grid-template-columns:1fr 106px 84px 1.4fr auto }
  @media(max-width:900px) { .account { grid-template-columns:1fr auto; gap:8px } .actions { grid-column:2; grid-row:1 } .account p { grid-column:1/-1 } }
</style>
