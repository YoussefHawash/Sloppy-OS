import { h, fill, icon, api, fail, toast, ago, poll, dialog } from '../../lib.js'

const post = (what, body) => api('smarthome/' + what, { method: 'POST', body })
const key = s => s.device + '/' + s.dp

/** The state of the house, shared by the page and the Home card. `draw(data, error)` runs
    after every change; the tablet keeps the lights connected while somebody is watching. */
function watch(draw, idle) {
  let data = null, error = '', changes = 0, gone = false
  const wanted = new Map(), working = new Set()
  const show = () => { if (!gone) draw(data, error) }
  const p = poll(async () => {
    const before = changes
    try {
      const d = await api('smarthome/state')
      // An answer from before the last tap would flip the light back for a moment.
      if (before !== changes) return true
      data = d; error = ''
    } catch (e) { error = e.message }
    show()
    // Just opened: the tablet is still connecting to the lights.
    return data?.switches.some(s => !s.online && !s.error)
  }, idle)
  return {
    on: s => wanted.get(key(s)) ?? !!s.on,
    switching: s => wanted.has(key(s)),
    working: d => d.busy || working.has(d.id),
    async set(s, on) {
      if (wanted.has(key(s))) return
      wanted.set(key(s), on); changes++; show()
      try {
        await post('switch', { device: s.device, dp: s.dp, on })
        const now = data.switches.find(x => key(x) === key(s))
        if (now) now.on = on
      } catch (e) { fail(e) }
      wanted.delete(key(s)); changes++; show()
    },
    async act(what, d) {
      if (working.has(d.id)) return
      working.add(d.id); show()
      try { toast((await post(what, { device: d.id })).message) } catch (e) { fail(e) }
      working.delete(d.id); show()
      setTimeout(() => { if (!gone) p.now() }, 3000) // it takes a moment to go offline or come back
    },
    now: () => p.now(),
    stop() { gone = true; p.stop() },
  }
}

const lightText = (w, s) => !s.online ? s.error || 'Connecting…' : w.switching(s) ? 'Switching…' : s.on == null ? 'Connected' : s.on ? 'On' : 'Off'
const toggle = (w, s) => h('button.switch', {
  role: 'switch', 'aria-checked': String(s.online && w.on(s)), 'aria-label': s.name, disabled: !s.online, 'aria-busy': String(w.switching(s)), 'data-key': 'l' + key(s),
  onclick: () => w.set(s, !w.on(s)),
})
function summary(w, d) {
  const lit = d.switches.filter(s => s.online && w.on(s)).length, up = d.devices.filter(x => x.online).length
  return [d.switches.length > 0 && (lit ? `${lit} ${lit === 1 ? 'light' : 'lights'} on` : d.switches.some(s => s.online) ? 'Lights off' : null),
    !d.deviceError && `${up} of ${d.devices.length} devices online`].filter(Boolean).join(' · ')
}

/** Redraws only on a change, and keeps the keyboard focus where it was. */
function redraw(el, now, ...kids) {
  if (el.dataset.now === now) return
  el.dataset.now = now
  const at = el.contains(document.activeElement) && document.activeElement.dataset.key
  fill(el, ...kids)
  if (at) [...el.querySelectorAll('[data-key]')].find(x => x.dataset.key === at)?.focus({ preventScroll: true })
}

async function copy(text) {
  try {
    if (navigator.clipboard) await navigator.clipboard.writeText(text)
    else { // the site is plain http, where browsers only offer the old way
      const t = document.body.appendChild(h('textarea', { value: text, style: { position: 'fixed', opacity: '0' } }))
      const back = document.activeElement
      t.select()
      const ok = document.execCommand('copy')
      t.remove(); back?.focus()
      if (!ok) throw 0
    }
    toast(`Copied: ${text}. Paste it into a terminal.`)
  } catch { toast(`Run this in a terminal: ${text}`, { time: 12000 }) }
}

function mount({ view, right }) {
  const lights = h('div.lights'), devices = h('div.machines'), note = h('div'), sum = h('span.muted')
  fill(right, sum)
  fill(view, h('div.page.smart', note, h('section', h('h2', 'Lights'), lights), h('section', h('h2', 'Devices'), devices)))
  fill(lights, h('div.skeleton', { style: { height: '96px' } }))
  fill(devices, h('div.skeleton', { style: { height: '132px' } }))

  const sleep = d => dialog(close => h('div', h('h2', `Put ${d.name} to sleep?`),
    h('p.muted', "If you're using it right now, its screen turns off. You can wake it from here or from the tablet."),
    h('div.actions', h('button.btn', { onclick: close }, 'Cancel'), h('button.btn.main', { onclick: () => { close(); w.act('sleep', d) } }, 'Sleep'))), 'Sleep')

  const light = s => h('div.light', { class: (s.online && w.on(s) ? 'lit ' : '') + (s.online ? '' : 'off') },
    h('span.bulb', icon('bulb')), h('div.txt', h('h3', s.name), h('p.small', lightText(w, s))), toggle(w, s))
  const machine = d => {
    const busy = w.working(d)
    const act = (id, name, i, onclick) => h('button.btn', { disabled: busy, onclick, 'data-key': id + d.id, 'aria-label': `${name}: ${d.name}` }, icon(i), name)
    const buttons = [d.spotify && act('spotify', 'Open Spotify', 'music', () => w.act('spotify', d)), d.wake && act('wake', 'Wake', 'power', () => w.act('wake', d)),
      d.sleep && act('sleep', 'Sleep', 'moon', () => sleep(d)), d.ssh && act('ssh', 'Copy SSH', 'terminal', () => copy(`ssh ${d.name}`))].filter(Boolean)
    return h('div.machine', { class: d.online ? '' : 'off' }, h('header', h('span.kind', icon(d.kind)), h('div.txt', h('h3', d.name),
      h('p.small', h('i.dot'), busy ? 'Working…' : d.online ? `Online · ${d.os}` : d.seen ? `Last seen ${lastSeen(d.seen)}` : 'Offline'))),
    buttons.length > 0 && h('div.acts', buttons))
  }
  const w = watch((d, error) => {
    fill(note, error && h('div.note', error, h('button.btn', { onclick: () => w.now() }, 'Try again')))
    if (!d) return error && (fill(lights), fill(devices))
    sum.textContent = error ? '' : summary(w, d)
    redraw(lights, JSON.stringify([d.switches, d.switches.map(s => [w.on(s), w.switching(s)]), d.switchError]),
      d.switches.map(light), !d.switches.length && h('p.muted', d.switchError || 'No lights yet. Add them on the PC with scripts/tuya-keys.py, then deploy the tablet app.'))
    redraw(devices, JSON.stringify([d.devices, d.devices.map(x => w.working(x) || lastSeen(x.seen)), d.deviceError]),
      d.deviceError && h('p.muted', d.deviceError + '.'), d.devices.map(machine), !d.deviceError && !d.devices.length && h('p.muted', 'No other devices on your tailnet.'))
  }, 3000)
  return w.stop
}
function lastSeen(t) { const a = ago(t); return a === 'now' ? 'just now' : / (min|h|d)$/.test(a) ? a + ' ago' : a }

export default {
  mount,
  widgets({ card }) {
    const box = h('div', h('div.skeleton', { style: { height: '60px' } }))
    card(1, 'Smart Home', ['#/smarthome', 'All devices'], box)
    const w = watch((d, error) => {
      if (error || !d) return redraw(box, 'e' + error, h('p.muted', error))
      redraw(box, JSON.stringify([d.switches, d.switches.map(s => [w.on(s), w.switching(s)]), d.devices.map(x => x.online), d.deviceError]),
        d.switches.map(s => h('div.mini.lightrow', { class: s.online && w.on(s) ? 'lit' : '' }, icon('bulb'), h('div.txt', h('div', s.name), h('div.small.dim', lightText(w, s))), toggle(w, s))),
        h('div.mini', h('div.txt.small.muted', d.deviceError || `${d.devices.filter(x => x.online).length} of ${d.devices.length} devices online`)))
    }, 6000)
    return w.stop
  },
}
