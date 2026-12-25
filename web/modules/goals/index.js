import { h, fill, icon, api, fail, toast, memory } from '../../lib.js'

const today = () => { const d = new Date(); return new Date(d.getFullYear(), d.getMonth(), d.getDate()) }
const daysLeft = due => { const [y, m, d] = due.split('-').map(Number); return Math.round((new Date(y, m - 1, d) - today()) / 86400000) }
export function dueText(due) {
  const n = daysLeft(due)
  if (n < 0) return [`${-n} ${n === -1 ? 'day' : 'days'} late`, 'late']
  if (n === 0) return ['Due today', 'soon']
  if (n === 1) return ['Due tomorrow', 'soon']
  if (n < 14) return [`Due in ${n} days`, n < 7 ? 'soon' : '']
  const [y, m, d] = due.split('-').map(Number)
  return ['Due ' + new Date(y, m - 1, d).toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: y === new Date().getFullYear() ? undefined : 'numeric' }), '']
}
const byDue = (a, b) => (a.due || '9999').localeCompare(b.due || '9999')

function mount({ view, right }) {
  let goals = null, area = null, showDone = memory.get('goals-done', false), dragged = null
  const open = new Set(memory.get('goals-open', []))
  const list = h('div'), rail = h('div.rail')
  const name = h('input.field', { placeholder: 'Add a goal', 'aria-label': 'New goal', maxlength: 300 })
  fill(right, h('a.btn.quiet', { href: '/api/goals/export', download: 'goals.json' }, 'Download a copy'))
  fill(view, h('div.page', h('div.goals', h('div', h('form.newgoal', { onsubmit: create }, name, h('button.btn.main', icon('plus'), 'Add')), list), rail)))

  const call = async (path, method, body) => {
    try { return await api('goals/' + path, { method, body }) } catch (e) { fail(e); await load().catch(() => {}); return null }
  }
  const put = g => { const i = goals.findIndex(x => x.id === g.id); i < 0 ? goals.push(g) : goals[i] = g; draw() }
  const patch = async (path, body) => { const g = await call(path, 'PATCH', body); if (g) put(g); return g }
  const toggle = id => { open.has(id) ? open.delete(id) : open.add(id); memory.set('goals-open', [...open].slice(-100)) }

  async function create(e) {
    e.preventDefault()
    if (!name.value.trim()) return name.focus()
    const g = await call('goals', 'POST', { title: name.value, area: area || '' })
    if (!g) return
    name.value = ''
    toggle(g.id); put(g)
    list.querySelector(`[data-goal="${g.id}"] .add input`)?.focus()
  }
  async function finish(g, done) {
    const was = g.done
    if (await patch(`goals/${g.id}`, { done }) && done && !was) toast(`Done: ${g.title}`, { action: 'Undo', onaction: () => patch(`goals/${g.id}`, { done: false }) })
  }
  async function remove(g) {
    if (!await call(`goals/${g.id}`, 'DELETE')) return
    goals = goals.filter(x => x.id !== g.id); draw()
    toast('Goal deleted.', { action: 'Undo', time: 9000, onaction: async () => { const back = await call(`goals/${g.id}/restore`, 'POST', {}); if (back) put(back) } })
  }
  async function dropOn(target) {
    if (!dragged || dragged === target.id) return
    const line = goals.filter(g => !g.done).sort((a, b) => a.position - b.position)
    const from = line.findIndex(g => g.id === dragged), to = line.findIndex(g => g.id === target.id)
    const near = line[to + (from < to ? 1 : -1)]
    const position = near ? (target.position + near.position) / 2 : target.position + (from < to ? 1 : -1)
    await patch(`goals/${dragged}`, { position })
  }

  const stepRow = (g, s) => {
    const field = h('input', { type: 'text', value: s.title, 'aria-label': 'Step', maxlength: 300, onkeydown: e => { if (e.key === 'Enter') field.blur(); if (e.key === 'Escape') { field.value = s.title; field.blur() } }, onchange: () => { field.value.trim() ? patch(`steps/${s.id}`, { title: field.value }) : field.value = s.title } })
    return h('div.step', { class: s.done ? 'done' : '' },
      h('input.check.sm', { type: 'checkbox', checked: !!s.done, 'aria-label': `Done: ${s.title}`, onchange: e => patch(`steps/${s.id}`, { done: e.target.checked }) }), field,
      h('button.icon-btn', { 'aria-label': `Delete step ${s.title}`, title: 'Delete step', onclick: async () => { const r = await call(`steps/${s.id}`, 'DELETE'); if (r) put(r) } }, icon('close')))
  }
  function body(g) {
    const add = h('input', { type: 'text', placeholder: 'Add a step', 'aria-label': 'Add a step', maxlength: 300 })
    const adding = async e => {
      e.preventDefault()
      if (!add.value.trim()) return
      const r = await call(`goals/${g.id}/steps`, 'POST', { title: add.value })
      if (r) { add.value = ''; put(r); list.querySelector(`[data-goal="${g.id}"] .add input`)?.focus() }
    }
    const areas = [...new Set(goals.map(x => x.area).filter(Boolean))]
    return h('div.bodyx', h('div', g.steps.map(s => stepRow(g, s)), h('form.step.add', { onsubmit: adding }, icon('plus'), add)),
      h('div.details',
        h('label.wide', 'Goal', h('input.field', { value: g.title, maxlength: 300, onchange: e => e.target.value.trim() ? patch(`goals/${g.id}`, { title: e.target.value }) : e.target.value = g.title })),
        h('label', 'Due date', h('input.field', { type: 'date', value: g.due || '', onchange: e => patch(`goals/${g.id}`, { due: e.target.value || null }) })),
        h('label', 'Area', h('input.field', { value: g.area, placeholder: 'Study, health, money…', list: 'areas', maxlength: 40, onchange: e => patch(`goals/${g.id}`, { area: e.target.value }) }), h('datalist', { id: 'areas' }, areas.map(a => h('option', { value: a })))),
        h('label.wide', 'Notes', h('textarea.field', { rows: 3, value: g.notes, onchange: e => patch(`goals/${g.id}`, { notes: e.target.value }) })),
        h('div.wide', h('button.btn.quiet.danger', { onclick: () => remove(g), style: { marginLeft: '-14px' } }, icon('trash'), 'Delete goal'))))
  }
  function card(g) {
    const n = g.steps.filter(s => s.done).length, all = g.steps.length, isOpen = open.has(g.id), due = g.due && !g.done && dueText(g.due)
    const el = h('section.goal', {
      class: (g.done ? 'done ' : '') + (isOpen ? 'open' : ''), 'data-goal': g.id, draggable: g.done || isOpen ? null : 'true',
      ondragstart: e => { dragged = g.id; e.dataTransfer.effectAllowed = 'move'; el.classList.add('drag') }, ondragend: () => { dragged = null; el.classList.remove('drag') },
      ondragover: e => { if (dragged && dragged !== g.id && !g.done) { e.preventDefault(); el.classList.add('over') } }, ondragleave: () => el.classList.remove('over'),
      ondrop: e => { e.preventDefault(); el.classList.remove('over'); dropOn(g) },
    }, h('header', { onclick: e => { if (!e.target.closest('input,button')) { toggle(g.id); draw() } } },
      h('input.check', { type: 'checkbox', checked: !!g.done, 'aria-label': `Finished: ${g.title}`, onchange: e => finish(g, e.target.checked) }),
      h('div.what', h('h3', g.title), (due || g.area || all > 0) && h('div.sub', due && h('span', { class: due[1] }, due[0]), g.area && h('span', g.area), all > 0 && h('span', `${n} of ${all} ${all === 1 ? 'step' : 'steps'}`))),
      all > 0 ? h('div.progress', { 'aria-hidden': 'true' }, h('i', { style: { width: n / all * 100 + '%' } })) : h('span'),
      h('button.icon-btn', { 'aria-expanded': String(isOpen), 'aria-label': `${isOpen ? 'Close' : 'Open'} ${g.title}`, onclick: () => { toggle(g.id); draw() } }, h('span.turn', { style: { display: 'grid' } }, icon('right')))),
      isOpen && body(g))
    return el
  }

  function draw() {
    // Keep what's being typed in another field when one change redraws the list.
    const f = document.activeElement, keep = f && list.contains(f) && f.closest('[data-goal]')
    const at = keep && [keep.dataset.goal, [...keep.querySelectorAll('input,textarea,button')].indexOf(f), f.value, f.selectionStart]
    if (area && !goals.some(g => g.area === area)) area = null
    const mine = goals.filter(g => !area || g.area === area)
    const now = mine.filter(g => !g.done).sort((a, b) => a.position - b.position), done = mine.filter(g => g.done).sort((a, b) => b.done - a.done)
    fill(list, now.map(card),
      !now.length && h('div.empty', goals.some(g => g.done) ? [h('h2', 'All done here'), h('p', 'Add your next goal above.')] : [h('h2', 'What do you want to get done?'), h('p', 'Add a goal above, then break it into steps you can check off.')]),
      done.length > 0 && [h('button.donehead', { 'aria-expanded': String(showDone), onclick: () => { showDone = !showDone; memory.set('goals-done', showDone); draw() } }, icon(showDone ? 'down' : 'right'), `Finished (${done.length})`), showDone && done.map(card)])
    const areas = [...new Set(goals.map(g => g.area).filter(Boolean))].sort(), left = goals.filter(g => !g.done)
    const next = left.filter(g => g.due).sort(byDue).slice(0, 6)
    fill(rail, next.length > 0 && h('section', h('h2', 'Coming up'), next.map(g => h('div.mini', h('div.txt', h('div', g.title), h('div.small', { class: { late: 'down', soon: 'muted' }[dueText(g.due)[1]] || 'dim' }, dueText(g.due)[0]))))),
      areas.length > 0 && h('section.areas', h('h2', 'Areas'), [[null, 'All goals'], ...areas.map(a => [a, a])].map(([id, n]) => h('button', { 'aria-pressed': String(area === id), onclick: () => { area = id; draw() } }, n, h('span.num.dim', left.filter(g => id === null || g.area === id).length)))))
    if (at) {
      const el = [...list.querySelector(`[data-goal="${at[0]}"]`)?.querySelectorAll('input,textarea,button') || []][at[1]]
      if (el && el !== document.activeElement) {
        el.focus({ preventScroll: true })
        if (el.type === 'text' && at[2] !== el.value && !el.closest('.add')) return
        if (at[3] != null && el.setSelectionRange) try { el.setSelectionRange(at[3], at[3]) } catch {}
      }
    }
  }
  async function load() { goals = (await api('goals/list')).goals; draw() }
  const again = () => { if (!document.hidden && goals && !view.contains(document.activeElement)) load().catch(() => {}) }
  document.addEventListener('visibilitychange', again)
  load().catch(e => { fail(e); fill(list, h('div.empty', h('h2', "Your goals didn't load"), h('button.btn', { onclick: () => load().catch(fail) }, 'Try again'))) })
  return () => document.removeEventListener('visibilitychange', again)
}

export default {
  mount,
  widgets({ card }) {
    const box = h('div', h('div.skeleton', { style: { height: '110px' } }))
    card(1, 'Goals', ['#/goals', 'All goals'], box)
    const draw = goals => {
      const left = goals.filter(g => !g.done).sort((a, b) => byDue(a, b) || a.position - b.position).slice(0, 5)
      const set = async (path, done) => { try { await api('goals/' + path, { method: 'PATCH', body: { done } }); draw((await api('goals/list')).goals) } catch (e) { fail(e) } }
      fill(box, left.map(g => {
        const next = g.steps.find(s => !s.done), due = g.due && dueText(g.due)
        // With steps left, the box ticks the next step; otherwise it finishes the goal.
        return h('div.mini', h('input.check', { type: 'checkbox', class: next ? 'sm' : '', 'aria-label': next ? `Done: ${next.title}` : `Finished: ${g.title}`, onchange: e => set(next ? `steps/${next.id}` : `goals/${g.id}`, e.target.checked) }),
          h('div.txt', h('div', next ? next.title : g.title), h('div.small.dim', next && g.title, next && due && ' · ', due && h('span', { class: { late: 'down' }[due[1]] || '' }, due[0]))))
      }), !left.length && h('p.muted', goals.length ? 'Everything is done. ' : 'No goals yet. ', h('a', { href: '#/goals', style: { color: 'var(--accent)' } }, 'Add one')))
    }
    api('goals/list').then(d => draw(d.goals)).catch(() => fill(box, h('p.muted', "Your goals didn't load.")))
  },
}
