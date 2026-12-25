// Helpers shared by the shell and the modules.

/** h('div.card', {onclick}, 'text', child…). Text is always escaped: it becomes a text node. */
export function h(spec, props, ...kids) {
  if (props === null || typeof props !== 'object' || props instanceof Node || Array.isArray(props)) { kids.unshift(props); props = {} }
  const [tag, ...classes] = spec.split('.')
  const el = document.createElement(tag || 'div')
  if (classes.length) el.className = classes.join(' ')
  for (const [k, v] of Object.entries(props)) {
    if (v == null || v === false) continue
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v)
    else if (k === 'class') el.className += ' ' + v
    else if (k === 'style') Object.assign(el.style, v)
    else if (k === 'href' || k === 'src') { if (safeUrl(v)) el.setAttribute(k, v) }
    else if (k === 'value' || k === 'checked' || k === 'disabled') el[k] = v
    else el.setAttribute(k, v === true ? '' : v)
  }
  add(el, kids)
  return el
}
function add(el, kids) {
  for (const k of kids.flat(Infinity)) if (k != null && k !== false) el.append(k)
}
export function fill(el, ...kids) { el.replaceChildren(); add(el, kids); return el }
const safeUrl = v => /^(https?:\/\/|\/(?!\/)|#|blob:|data:image\/)/.test(v)

const ICONS = {
  home: '<path d="M4 11l8-7 8 7v8a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 19z"/><path d="M9.5 20.5v-6h5v6"/>',
  news: '<path d="M4 5h13v14.5H6A2 2 0 0 1 4 17.5z"/><path d="M17 9h3v8.5a2 2 0 0 1-2 2h-2M7.5 9h6M7.5 12.5h6M7.5 16h3.5"/>',
  atlas: '<path d="M2.5 9.5L12 5l9.5 4.5L12 14z"/><path d="M6.5 11.5V16c1.5 1.6 3.3 2.400 5.5 2.400s4-.8 5.5-2.400v-4.5M21.5 9.5V15"/>',
  orbit: '<circle cx="12" cy="12" r="3.6"/><ellipse cx="12" cy="12" rx="10" ry="4.2" transform="rotate(-32 12 12)"/><circle cx="19.6" cy="6" r="1.3" fill="currentColor"/>',
  goals: '<path d="M10.5 6.5H20M10.5 12.5H20M10.5 18.5H20M3.5 6.5L5 8l2.700-3M3.5 12.5L5 14l2.700-3M3.5 18.5L5 20l2.700-3"/>',
  settings: '<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>',
  bulb: '<path d="M9 17.500h6M10 20.500h4M8.800 14.500a5.800 5.800 0 1 1 6.400 0c-.5.4-.7.900-.7 1.500v1.500h-5V16c0-.6-.2-1.100-.7-1.500z"/>',
  desktop: '<rect x="3" y="4.500" width="18" height="12" rx="1.800"/><path d="M12 16.500v3.500M8.500 20h7"/>',
  laptop: '<rect x="5" y="5.500" width="14" height="10" rx="1.500"/><path d="M2.500 18.500h19"/>',
  phone: '<rect x="7" y="3" width="10" height="18" rx="2.200"/><path d="M11 18h2"/>',
  server: '<rect x="4" y="4.500" width="16" height="6.500" rx="1.600"/><rect x="4" y="13" width="16" height="6.500" rx="1.600"/><path d="M7.500 7.800h.01M7.500 16.300h.01"/>',
  music: '<circle cx="7.500" cy="17.500" r="2.500"/><circle cx="16.500" cy="15.500" r="2.500"/><path d="M10 17.500V6.500l9-2v11"/>',
  moon: '<path d="M19.500 14.200A8 8 0 0 1 9.800 4.500a8 8 0 1 0 9.700 9.700z"/>',
  power: '<path d="M12 3.500v8M7 6.800a7.500 7.500 0 1 0 10 0"/>',
  terminal: '<rect x="3.500" y="4.500" width="17" height="15" rx="2.200"/><path d="M7.500 9.500l3 2.500-3 2.500M12.500 15h4"/>',
  module: '<rect x="4" y="4" width="16" height="16" rx="3"/>',
  fold: '<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><path d="M9.5 4.5v15M16 10l-2 2 2 2"/>',
  refresh: '<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3L20 9.3M20 4.5v4.800h-4.800"/>',
  save: '<path d="M7 4.5h10v15l-5-3.700-5 3.700z"/>',
  search: '<circle cx="10.5" cy="10.5" r="6"/><path d="M15 15l5 5"/>',
  open: '<path d="M13.5 4.5h6v6M19.5 4.5l-9 9M18 14v4a1.5 1.5 0 0 1-1.5 1.5h-10A1.5 1.5 0 0 1 5 18V8a1.5 1.5 0 0 1 1.5-1.5H10"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  trash: '<path d="M5 7h14M10 7V4.5h4V7M7 7l.8 12.5h8.400L17 7"/>',
  up: '<path d="M6 14.5l6-6 6 6"/>', down: '<path d="M6 9.5l6 6 6-6"/>', right: '<path d="M9.5 6l6 6-6 6"/>',
  play: '<path d="M8 5.5l10.5 6.5L8 18.5z"/>', pause: '<path d="M8.5 5.5v13M15.5 5.5v13"/>',
  pin: '<path d="M12 21s6.5-6 6.5-11a6.5 6.5 0 0 0-13 0c0 5 6.5 11 6.5 11z"/><circle cx="12" cy="10" r="2.3"/>',
  calendar: '<rect x="4" y="5.5" width="16" height="14.5" rx="2"/><path d="M4 10h16M8.5 3.5v4M15.5 3.5v4"/>',
  download: '<path d="M12 4v11M7.5 11l4.5 4.500 4.500-4.500M5 19.500h14"/>',
  filter: '<path d="M4 6h16M7 12h10M10 18h4"/>',
}
export function icon(name) {
  const t = document.createElement('template')
  t.innerHTML = `<svg class="i" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] || ICONS.module}</svg>`
  return t.content.firstChild
}

/* The link to the tablet is slow, so this browser keeps the last answer to big questions.
   (IndexedDB, because the Cache API needs https.) */
let store
const kept = (mode, use) => (store ||= new Promise((done, no) => {
  const r = indexedDB.open('sloppy-web', 1)
  r.onupgradeneeded = () => r.result.createObjectStore('answers')
  r.onsuccess = () => done(r.result); r.onerror = () => no(r.error)
})).then(db => new Promise((done, no) => {
  const r = use(db.transaction('answers', mode).objectStore('answers'))
  r.onsuccess = () => done(r.result); r.onerror = () => no(r.error)
}))
const asking = {}, asked = new Set()

/** Like api(path), but the first call answers at once with what this browser saw last time,
    marked `stale`. The new answer is already on its way: call again to get it. */
export async function quick(path) {
  if (asking[path]) return asking[path]
  const first = !asked.has(path)
  asked.add(path)
  let old = first && await kept('readonly', s => s.get(path)).catch(() => null)
  if (old && Date.now() - old.at > 2 * 86400e3) old = null
  // With something to show meanwhile, let the tablet finish collecting and answer once.
  const fresh = asking[path] ||= api(path + (old || !first ? '?wait=1' : '')).then(d => {
    kept('readwrite', s => s.put({ at: Date.now(), d }, path)).catch(() => {})
    return d
  }).finally(() => { delete asking[path] })
  if (!old) return fresh
  fresh.catch(() => {}) // the next call reports it
  return { ...old.d, stale: true }
}

export async function api(path, { method = 'GET', body, signal } = {}) {
  let r
  try {
    r = await fetch('/api/' + path, {
      method, signal,
      headers: method === 'GET' ? {} : { 'X-Sloppy-Web': '1', 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch (e) {
    if (e.name === 'AbortError') throw e
    throw new Error("Can't reach the tablet. Check that it's on and that Tailscale is connected.")
  }
  const data = await r.json().catch(() => ({}))
  if (!r.ok) throw new Error(data.error || `The tablet answered ${r.status}.`)
  return data
}

let toasts
export function toast(message, { bad, action, onaction, time = 5000 } = {}) {
  toasts ||= document.body.appendChild(h('div.toasts', { role: 'status' }))
  const t = h('div.toast', { class: bad ? 'bad' : '' }, message,
    action && h('button', { onclick: () => { t.remove(); onaction() } }, action))
  toasts.append(t)
  setTimeout(() => t.remove(), time)
}
export const fail = e => { if (e.name !== 'AbortError') toast(e.message, { bad: true }) }

const dates = {}
const fmt = (key, opts) => dates[key] ||= new Intl.DateTimeFormat('en-GB', opts)
export const clock = d => fmt('t', { hour: '2-digit', minute: '2-digit' }).format(d)
export const day = d => fmt('d', { weekday: 'short', day: 'numeric', month: 'short' }).format(d)
export const longDay = d => fmt('l', { weekday: 'long', day: 'numeric', month: 'long' }).format(d)
export const sameDay = (a, b) => a.toDateString() === b.toDateString()
export function near(d) {
  const now = new Date()
  if (sameDay(d, now)) return 'Today'
  if (sameDay(d, new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1))) return 'Tomorrow'
  return day(d)
}
export function ago(t) {
  if (!t) return ''
  const m = Math.round((Date.now() / 1000 - t) / 60)
  if (m < 1) return 'now'
  if (m < 60) return `${m} min`
  if (m < 60 * 24) return `${Math.floor(m / 60)} h`
  if (m < 60 * 24 * 7) return `${Math.floor(m / 1440)} d`
  return fmt('s', { day: 'numeric', month: 'short', year: 'numeric' }).format(t * 1000)
}
export function countdown(ms) {
  let s = Math.max(0, Math.floor(ms / 1000))
  const d = Math.floor(s / 86400), hh = Math.floor(s % 86400 / 3600), m = Math.floor(s % 3600 / 60)
  return d ? `${d}d ${hh}h ${m}m` : hh ? `${hh}h ${m}m ${s % 60}s` : `${m}m ${s % 60}s`
}
export const pct = v => v == null ? '–' : `${v > 0 ? '+' : v < 0 ? '−' : ''}${Math.abs(v).toFixed(2)}%`
export const num = (v, digits = 2) => v.toLocaleString('en-US', { minimumFractionDigits: digits, maximumFractionDigits: digits })

/** Local, per-browser memory. Losing it is harmless. */
export const memory = {
  get(k, d) { try { return JSON.parse(localStorage.getItem('sw-' + k)) ?? d } catch { return d } },
  set(k, v) { try { localStorage.setItem('sw-' + k, JSON.stringify(v)) } catch {} },
}

export function seg(options, value, onpick, label) {
  const el = h('div.seg', { role: 'group', 'aria-label': label })
  for (const [id, name] of options) {
    el.append(h('button', {
      type: 'button', 'aria-pressed': String(id === value), 'data-id': id, onclick: () => {
        for (const b of el.children) b.setAttribute('aria-pressed', String(b.dataset.id === String(id)))
        onpick(id)
      },
    }, name))
  }
  return el
}

/** A <dialog>. `build(close)` returns its content; resolves when it closes. */
export function dialog(build, label) {
  return new Promise(done => {
    const d = h('dialog', { 'aria-label': label, onclose: () => { d.remove(); done() }, onclick: e => { if (e.target === d) d.close() } })
    add(d, [build(() => d.close())])
    // Padding belongs to the dialog, so only a press on the backdrop itself may close it.
    d.addEventListener('mousedown', e => { d.dataset.out = String(e.target === d && outside(d, e)) })
    d.addEventListener('click', e => { if (e.target === d && d.dataset.out !== 'true') e.stopImmediatePropagation() }, true)
    document.body.append(d)
    d.showModal()
  })
}
function outside(d, e) {
  const r = d.getBoundingClientRect()
  return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom
}

/** Polls `load` quickly while the tablet is still collecting, then every `idle` ms while visible.
    `load` returns whether to come back soon, or 'stale' when it showed an old answer. */
export function poll(load, idle) {
  let timer, stopped = false, tries = 0
  const run = async () => {
    clearTimeout(timer)
    let busy = false
    try { busy = await load() } catch (e) { if (!stopped) fail(e) }
    if (stopped) return
    tries = busy ? tries + 1 : 0
    timer = setTimeout(tick, busy === 'stale' ? 0 : busy ? Math.min(1000 + tries * 300, 5000) : idle)
  }
  const tick = () => document.hidden ? (timer = setTimeout(tick, 5000)) : run()
  run()
  return { now: run, stop() { stopped = true; clearTimeout(timer) } }
}

/* Articles */
const seen = new Set(memory.get('read', []))
function markRead(url, el) {
  seen.add(url); el.classList.add('read')
  memory.set('read', [...seen].slice(-1500))
}
/* Pictures go straight from the outlet to this browser, never through the tablet. Feeds link
   to originals of up to 30 MB, so ask each outlet for the size that is needed instead.
   [address contains, pattern, small (about 300 px), large (about 900 px)] */
const SIZES = [
  ['static01.nyt.com', /-(mediumSquareAt3X|mediumThreeByTwo\d+|superJumbo)(-v\d+)?(\.\w+)$/, '-mediumThreeByTwo440$3', '-jumbo$3'],
  // A still .jpg of an animated .gif is a hundredth of its size.
  ['s-nbcnews.com', /\/t_fit_1500w\/(.+)\.gif$/, '/t_fit-400w/$1.jpg', '/t_fit-760w/$1.jpg'],
  ['s-nbcnews.com', /\/t_fit_1500w\//, '/t_fit-400w,f_auto,q_auto:eco/', '/t_fit-760w,f_auto,q_auto:eco/'],
  ['images.mktw.net', /(\/im-\d+)$/, '$1?width=300', '$1?width=900'],
  ['e3.365dm.com', /\/1920x1080\//, '/384x216/', '/768x432/'],
  ['s.france24.com', /\/w:\d+\//, '/w:320/', '/w:1024/'],
  ['foxnews.com', /\/1200\/675\//, '/320/180/', '/720/405/'],
  ['s.abcnews.com', /_992\.(\w+)$/, '_384.$1', '_992.$1'],
  ['ichef.bbci.co.uk', /\/standard\/\d+\//, '/standard/240/', '/standard/800/'],
  ['futurecdn.net', /-1920-80\./, '-320-80.', '-970-80.'],
  ['i0.wp.com', /\?.*$/, '?w=300&ssl=1', '?w=900&ssl=1'],
  ['b-cdn.net/csz', /\/800a\//, '/175u/', '/800a/'],
  ['images-assets.nasa.gov', /~(large|orig)\.(\w+)(\?.*)?$/, '~small.$2', '~medium.$2'],
]
export function sized(src, large) {
  const rule = SIZES.find(([host, pattern]) => src.includes(host) && pattern.test(src))
  if (!rule) return src
  return src.replace(rule[1], rule[large ? 3 : 2])
}
function picture(src, large) {
  const small = sized(src, large)
  const img = h('img', { src: small, alt: '', loading: large ? 'eager' : 'lazy', fetchpriority: large ? 'high' : null, decoding: 'async', referrerpolicy: 'no-referrer' })
  // An outlet may change its addresses; then the original is better than nothing.
  img.onerror = () => { if (img.src === src || small === src) img.remove(); else img.src = src }
  return img
}
export function article(a, name, { saved, onsave, summary = true } = {}) {
  const el = h('article.art', { class: seen.has(a.url) ? 'read' : '' })
  const link = h('a', { href: a.url, target: '_blank', rel: 'noopener noreferrer', onclick: () => markRead(a.url, el), onauxclick: e => { if (e.button === 1) markRead(a.url, el) } }, a.title)
  const mark = onsave && h('button.icon-btn', {
    type: 'button', class: saved ? 'on' : '', 'aria-label': saved ? 'Remove from saved' : 'Save for later', title: saved ? 'Remove from saved' : 'Save for later',
    onclick: () => onsave(a),
  }, icon('save'))
  add(el, [h('div.txt', h('div.meta', h('b', name), h('span', ago(a.time)), mark), h('h3', link), summary && a.summary && h('p', a.summary)), a.image && picture(a.image)])
  return el
}
export function leadArticle(a, name) {
  const el = h('article.lead')
  add(el, [picture(a.image, true), h('div.txt', h('div.meta', `${name} · ${ago(a.time)}`),
    h('h3', h('a', { href: a.url, target: '_blank', rel: 'noopener noreferrer', onclick: () => markRead(a.url, el) }, a.title)))])
  return el
}

/** YouTube player. `live` streams start by themselves because the user just picked them. */
export function player(video, title) {
  return h('iframe', {
    src: `https://www.youtube-nocookie.com/embed/${encodeURIComponent(video)}?autoplay=1&rel=0`, title,
    allow: 'autoplay; encrypted-media; picture-in-picture; fullscreen', allowfullscreen: true,
    referrerpolicy: 'strict-origin-when-cross-origin',
  })
}

let tipEl
export const tip = {
  show(x, y, ...kids) {
    tipEl ||= document.body.appendChild(h('div.tip'))
    fill(tipEl, ...kids); tipEl.hidden = false
    const r = tipEl.getBoundingClientRect()
    tipEl.style.left = Math.max(8, Math.min(x + 14, innerWidth - r.width - 8)) + 'px'
    tipEl.style.top = (y + 18 + r.height > innerHeight ? y - r.height - 12 : y + 18) + 'px'
  },
  hide() { if (tipEl) tipEl.hidden = true },
}
