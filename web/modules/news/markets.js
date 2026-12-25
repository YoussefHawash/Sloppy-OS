// The heatmap: a squarified treemap. Area = company size, colour = price change.
import { h, fill, icon, api, fail, ago, pct, num, seg, dialog, tip, memory, poll } from '../../lib.js'

const PERIODS = [['d', '1 day', 3], ['w', '1 week', 6], ['m', '1 month', 12], ['y', 'This year', 40]]
export const moveClass = v => v > 0 ? 'up' : v < 0 ? 'down' : 'muted'

// Diverging: neutral grey in the middle, and dark enough at both ends for white text.
const MID = [52, 60, 70], UP = [15, 144, 112], DOWN = [179, 32, 63]
export function heat(v, limit) {
  if (v == null) return 'rgb(38 45 54)'
  const t = Math.min(1, Math.abs(v) / limit) ** 0.75, end = v >= 0 ? UP : DOWN
  return `rgb(${MID.map((m, i) => Math.round(m + (end[i] - m) * t)).join(' ')})`
}
export function money(v) {
  return v >= 1e12 ? `$${(v / 1e12).toFixed(2)} trillion` : `$${(v / 1e9).toFixed(v >= 1e11 ? 0 : 1)} billion`
}

/** Many Asian and Gulf tickers are just numbers, so those tiles carry the company's name. */
const VAGUE = /^(the|china|saudi|industrial|bank|agricultural|hong|taiwan|tokyo|al|sk|sun|new|state|postal|people's)$/i
function tag(s) {
  if (!/^\d/.test(s.symbol)) return s.symbol
  const w = s.name.replace(/[.,]/g, '').split(' ')
  return VAGUE.test(w[0]) && w[1] ? `${w[0]} ${w[1].slice(0, 7)}` : w[0].slice(0, 12)
}

/** Bruls, Huizing & van Wijk's squarified layout. Items need a `size`, largest first. */
export function squarify(items, x, y, w, h) {
  const out = [], total = items.reduce((s, i) => s + i.size, 0)
  if (!total || w <= 0 || h <= 0) return out
  const scale = w * h / total
  let i = 0
  while (i < items.length) {
    const side = Math.min(w, h)
    let row = [], sum = 0, worst = Infinity
    for (let j = i; j < items.length; j++) {
      const a = items[j].size * scale, s = sum + a
      const max = Math.max(a, row[0] ?? a), min = Math.min(a, row.at(-1) ?? a)
      const ratio = Math.max(side * side * max / (s * s), s * s / (side * side * min))
      if (row.length && ratio > worst) break
      row.push(a); sum = s; worst = ratio
    }
    const depth = Math.min(sum / side, w >= h ? w : h)
    let at = 0
    row.forEach((a, k) => {
      const len = a / sum * side
      out.push(w >= h ? { item: items[i + k], x, y: y + at, w: depth, h: len } : { item: items[i + k], x: x + at, y, w: len, h: depth })
      at += len
    })
    if (w >= h) { x += depth; w -= depth } else { y += depth; h -= depth }
    i += row.length
  }
  return out
}

export function markets({ view, right }) {
  view.classList.add('fill')
  let region = memory.get('market-region', 'us'), period = 'd', table = false, search = '', sort = ['cap', -1]
  const data = {}
  const strip = h('div.indices'), body = h('div', { style: { display: 'contents' } }), state = h('span')
  const ramp = h('span.ramp', { style: { background: `linear-gradient(90deg,${[-1, -.6, -.3, -.1, 0, .1, .3, .6, 1].map(v => heat(v, 1)).join(',')})` } })
  const low = h('span.num'), high = h('span.num')
  const find = h('input.field', { type: 'search', placeholder: 'Find a company', 'aria-label': 'Find a company', oninput: () => { search = find.value.trim().toLowerCase(); draw() } })
  fill(right, h('button.icon-btn', { title: 'Get the latest', 'aria-label': 'Get the latest', onclick: () => get(true).catch(fail) }, icon('refresh')))
  fill(view, h('div.market', strip, h('div.bar',
    seg([['us', 'United States'], ['world', 'Rest of the world']], region, r => { region = r; memory.set('market-region', r); draw(); get().catch(fail) }, 'Region'),
    seg(PERIODS, period, p => { period = p; draw() }, 'Period'), find,
    h('div', { style: { marginLeft: 'auto' } }, seg([['map', 'Map'], ['table', 'Table']], 'map', v => { table = v === 'table'; draw() }, 'View'))), body,
    h('div.legend', h('span.ends', low, ramp, high), h('span', 'Bigger tiles are bigger companies.'), h('span', { style: { marginLeft: 'auto' } }, state))))

  const matches = s => !search || s.symbol.toLowerCase().includes(search) || s.name.toLowerCase().includes(search)
  const limit = () => PERIODS.find(p => p[0] === period)[2]

  function draw() {
    tip.hide()
    low.textContent = `−${limit()}%`; high.textContent = `+${limit()}%`
    const d = data[region]
    if (!d) return fill(body, h('div.map', h('div.skeleton', { style: { position: 'absolute', inset: '0' } })))
    fill(state, d.error ? `Couldn't refresh. Prices are from ${ago(d.at)} ago.` : `Prices delayed about 15 minutes. Updated ${ago(d.at) === 'now' ? 'just now' : ago(d.at) + ' ago'}.`)
    let last = ''
    fill(strip, d.indices.map(i => {
      const el = h('div.index', { class: last && last !== i.region ? 'new' : '' }, i.name, h('b.num', num(i.price)), h('span.num', { class: moveClass(i.change) }, pct(i.change)))
      last = i.region
      return el
    }))
    table ? drawTable(d.stocks) : drawMap(d.stocks)
  }

  function drawMap(stocks) {
    const map = h('div.map')
    fill(body, map)
    const W = map.clientWidth, H = map.clientHeight, groups = new Map()
    for (const s of stocks) {
      if (!groups.has(s.group)) groups.set(s.group, { name: s.group, size: 0, kids: [] })
      const g = groups.get(s.group)
      g.size += s.cap; g.kids.push({ size: s.cap, s })
    }
    const sorted = [...groups.values()].sort((a, b) => b.size - a.size)
    // Tiny countries would be unreadable slivers, so they share one group.
    const total = sorted.reduce((t, g) => t + g.size, 0), small = sorted.filter(g => g.size < total * .006)
    let shown = sorted
    if (small.length > 1) {
      const other = { name: 'Others', size: small.reduce((t, g) => t + g.size, 0), kids: small.flatMap(g => g.kids).sort((a, b) => b.size - a.size) }
      shown = [...sorted.filter(g => !small.includes(g)), other].sort((a, b) => b.size - a.size)
    }
    for (const r of squarify(shown, 0, 0, W, H)) {
      const g = h('div.grp', { style: { left: r.x + 'px', top: r.y + 'px', width: r.w - 4 + 'px', height: r.h - 4 + 'px' } })
      const head = r.w > 54 && r.h > 44 ? 18 : 0
      if (head) g.append(h('span', { title: r.item.name }, r.item.name))
      for (const t of squarify(r.item.kids, 0, head, r.w - 4, r.h - 4 - head)) {
        const { s } = t.item, v = s.change[period], w = t.w - 1.5, hh = t.h - 1.5
        if (w < 1 || hh < 1) continue
        // The percentage is six or so narrow characters at 0.72 of the symbol's size.
        const name = tag(s), change = pct(v), room = w > 46 && hh > 26, plain = Math.min(w / (name.length * (name === s.symbol ? .68 : .56) + .5), hh / 2.1, 34)
        const both = Math.min(plain, (w - 5) / (change.length * .45)), withPct = room && both >= 12.5, size = withPct ? both : plain
        g.append(h('button.tile', {
          class: matches(s) ? '' : 'fade', 'aria-label': `${s.name}, ${pct(v)}`, tabindex: w * hh > 900 ? null : '-1',
          style: { left: t.x + 'px', top: t.y + 'px', width: w + 'px', height: hh + 'px', background: heat(v, limit()), fontSize: Math.max(size, 9) + 'px' },
          onmousemove: e => tip.show(e.clientX, e.clientY, h('b', s.name), h('div', h('span.num', { class: moveClass(v) }, change), ` · ${money(s.cap)}`), h('div.muted', region === 'us' ? s.group : `${s.country} · ${s.sector}`)),
          onmouseleave: tip.hide, onclick: () => details(s),
        }, size >= 9 && h('b', name), withPct && h('i', change)))
      }
      map.append(g)
    }
  }

  function drawTable(stocks) {
    const cols = [['symbol', 'Symbol'], ['name', 'Company'], ['group', region === 'us' ? 'Sector' : 'Country'], ['price', 'Price', 1], ['d', '1 day', 1], ['w', '1 week', 1], ['m', '1 month', 1], ['y', 'This year', 1], ['cap', 'Value', 1]]
    const val = (s, k) => k in s.change ? s.change[k] ?? -Infinity : s[k]
    const rows = stocks.filter(matches).sort((a, b) => { const x = val(a, sort[0]), y = val(b, sort[0]); return (typeof x === 'string' ? x.localeCompare(y) : x - y) * sort[1] })
    fill(body, h('div.tablewrap', h('table', h('thead', h('tr', cols.map(([k, n, r]) => h('th', { class: r ? 'r' : '', 'aria-sort': sort[0] === k ? (sort[1] > 0 ? 'ascending' : 'descending') : null },
      h('button', { onclick: () => { sort = [k, sort[0] === k ? -sort[1] : r ? -1 : 1]; draw() } }, n, sort[0] === k ? (sort[1] > 0 ? ' ↑' : ' ↓') : ''))))),
      h('tbody', rows.map(s => h('tr', h('td', h('button', { onclick: () => details(s) }, h('b', s.symbol))), h('td', s.name), h('td.muted', s.group), h('td.r.num', price(s)),
        ['d', 'w', 'm', 'y'].map(p => h('td.r.num', { class: moveClass(s.change[p]) }, pct(s.change[p]))), h('td.r.num', money(s.cap)))))), !rows.length && h('div.empty', 'No company matches that search.')))
  }
  const price = s => s.price == null ? '–' : `${num(s.price, s.price < 1 ? 4 : 2)} ${s.currency || ''}`

  const details = s => dialog(close => h('div', h('h2', s.name), h('p.muted', `${s.symbol} · ${s.sector} · ${s.country}`),
    h('dl.facts', h('dt', 'Price'), h('dd.num', price(s)), PERIODS.map(([p, n]) => [h('dt', n), h('dd.num', { class: moveClass(s.change[p]) }, pct(s.change[p]))]), h('dt', 'Market value'), h('dd', money(s.cap))),
    h('div.actions', h('a.btn', { href: `https://news.google.com/search?q=${encodeURIComponent(s.name + ' stock')}`, target: '_blank', rel: 'noopener noreferrer' }, 'News'),
      h('a.btn', { href: `https://www.tradingview.com/chart/?symbol=${encodeURIComponent(s.id)}`, target: '_blank', rel: 'noopener noreferrer' }, icon('open'), 'Chart'),
      h('button.btn.main', { onclick: close }, 'Close'))), s.name)

  async function get(force) {
    const r = region
    data[r] = await api(`news/markets?region=${r}${force ? '&refresh=1' : ''}`)
    if (r === region) draw()
  }
  let wait
  const resize = new ResizeObserver(() => { clearTimeout(wait); wait = setTimeout(draw, 120) })
  resize.observe(view)
  draw()
  const loop = poll(async () => { try { await get() } catch (e) { if (!data[region]) fill(body, h('div.empty', { style: { flex: '1' } }, h('h2', "The market data didn't load"), h('p', e.message), h('button.btn', { onclick: () => loop.now() }, 'Try again'))); else throw e } }, 5 * 60000)
  return () => { loop.stop(); resize.disconnect(); clearTimeout(wait); tip.hide() }
}
