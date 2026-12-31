<script lang="ts">
  import { ArrowRight } from 'lucide-svelte'
  import { app, authenticated, logout } from '../lib/state.svelte'
  import { api, ApiError, message } from '../lib/api'
  import Password from '../components/Password.svelte'
  import ServerAddress from '../components/ServerAddress.svelte'
  let busy = $state(false)
  let error = $state('')
  async function submit(event: SubmitEvent & {currentTarget:HTMLFormElement}) {
    event.preventDefault()
    if (busy) return
    const form = event.currentTarget
    const data = new FormData(form)
    busy = true
    error = ''
    try {
      authenticated(await api.login({ username:String(data.get('username')).trim(), password:String(data.get('password')) }))
    } catch (e) {
      error = e instanceof ApiError && e.status === 401 ? 'Incorrect username or password.' : message(e)
      form.querySelector('input')?.focus()
    } finally { busy = false }
  }
</script>

<div class="stack">
  <h1 tabindex="-1">{app.server?.server_name}</h1>
  {#if app.notice}<p role="status">{app.notice}</p>{/if}
  {#if app.user}
    <p>Signed in as {app.user.username}</p>
    <ServerAddress/>
    <button onclick={async () => { try { await logout() } catch (e) { error = message(e) } }}>Sign out</button>
  {:else}
    <form onsubmit={submit}>
      <label>Username<input name="username" required autocomplete="username" aria-describedby="login-error"/></label>
      <Password login error="login-error"/>
      <button class="primary" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}<ArrowRight size={18}/></button>
    </form>
  {/if}
  {#if error}<p class="error" id="login-error" role="alert">{error}</p>{/if}
</div>
