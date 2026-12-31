<script lang="ts">
  import { tick } from 'svelte'
  import { ArrowRight, Plus } from 'lucide-svelte'
  import { app, authenticated, navigate, focusHeading, confirmLeave } from '../lib/state.svelte'
  import { api, ApiError, message } from '../lib/api'
  import Password from '../components/Password.svelte'
  import LibraryForm from '../components/LibraryForm.svelte'
  let step = $state(1)
  let name = $state(app.server?.server_name ?? '')
  let username = $state('')
  let busy = $state(false)
  let adding = $state(false)
  let error = $state('')
  function move(next:number) {
    step = next
    error = ''
    void tick().then(focusHeading)
  }
  async function submit(event: SubmitEvent & {currentTarget: HTMLFormElement}) {
    event.preventDefault()
    if (busy) return
    const form = event.currentTarget
    const data = new FormData(form)
    const password = String(data.get('password'))
    if (password !== data.get('confirm')) {
      error = 'Passwords do not match.'
      form.querySelector<HTMLInputElement>('[name=confirm]')?.focus()
      return
    }
    busy = true
    error = ''
    try {
      const session = await api.setup({ server_name:name.trim(), username:username.trim(), password })
      authenticated(session,true)
      move(3)
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        app.server!.needs_setup = false
        app.notice = 'Setup is complete. Sign in to continue.'
        navigate('/login',true)
      } else {
        error = message(e)
        form.querySelector('input')?.focus()
      }
    } finally { busy = false }
  }
</script>

<div class="stack">
  <span class="eyebrow text-accent">Setup · Step {step} of 3</span>
  {#if step === 1}
    <h1 tabindex="-1">Name this server</h1>
    <p>Listeners will see this name in their music player. You’ll add music folders after setup.</p>
    <form onsubmit={e => { e.preventDefault(); move(2) }}>
      <label>Server name<input required bind:value={name} placeholder="Home archive"/></label>
      <button class="primary" disabled={!name.trim()}>Continue <ArrowRight size={18}/></button>
    </form>
  {:else if step === 2}
    <h1 tabindex="-1">Create administrator</h1>
    <p>Registration stays closed. You can create listener accounts after setup.</p>
    <form onsubmit={submit}>
      <label>Username<input name="username" required maxlength="64" autocomplete="username" bind:value={username} aria-describedby="setup-error"/></label>
      <Password error="setup-error"/>
      <label>Confirm password<input name="confirm" required type="password" autocomplete="new-password" aria-describedby="setup-error"/></label>
      <p><strong>{username.trim() || 'Administrator'}</strong> will manage <strong>{name}</strong>.</p>
      {#if error}<p class="error" id="setup-error" role="alert">{error}</p>{/if}
      <div class="between">
        <button type="button" disabled={busy} onclick={() => move(1)}>Back</button>
        <button class="primary" disabled={busy || !username.trim()}>{busy ? 'Creating…' : 'Create administrator'}</button>
      </div>
    </form>
  {:else}
    <h1 tabindex="-1">Add your music</h1>
    {#if adding}
      <LibraryForm done={() => navigate('/dashboard',true)} cancel={() => { if (confirmLeave()) { app.dirty = false; adding = false } }}/>
    {:else}
      <p>{name} is ready. Add a folder to start your first scan.</p>
      <button class="primary" onclick={() => adding = true}><Plus size={18}/>Add library</button>
      <button class="ghost" onclick={() => navigate('/dashboard',true)}>Skip for now</button>
    {/if}
  {/if}
</div>
