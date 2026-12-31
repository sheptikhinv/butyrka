export const pad = (n: number) => String(n).padStart(2, '0')
export function duration(seconds?: number | null) {
  if (seconds == null || !Number.isFinite(seconds)) return '—'
  const s = Math.max(0, Math.floor(seconds))
  const m = Math.floor(s / 60)
  return (m >= 60 ? Math.floor(m / 60) + ':' + pad(m % 60) : m) + ':' + pad(s % 60)
}
export function bytes(value?: number | null) {
  if (value == null) return '—'
  const units = ['B','KiB','MiB','GiB','TiB','PiB']
  let i = 0
  while (value >= 1024 && i < units.length - 1) { value /= 1024; i++ }
  return value.toLocaleString(undefined, { maximumFractionDigits: 1 }) + ' ' + units[i]
}
export const bitrate = (value?: number | null) => value ? value + ' kbps' : '—'
const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
const relative = new Intl.RelativeTimeFormat('en', { numeric: 'auto' })
export function timestamp(value?: string | null, now = Date.now()) {
  if (!value || !Number.isFinite(Date.parse(value))) return '—'
  const seconds = (Date.parse(value) - now) / 1000
  const scale = Math.abs(seconds) < 60 ? 1 : Math.abs(seconds) < 3600 ? 60 : Math.abs(seconds) < 86400 ? 3600 : 86400
  const unit = scale === 1 ? 'second' : scale === 60 ? 'minute' : scale === 3600 ? 'hour' : 'day'
  return relative.format(Math.round(seconds / scale), unit) + ' · ' + date.format(new Date(value))
}
