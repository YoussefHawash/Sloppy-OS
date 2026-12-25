import { h, fill, icon, api, quick, fail, toast, dialog, memory, poll } from '../../lib.js'

const HOPE = ['dim', 'some', 'full'] // how much of the cost the funding covers
const plain = s => s.toLowerCase().normalize('NFD').replace(/\p{Diacritic}/gu, '').replace(/&/g, 'and')
const today = () => new Date().toLocaleDateString('en-CA')
const month = d => new Date(d + 'T12:00').toLocaleDateString('en-GB', { month: 'short', year: 'numeric' })
const out = (url, name) => url && h('a.out', { href: url, target: '_blank', rel: 'noopener noreferrer' }, name, icon('open'))

/* When applications for Fall 2028 open, judged from last year's dates. */
const opens = p => p.round?.[0].slice(0, 7) || (p.country === 'us' ? '2027-09' : 'later')
const isSoon = p => { const now = today(); return p.round ? now >= p.round[0] && now <= p.round[1] : false }
function opening(p) {
  const now = today()
  if (!p.round) return p.country !== 'us' ? 'Check from Sep 2027' : now < '2027-09-01' ? 'Likely Sep 2027' : 'Check if open'
  return now < p.round[0] ? month(p.round[0]) : now <= p.round[1] ? 'Should be open now' : 'Likely closed'
}
const isSpace = p => p.fields.includes(7)
const byOpening = (a, b) => isSpace(b) - isSpace(a) || opens(a).localeCompare(opens(b))

/* One copy of the content and the progress, shared by the tabs and Home. */
let data = null, mine = { saved: [], tasks: [] }, content = '', edits = 0
async function load() {
  const before = edits
  const [d, m] = await Promise.all([quick('atlas/data'), api('atlas/progress')])
  const text = JSON.stringify(d.programs, (k, v) => k === 'words' ? undefined : v) + JSON.stringify([d.stages, d.awards])
  if (text !== content) {
    data = d; content = text
    for (const p of d.programs) p.words = plain([p.degree, p.name, p.uni, p.full, p.city, d.countries[p.country], p.find, p.summary, ...p.fields.map(i => d.fields[i])].join(' '))
  }
  if (before === edits) mine = m // else something was ticked meanwhile, and this answer may miss it
  return d.stale ? 'stale' : false
}
const has = (kind, id) => mine[kind].includes(id)
/** Shows the change at once, then stores it. Changes are sent one after the other. */
let line = Promise.resolve()
function mark(kind, id, on, redraw) {
  const flip = on => { mine = { ...mine, [kind]: on ? [...mine[kind].filter(i => i !== id), id] : mine[kind].filter(i => i !== id) } }
  edits++; flip(on); redraw()
  line = line.then(() => api('atlas/progress', { method: 'PATCH', body: { kind, id, on } })).then(() => { edits++ }).catch(e => { flip(!on); redraw(); fail(e) })
}
const savedPrograms = () => mine.saved.map(k => data.programs.find(p => p.key === k)).filter(Boolean)
const doneIn = s => s.tasks.filter(t => has('tasks', t.id)).length
const currentStage = () => { const i = data.stages.findIndex(s => doneIn(s) < s.tasks.length); return i < 0 ? data.stages.length - 1 : i }

const chip = f => h('span.fund.' + HOPE[f.level], f.type)
const place = p => `${p.city}, ${data.countries[p.country]}`
function bookmark(p, redraw) {
  const on = has('saved', p.key), text = on ? 'Remove from saved' : 'Save program'
  return h('button.icon-btn.keep', { type: 'button', class: on ? 'on' : '', title: text, 'aria-label': `${text}: ${p.name}, ${p.uni}`, 'aria-pressed': String(on), onclick: e => { e.stopPropagation(); mark('saved', p.key, !on, redraw) } }, icon('save'))
}
const task = (t, redraw) => h('label.task', { class: has('tasks', t.id) ? 'done' : '' },
  h('input.check', { type: 'checkbox', checked: has('tasks', t.id), 'data-id': t.id, onchange: e => mark('tasks', t.id, e.target.checked, redraw) }), h('span', t.label))
/** Redraws `el` without losing the keyboard focus on a tick box. */
function redrawn(el, ...kids) {
  const id = el.contains(document.activeElement) && document.activeElement.dataset.id
  fill(el, ...kids)
  if (id) [...el.querySelectorAll('[data-id]')].find(x => x.dataset.id === id)?.focus({ preventScroll: true })
}

/* Plan */
function plan({ view }) {
  let at = currentStage()
  const steps = h('div.stages', { role: 'group', 'aria-label': 'Stages' }), stage = h('section.panel.stage'), next = h('section')
  fill(view, h('div.page.plan', steps, h('div.planrow', stage, next),
    h('p.hint', h('b', 'Dreaming of SpaceX? '), 'US export rules usually limit its jobs to US citizens, green card holders, refugees and asylees. If that\'s not you, aim for satellite companies in Europe first. ', out(data.spacex, 'SpaceX jobs'))))
  function draw() {
    redrawn(steps, data.stages.map((s, i) => {
      const n = doneIn(s), all = s.tasks.length
      return h('button.stagebtn', { class: n === all ? 'done' : '', 'data-id': 'stage' + i, 'aria-pressed': String(i === at), onclick: () => { at = i; draw() } },
        h('span.barline', h('i', { style: { width: n / all * 100 + '%' } })), h('b', s.name), h('small', s.date), h('small.num', { 'aria-label': `${n} of ${all} done` }, `${n}/${all}`))
    }))
    const s = data.stages[at]
    redrawn(stage, h('h2', s.name), h('p.muted', s.text), h('div.tasks', s.tasks.map(t => task(t, draw))))
    const list = savedPrograms().sort((a, b) => opens(a).localeCompare(opens(b)))
    fill(next, h('header', h('h2', 'Your saved programs'), list.length > 0 && h('a.muted.small', { href: '#/atlas/saved' }, 'See all')),
      list.length ? list.slice(0, 5).map(p => h('div.mini', h('div.txt', h('div', p.name), h('div.small.dim', p.uni)), h('span.small.muted', opening(p))))
        : [h('p.muted', 'Bookmark programs you like and they\'ll show here, the first to open on top.'), h('a.btn', { href: '#/atlas/programs' }, 'Find programs')])
  }
  draw()
  return draw
}

/* Programs and Saved share the list and the details beside it. */
let open = null
const filters = { q: '', field: '', country: '', opens: '', fund: '' }
function programs({ view }, onlySaved) {
  view.classList.add('fill')
  const list = h('div.rows'), look = h('aside.look'), count = h('p.count', { 'aria-live': 'polite' })
  const pick = (key, label, options) => {
    const el = h('select.field', { 'aria-label': label, onchange: () => { filters[key] = el.value; draw(true) } }, options.map(([v, n]) => h('option', { value: v }, n)))
    el.value = filters[key]
    return el
  }
  const months = [...new Set(data.programs.map(opens))].sort()
  const find = h('input.field', { type: 'search', value: filters.q, placeholder: 'Search programs', 'aria-label': 'Search programs', oninput: () => { filters.q = find.value; draw(true) } })
  const bar = onlySaved ? h('div.bar', count, h('button.btn', { onclick: download, style: { marginLeft: 'auto' } }, icon('download'), 'Download as a spreadsheet'))
    : h('div.bar', find,
      pick('field', 'Subject', [['', 'Any subject'], ...[7, 0, 1, 2, 3, 4, 5, 6].map(i => [String(i), data.fields[i]])]),
      pick('country', 'Country', [['', 'Any country'], ...Object.entries(data.countries).filter(([k]) => data.programs.some(p => p.country === k)).sort((a, b) => a[1].localeCompare(b[1]))]),
      pick('opens', 'When applications open', [['', 'Opens any time'], ...months.map(m => [m, m === 'later' ? 'Date not confirmed' : 'Opens ' + month(m + '-01')])]),
      pick('fund', 'Funding', [['', 'Any funding'], ...[...new Set(data.programs.map(p => p.fund.type))].sort().map(f => [f, f])]), count)
  const left = h('div.found', bar, list)
  fill(view, h('div.atlas', left, look))

  const chosen = () => {
    if (onlySaved) return savedPrograms().sort((a, b) => opens(a).localeCompare(opens(b)))
    const words = plain(filters.q.trim()).split(/\s+/)
    return data.programs.filter(p => (!filters.field || p.fields.includes(+filters.field)) && (!filters.country || p.country === filters.country)
      && (!filters.opens || opens(p) === filters.opens) && (!filters.fund || p.fund.type === filters.fund) && words.every(w => p.words.includes(w))).sort(byOpening)
  }
  function show(p, focus) { open = p?.key || null; draw(); if (focus && p) look.querySelector('.close')?.focus({ preventScroll: true }) }
  function draw(top) {
    const items = chosen()
    bar.hidden = onlySaved && !items.length
    count.textContent = `${items.length} ${items.length === 1 ? 'program' : 'programs'}`
    redrawn(list, items.length ? [h('div.row.headrow', h('span', 'Program'), h('span', 'Where'), h('span', 'Applications open'), h('span', 'Funding to apply for'), h('span')),
      items.map(p => h('div.row', { class: p.key === open ? 'on' : '', onclick: () => show(p) },
        h('div.name', h('button', { type: 'button', 'data-id': p.key, onclick: e => { e.stopPropagation(); show(p, true) } }, p.name), h('small', p.uni, h('span.where', ` · ${place(p)}`))),
        h('span', place(p)), h('span', { class: isSoon(p) ? 'up' : p.round ? '' : 'dim' }, opening(p)), h('span', chip(p.fund)), bookmark(p, draw)))]
      : h('div.empty', onlySaved ? [h('h2', 'No saved programs yet'), h('p', 'Use the bookmark on a program to keep it here.'), h('a.btn', { href: '#/atlas/programs' }, 'Find programs')]
        : [h('h2', 'No programs match'), h('p', 'Try another word or fewer filters.'), h('button.btn', { onclick: clear }, 'Clear filters')]))
    if (top) left.scrollTop = 0
    const p = data.programs.find(x => x.key === open)
    look.hidden = !p
    if (p && look.dataset.key !== p.key + has('saved', p.key)) {
      const same = look.dataset.key?.startsWith(p.key + (has('saved', p.key) ? 'false' : 'true')), y = look.scrollTop
      look.dataset.key = p.key + has('saved', p.key)
      fill(look, details(p, draw, () => show(null)))
      look.scrollTop = same ? y : 0
    } else if (!p) delete look.dataset.key
  }
  function clear() {
    for (const k of Object.keys(filters)) filters[k] = ''
    find.value = ''
    for (const s of bar.querySelectorAll('select')) s.value = ''
    draw(true)
  }
  const esc = e => { if (e.key === 'Escape' && open && !document.querySelector('dialog[open]')) show(null) }
  addEventListener('keydown', esc)
  draw()
  return Object.assign(() => draw(), { stop: () => removeEventListener('keydown', esc) })
}

function details(p, redraw, close) {
  const on = has('saved', p.key), f = p.fund
  const facts = [['Applications open', opening(p)], ['Apply', p.dates], ['Funding', f.type],
    p.rate && [p.rate.offer ? 'Offer rate' : 'Acceptance rate', `${p.rate.value} (${p.rate.year.toLowerCase()})`], p.rank && ['World rank', '#' + p.rank.value]].filter(Boolean)
  return [h('header', h('span.muted', place(p)), h('button.icon-btn.close', { type: 'button', 'aria-label': 'Close details', title: 'Close', onclick: close }, icon('close'))),
    h('h2', `${p.degree} ${p.name}`), h('p.uni', p.full), h('p.muted', p.summary),
    h('div.bar', h('button.btn', { class: on ? '' : 'main', 'aria-pressed': String(on), onclick: () => mark('saved', p.key, !on, redraw) }, icon('save'), on ? 'Saved' : 'Save'), h('a.btn', { href: p.url, target: '_blank', rel: 'noopener noreferrer' }, icon('open'), 'Program website')),
    h('dl', facts.map(([k, v]) => h('div', h('dt', k), h('dd', v)))),
    h('section', h('h3', 'Requirements'), h('p', p.academic), h('p', p.materials), h('p', h('b', 'Tip: '), p.tip), h('div.outs', out(p.req, 'Official requirements'), p.other && out(...p.other))),
    h('section', h('h3', 'Funding'), h('p', h('b', f.name + '. '), f.text, ' ', f.how), h('div.outs', out(f.url, 'Funding page'))),
    h('section', h('h3', 'Dates and sources'), h('p', p.timing, ' Fall 2028 dates are estimates.'), p.rate && h('p', `Rate: ${p.rate.note}.`), p.rank && h('p', 'Rank: QS World University Rankings 2027, for the whole university.'),
      h('div.outs', out(p.source, 'Admissions'), p.rate && out(p.rate.url, 'Rate source'), p.rank && out(p.rank.url, 'QS ranking')))]
}

function download() {
  const rows = [['Program', 'University', 'Country', 'Opens', 'Apply', 'Funding', 'Acceptance rate', 'Requirements', 'Documents', 'Program link', 'Funding link'],
    ...savedPrograms().map(p => [`${p.degree} ${p.name}`, p.uni, data.countries[p.country], opening(p), p.dates, `${p.fund.type}: ${p.fund.name}`, p.rate ? `${p.rate.value} (${p.rate.year})` : '', p.academic, p.materials, p.url, p.fund.url])]
  // The mark at the start tells Excel that the file is UTF-8.
  const csv = '﻿' + rows.map(r => r.map(v => `"${String(v).replaceAll('"', '""')}"`).join(',')).join('\r\n')
  const a = h('a', { href: URL.createObjectURL(new Blob([csv], { type: 'text/csv;charset=utf-8' })), download: 'Grad-Atlas-saved.csv' })
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 2000)
}

/* Scholarships */
function scholarships({ view }) {
  fill(view, h('div.page', h('p.muted.lede', 'The biggest ones to aim for: they cover full tuition or more. Each program lists its own funding too.'),
    h('div.awards', data.awards.map(a => h('article.panel.award', h('header', h('div', h('h2', a.name), h('p.small.dim', `${a.place} · ${a.date}`)), chip(a)), h('p', a.text), h('p.muted', a.how), h('div.outs', out(a.url, 'Official page')))))))
}

/* Progress made in the original Grad Atlas file sits in that browser. A bookmark copies it out. */
const COPY = `javascript:(()=>{const o={};for(const k of Object.keys(localStorage))if(/^gradAtlas-/.test(k))o[k]=localStorage[k];prompt('Copy this, then paste it into Sloppy Web:',JSON.stringify(o))})()`
function readOld(text) {
  const all = JSON.parse(text), get = k => JSON.parse(all[k] ?? 'null')
  const v3 = get('gradAtlas-v3')
  if (v3) return { saved: v3.saved || [], tasks: v3.tasks || [] }
  const v1 = get('gradAtlas-v1'), space = get('gradAtlas-space-v1')
  if (!v1 && !space) throw new Error('nothing to bring over')
  const ticks = new Set([...(v1?.tasks || []), ...(space || [])])
  return { saved: (v1?.version === 2 ? v1.saved : (v1?.saved || []).map(i => data.oldPrograms[i])).filter(Boolean),
    tasks: data.stages.flatMap(s => s.tasks).filter(t => t.old.some(id => ticks.has(id))).map(t => t.id) }
}
function bring(redraw) {
  const box = h('textarea.field', { rows: 4, placeholder: 'Paste it here', 'aria-label': 'Copied progress', style: { width: '100%' } })
  const button = h('a.btn.main.mark', { onclick: e => { e.preventDefault(); toast('Drag this button to your bookmarks bar.') } }, 'Copy Grad Atlas progress')
  button.setAttribute('href', COPY)
  return dialog(close => h('div', h('h2', 'Bring over your old progress'),
    h('p.muted', 'Ticks and saved programs from the old Grad Atlas file are still in the browser you used. This adds them to what you have here.'),
    h('ol.how', h('li', h('span', 'Drag this to your bookmarks bar:'), h('div', button)),
      h('li', h('span', 'Open the old Grad Atlas file, click that bookmark, and copy the text it shows.')),
      h('li', h('span', 'Paste the text here:'), box)),
    h('div.actions', h('button.btn', { onclick: close }, 'Cancel'), h('button.btn.main', {
      onclick: async () => {
        let old
        try { old = readOld(box.value) } catch { return toast("That text isn't Grad Atlas progress. Copy all of it and try again.", { bad: true }) }
        try {
          const both = k => [...new Set([...mine[k], ...old[k]])]
          mine = await api('atlas/progress', { method: 'PUT', body: { saved: both('saved'), tasks: both('tasks') } })
          close(); redraw(); toast(`Brought over ${old.saved.length} saved programs and ${old.tasks.length} ticks.`)
        } catch (e) { fail(e) }
      },
    }, 'Bring it over'))), 'Bring over your old progress')
}

export default {
  tabs: [['plan', 'Plan'], ['programs', 'Programs'], ['scholarships', 'Scholarships'], ['saved', 'Saved']],
  mount(o) {
    let draw = null, gone = false
    const show = () => {
      if (gone) return
      draw?.stop?.()
      draw = { plan, programs, scholarships, saved: o => programs(o, true) }[o.tab](o) || (() => {})
      fill(o.right, h('span.small.dim.estimate', 'Dates are estimates. Check the official page before you apply.'),
        o.tab === 'plan' && h('button.btn.quiet', { onclick: () => bring(() => draw()) }, 'Bring over old progress'))
    }
    if (data) show()
    else fill(o.view, h('div.empty', { style: { flex: '1' } }, h('div.spin')))
    const get = async () => {
      const had = data && content, before = JSON.stringify(mine)
      const again = await load()
      // Redraw only for a real change: the page may hold a scroll position or a search.
      if (had !== content || !draw) show()
      else if (!gone && before !== JSON.stringify(mine)) draw()
      if (again) await get()
    }
    get().catch(e => { if (gone) return; if (data) fail(e); else fill(o.view, h('div.empty', { style: { flex: '1' } }, h('h2', "Grad Atlas didn't load"), h('p', e.message))) })
    return () => { gone = true; draw?.stop?.() }
  },
  widgets({ card }) {
    const box = h('div', h('div.skeleton', { style: { height: '120px' } }))
    card(1, 'Grad Atlas', ['#/atlas/plan', 'Plan'], box)
    const draw = () => {
      const s = data.stages[currentStage()], left = s.tasks.filter(t => !has('tasks', t.id))
      const next = savedPrograms().filter(p => p.round && p.round[0] > today()).sort((a, b) => a.round[0].localeCompare(b.round[0]))[0]
      redrawn(box, h('p.small.muted', { style: { marginBottom: '6px' } }, `${s.name}, ${s.date}`), left.length ? left.slice(0, 4).map(t => task(t, draw)) : h('p.muted', 'Every step is done.'),
        next && h('div.mini', { style: { marginTop: '8px' } }, h('div.txt', h('a', { href: '#/atlas/saved' }, next.name), h('div.small.dim', next.uni)), h('span.small.muted', 'Opens ' + opening(next))))
    }
    const loop = poll(async () => { const again = await load().catch(e => { if (!data) fill(box, h('p.muted', e.message)); return 'failed' }); if (again !== 'failed') draw(); return again === 'stale' && again }, 10 * 60000)
    return () => loop.stop()
  },
}
