import { h, fill, icon, api, quick, toast, fail, ago, article, leadArticle, player, poll, seg, dialog, memory } from '../../lib.js'
import { markets, moveClass } from './markets.js'
import { pct, num } from '../../lib.js'

const SECTIONS = [['all', 'All'], ['us', 'US'], ['world', 'World'], ['business', 'Business'], ['tech', 'Tech'], ['saved', 'Saved']]
const PAGE = 40

function articles({ view, right }) {
  let section = memory.get('news-section', 'all'), only = '', search = '', limit = PAGE
  let data = null, saved = []
  const list = h('div'), state = h('span.small.dim')
  const picker = h('select.field', { 'aria-label': 'Source', onchange: () => { only = picker.value; limit = PAGE; draw() } })
  const find = h('input.field', { type: 'search', placeholder: 'Search headlines', 'aria-label': 'Search headlines', oninput: () => { search = find.value.trim().toLowerCase(); limit = PAGE; draw() } })
  fill(right, state, h('button.icon-btn', { title: 'Get the latest', 'aria-label': 'Get the latest', onclick: () => refresh() }, icon('refresh')),
    h('button.btn', { onclick: chooseSources }, icon('filter'), 'Sources'))
  fill(view, h('div.page', h('div.bar', { style: { marginBottom: '22px' } },
    seg(SECTIONS, section, s => { section = s; only = ''; limit = PAGE; memory.set('news-section', s); draw() }, 'Section'), picker, find), list))

  const names = () => Object.fromEntries((data?.sources || []).map(s => [s.id, s.name]))
  async function save(a) {
    const on = !saved.some(s => s.url === a.url)
    try {
      saved = (await api('news/saved', { method: 'PUT', body: { ...a, source: names()[a.source] || a.source, saved: on } })).saved
      draw()
    } catch (e) { fail(e) }
  }

  function draw() {
    if (!data) return fill(list, h('div.leads', [0, 1, 2].map(() => h('div.skeleton', { style: { height: '290px' } }))))
    const n = names(), sect = Object.fromEntries(data.sources.map(s => [s.id, s.section]))
    const keep = picker.value
    fill(picker, h('option', { value: '' }, 'Every source'), data.sources.filter(s => s.on && (section === 'all' || section === 'saved' || s.section === section)).map(s => h('option', { value: s.id }, s.name)))
    picker.value = [...picker.options].some(o => o.value === keep) ? keep : ''
    only = picker.value
    picker.hidden = section === 'saved'
    const hit = a => !search || (a.title + ' ' + a.summary).toLowerCase().includes(search)
    const items = section === 'saved' ? saved.filter(hit)
      : data.articles.filter(a => (section === 'all' || sect[a.source] === section) && (!only || a.source === only) && hit(a))
    const failed = data.sources.filter(s => s.on && s.error && !s.count)
    const last = Math.max(0, ...data.sources.map(s => s.at || 0))
    fill(state, data.loading || data.stale ? 'Updating…' : last ? `Updated ${ago(last) === 'now' ? 'just now' : ago(last) + ' ago'}` : '')
    if (!items.length) {
      return fill(list, h('div.empty', data.loading && section !== 'saved' ? [h('div.spin'), h('p', 'Collecting headlines…')]
        : section === 'saved' && !search ? [h('h2', 'Nothing saved yet'), h('p', 'Use the bookmark on any headline to keep it here.')]
        : [h('h2', 'No headlines match'), h('p', search ? 'Try a different word.' : 'Try another section or source.')]))
    }
    const lead = section === 'saved' || search ? [] : pickLeads(items)
    const rest = items.filter(a => !lead.includes(a))
    const isSaved = new Set(saved.map(s => s.url))
    fill(list, failed.length > 0 && h('div.note', { style: { marginBottom: '20px' } }, `Couldn't load ${failed.map(s => s.name).join(', ')}. It'll be tried again shortly.`),
      lead.length === 3 && h('div.leads', lead.map(a => leadArticle(a, n[a.source]))),
      h('div.articles', rest.slice(0, limit).map(a => article(a, n[a.source] || a.source, { saved: isSaved.has(a.url), onsave: save }))),
      rest.length > limit && h('div', { style: { textAlign: 'center', marginTop: '26px' } }, h('button.btn', { onclick: () => { limit += PAGE; draw() } }, 'Show more')))
  }

  /** The newest stories with pictures, from three different outlets where possible. */
  function pickLeads(items) {
    const pics = items.slice(0, 80).filter(a => a.image), out = []
    const words = a => new Set(a.title.toLowerCase().match(/[a-z]{5,}/g)?.map(w => w.slice(0, 5)))
    const same = (a, b) => { const x = words(a); return [...words(b)].filter(w => x.has(w)).length > 1 }
    for (const a of pics) if (out.length < 3 && !out.some(o => o.source === a.source || same(o, a))) out.push(a)
    for (const a of pics) if (out.length < 3 && !out.includes(a)) out.push(a)
    return out.length === 3 ? out : []
  }

  async function chooseSources() {
    if (!data) return
    const hidden = new Set(data.sources.filter(s => !s.on).map(s => s.id))
    let changed = false
    await dialog(close => h('div', h('h2', 'News sources'), h('p.muted', 'Untick anything you don\'t want to see.'),
      h('div.srcs', SECTIONS.slice(1, 5).map(([id, name]) => [h('h3', name), data.sources.filter(s => s.section === id).map(s => h('label',
        h('input', { type: 'checkbox', checked: s.on, onchange: e => { changed = true; e.target.checked ? hidden.delete(s.id) : hidden.add(s.id) } }), s.name,
        h('small', s.error ? s.error : s.on ? `${s.count} stories` : '')))])),
      h('div.actions', h('button.btn.main', { onclick: close }, 'Done'))), 'News sources')
    if (!changed) return
    try { await api('news/hidden', { method: 'PUT', body: { hidden: [...hidden] } }); loop.now() } catch (e) { fail(e) }
  }

  async function get(force) {
    const [d, s] = await Promise.all([force ? api('news/articles?refresh=1') : quick('news/articles'), saved.length ? null : api('news/saved')])
    data = d
    if (s) saved = s.saved
    // Redrawing under the pointer would move what the user is about to click.
    draw()
    return d.stale ? 'stale' : d.loading > 0
  }
  const refresh = () => get(true).then(() => setTimeout(() => loop.now(), 1200)).catch(fail)
  draw()
  const loop = poll(() => get(false), 5 * 60000)
  return () => loop.stop()
}

function live({ view }) {
  view.classList.add('fill')
  const screen = h('div.screen', h('p', 'Checking who is live…')), caption = h('div.caption'), clips = h('div.clips')
  const side = h('div.channels', { role: 'group', 'aria-label': 'Channels' })
  fill(view, h('div.live', h('div.stage', screen, caption, clips), side))
  let channels = [], current = null, playing = null

  function play(video, title) {
    if (playing === video) return
    playing = video
    fill(screen, player(video, title))
  }
  function choose(c) {
    current = c.id
    memory.set('channel', c.id)
    const now = c.now
    if (now?.live) play(now.video, now.title || c.name)
    else { playing = null; fill(screen, h('p', now ? `${c.name} isn't streaming on YouTube right now. Pick a clip below.` : c.loading ? `Checking ${c.name}…` : `Couldn't check ${c.name}: ${c.error}.`)) }
    draw()
  }
  function draw() {
    const c = channels.find(x => x.id === current)
    fill(side, ['US', 'Business', 'World'].map(r => [h('h2', r === 'US' ? 'United States' : r), channels.filter(x => x.region === r).map(x =>
      h('button.chan', { class: x.now?.live ? 'on' : '', 'aria-pressed': String(x.id === current), onclick: () => choose(x) },
        h('span.dot'), h('b', x.name), x.now?.live ? h('em', 'Live') : h('span'),
        h('small', x.now?.live ? x.now.title : x.now ? 'Not live. Latest clips' : x.loading ? 'Checking…' : x.error || '')))]))
    if (!c) { if (channels.length && !channels.some(x => x.loading) && !screen.querySelector('button,iframe')) fill(screen, h('p', 'Pick a channel to start watching.')); return }
    fill(caption, h('h2', c.now?.live && playing === c.now.video ? c.now.title : c.name),
      h('a.btn', { href: c.page, target: '_blank', rel: 'noopener noreferrer' }, icon('open'), `Open ${c.name}'s own page`))
    fill(clips, (c.now?.live ? [] : c.now?.clips || []).map(v => h('button.clip', { 'aria-pressed': String(playing === v.video), onclick: () => { play(v.video, v.title); draw(); view.querySelector('.stage').scrollTo({ top: 0 }) } },
      h('img', { src: `https://i.ytimg.com/vi/${v.video}/mqdefault.jpg`, alt: '', loading: 'lazy' }), h('span', v.title), h('small.dim', ago(v.time)))))
  }
  const loop = poll(async () => {
    const d = await api('news/live')
    channels = d.channels
    const c = channels.find(x => x.id === current)
    // Show the last channel's name straight away, but never start sound by itself.
    if (!current) {
      const last = [channels.find(x => x.id === memory.get('channel')), ...channels].find(x => x?.now?.live)
      if (last && !screen.querySelector('button')) fill(screen, h('button.btn.main', { onclick: () => choose(last) }, icon('play'), `Watch ${last.name}`))
    } else if (c && !playing && c.now?.live) choose(c)
    else if (c && !playing && c.now) choose(c)
    draw()
    return d.loading > 0
  }, 5 * 60000)
  return () => loop.stop()
}

export default {
  tabs: [['articles', 'Articles'], ['live', 'Live TV'], ['markets', 'Markets']],
  mount(o) { return { articles, live, markets }[o.tab](o) },
  widgets({ card }) {
    const list = h('div', [0, 1, 2, 3].map(() => h('div.skeleton', { style: { height: '62px', margin: '12px 0' } })))
    const ticks = h('div.ticks')
    card(0, 'Headlines', ['#/news/articles', 'All news'], list)
    const m = card(1, 'Markets', ['#/news/markets', 'Heatmap'], ticks)
    const loop = poll(async () => {
      const d = await quick('news/articles')
      const names = Object.fromEntries(d.sources.map(s => [s.id, s.name])), per = {}, top = []
      for (const a of d.articles) if (top.length < 7 && (per[a.source] = (per[a.source] || 0) + 1) < 2) top.push(a)
      if (top.length) fill(list, top.map(a => article(a, names[a.source], { summary: false })))
      else if (!d.loading) fill(list, h('p.muted', 'No headlines came through. Check the tablet\'s internet connection.'))
      return d.stale ? 'stale' : d.loading > 0
    }, 10 * 60000)
    const loop2 = poll(async () => {
      try {
        const { indices } = await api('news/indices')
        const want = ['SP:SPX', 'NASDAQ:IXIC', 'DJ:DJI', 'EGX:EGX30', 'TVC:GOLD', 'BITSTAMP:BTCUSD', 'TVC:UKOIL', 'FX_IDC:USDEGP']
        fill(ticks, want.map(w => indices.find(i => i.id === w)).filter(Boolean).map(i => h('div', i.name, h('b.num', num(i.price)), h('span.num', { class: moveClass(i.change) }, pct(i.change)))))
      } catch (e) { if (!ticks.children.length) fill(ticks, h('p.muted', 'Market data isn\'t available right now.')) }
    }, 5 * 60000)
    return () => { loop.stop(); loop2.stop() }
  },
}
