// The shell: sidebar, routing, home page and settings. Modules live in /m/<id>/index.js.
import { h, fill, icon, api, fail, toast, longDay, memory } from './lib.js'

const root = document.getElementById('app')
const nav = h('nav.nav', { 'aria-label': 'Modules' })
const vitals = h('div.vitals')
const main = h('main')
const loaded = {}
let modules = [], settings = {}, leave = null, shown = 0

/** Modules in the user's order, without the ones they switched off. */
function active() {
  const saved = settings.modules || []
  const rank = id => { const i = saved.findIndex(s => s.id === id); return i < 0 ? 1000 : i }
  return modules.map((m, i) => ({ ...m, on: saved.find(s => s.id === m.id)?.on ?? true, at: rank(m.id) * 100 + i })).sort((a, b) => a.at - b.at)
}

const ctx = {
  get place() { return settings.place || { name: 'Cairo', lat: 30.0444, lon: 31.2357 } },
  async save(values) { settings = await api('settings', { method: 'PUT', body: values }) },
}

async function load(m) {
  loaded[m.id] ||= (async () => {
    if (m.style) await new Promise(done => {
      const l = h('link', { rel: 'stylesheet', href: new URL(`m/${m.id}/style.css`, import.meta.url).href, onload: done, onerror: done })
      document.head.append(l)
    })
    return (await import(`./m/${m.id}/index.js`)).default
  })()
  try { return await loaded[m.id] } catch (e) { delete loaded[m.id]; throw e }
}

function drawNav(current) {
  const item = (id, name, i) => h('a', { href: '#/' + id, title: name, 'aria-current': id === current ? 'page' : null }, icon(i), h('span', name))
  fill(nav, item('', 'Home', 'home'), active().filter(m => m.on).map(m => item(m.id, m.name, m.icon)))
  root.querySelector('.set')?.replaceChildren(item('settings', 'Settings', 'settings'))
}

async function route() {
  const turn = ++shown
  const [id = '', tab = '', ...rest] = location.hash.replace(/^#\/?/, '').split('/').map(s => { try { return decodeURIComponent(s) } catch { return '' } })
  leave?.(); leave = null
  drawNav(id)
  const view = h('div.view'), right = h('div.right')
  const m = active().find(x => x.id === id && x.on)
  const frame = (title, tabs, current) => fill(main, h('header.top', h('h1', title),
    tabs && h('nav.tabs', { 'aria-label': title }, tabs.map(([t, n]) => h('a', { href: `#/${id}/${t}`, 'aria-current': t === current ? 'page' : null }, n))), right), view)
  try {
    if (id === '') { document.title = 'Sloppy Web'; fill(main, view); leave = home(view); return }
    if (id === 'settings') { document.title = 'Settings · Sloppy Web'; frame('Settings'); settingsPage(view); return }
    if (!m) { location.replace('#/'); return }
    document.title = `${m.name} · Sloppy Web`
    const mod = await load(m)
    if (turn !== shown) return
    const current = mod.tabs?.find(([t]) => t === tab)?.[0] || mod.tabs?.[0][0]
    frame(m.name, mod.tabs, current)
    const cleanup = mod.mount({ view, right, tab: current, rest, ctx })
    leave = typeof cleanup === 'function' ? cleanup : null
  } catch (e) {
    console.error(e)
    if (turn !== shown) return
    fill(main, h('div.empty', h('h2', "This page couldn't load"), h('p', "Check that the tablet is on and Tailscale is connected, then try again."),
      h('button.btn', { onclick: route }, 'Try again')))
  }
}

function home(view) {
  const now = new Date(), hour = now.getHours()
  const cols = [h('div.col'), h('div.col')], stops = []
  let gone = false
  fill(view, h('div.page', h('div.hello', h('h1', hour < 5 ? 'Good night' : hour < 12 ? 'Good morning' : hour < 18 ? 'Good afternoon' : 'Good evening'), h('span.muted', longDay(now))), h('div.home', cols)))
  for (const m of active().filter(m => m.on)) {
    const slots = {}
    // A slot keeps the order stable while modules load at different speeds.
    for (const i of [0, 1]) { slots[i] = h('div.col'); slots[i].style.display = 'contents'; cols[i].append(slots[i]) }
    load(m).then(mod => {
      if (gone) return
      const stop = mod.widgets?.({ ctx, card: (col, title, link, ...kids) => {
        const c = h('section.panel.card', h('header', h('h2', title), link && h('a', { href: link[0] }, link[1])), kids)
        slots[col].append(c)
        return c
      } })
      if (stop) stops.push(stop)
    }).catch(e => console.error(m.id, e))
  }
  return () => { gone = true; stops.forEach(s => s()) }
}

const CITIES = [['Cairo', 30.0444, 31.2357], ['Alexandria', 31.2001, 29.9187], ['Siwa', 29.2032, 25.5195], ['Hurghada', 27.2579, 33.8116], ['London', 51.5072, -0.1276], ['Berlin', 52.52, 13.405], ['Paris', 48.8566, 2.3522], ['New York', 40.7128, -74.006], ['San Francisco', 37.7749, -122.4194], ['Tokyo', 35.6764, 139.65], ['Sydney', -33.8688, 151.2093]]

function settingsPage(view) {
  const list = h('div.panel')
  const drawModules = () => {
    const all = active()
    const store = async order => {
      try { await ctx.save({ modules: order.map(({ id, on }) => ({ id, on })) }); drawModules(); drawNav('settings') } catch (e) { fail(e) }
    }
    const move = (i, by) => { const o = [...all]; [o[i], o[i + by]] = [o[i + by], o[i]]; store(o) }
    fill(list, all.map((m, i) => h('div.setrow', icon(m.icon), h('div.txt', h('h3', m.name), h('p.small.muted', m.description)),
      h('button.icon-btn', { 'aria-label': `Move ${m.name} up`, title: 'Move up', disabled: i === 0, onclick: () => move(i, -1) }, icon('up')),
      h('button.icon-btn', { 'aria-label': `Move ${m.name} down`, title: 'Move down', disabled: i === all.length - 1, onclick: () => move(i, 1) }, icon('down')),
      h('button.switch', { role: 'switch', 'aria-checked': String(m.on), 'aria-label': `Show ${m.name}`, onclick: () => { all[i].on = !all[i].on; store(all) } }))))
  }
  drawModules()
  const p = ctx.place
  const name = h('input.field', { value: p.name, 'aria-label': 'Place name', style: { flex: '1' } })
  const lat = h('input.field.num', { value: p.lat, inputmode: 'decimal', 'aria-label': 'Latitude', style: { width: '110px' } })
  const lon = h('input.field.num', { value: p.lon, inputmode: 'decimal', 'aria-label': 'Longitude', style: { width: '110px' } })
  const city = h('select.field', { 'aria-label': 'Choose a city', onchange: () => { const c = CITIES[city.value]; if (c) [name.value, lat.value, lon.value] = c } },
    h('option', { value: '' }, 'Choose a city'), CITIES.map((c, i) => h('option', { value: i }, c[0])))
  const save = async e => {
    e.preventDefault()
    if (!lat.value.trim() || !lon.value.trim()) return toast('Enter a latitude and a longitude.', { bad: true })
    try { await ctx.save({ place: { name: name.value.trim() || 'My place', lat: lat.value, lon: lon.value } }); toast('Location saved.') } catch (e) { fail(e) }
  }
  fill(view, h('div.page.settings',
    h('section', h('div', h('h2', 'Modules'), h('p.muted', 'Choose what shows in the sidebar and on Home, and in what order.')), list),
    h('section', h('div', h('h2', 'Your location'), h('p.muted', 'Used for the night sky and for when satellites pass over you.')),
      h('form.bar', { onsubmit: save }, city, name, lat, lon, h('button.btn.main', 'Save')))))
}

async function drawVitals() {
  if (document.hidden) return
  try {
    const s = await api('system')
    const row = (k, v) => h('div', k, h('b.num', v))
    vitals.classList.remove('off')
    fill(vitals, s.battery && row(s.battery.status === 'Discharging' ? 'Battery' : 'Battery, plugged in', s.battery.level + '%'),
      s.temp && row('Temperature', Math.round(s.temp) + '°C'), s.cpu != null && row('CPU', Math.round(s.cpu * 100) + '%'),
      s.memTotal && row('Memory', Math.round((1 - s.memFree / s.memTotal) * 100) + '%'))
  } catch { vitals.classList.add('off'); fill(vitals, h('span', 'Tablet offline')) }
}

function fold(on) { root.classList.toggle('narrow', on); memory.set('narrow', on) }

async function start() {
  fold(memory.get('narrow', false))
  fill(root, h('aside.side', h('a.brand', { href: '#/' }, h('img', { src: '/icon.svg', alt: '' }), h('span', 'Sloppy Web')), nav, h('div.grow'), vitals,
    h('div.nav.set'), h('button.fold', { title: 'Collapse or expand the sidebar', onclick: () => fold(!root.classList.contains('narrow')) }, icon('fold'), h('span', 'Collapse'))), main)
  try { [{ modules }, settings] = await Promise.all([api('modules'), api('settings')]) } catch (e) {
    fill(main, h('div.empty', h('h2', "Can't reach the tablet"), h('p', "Check that it's on and that Tailscale is connected."), h('button.btn', { onclick: () => location.reload() }, 'Try again')))
    return
  }
  addEventListener('hashchange', route)
  await route()
  await drawVitals()
  setTimeout(drawVitals, 1500) // the CPU figure needs two readings
  setInterval(drawVitals, 30000)
  document.addEventListener('visibilitychange', drawVitals)
}
start()
