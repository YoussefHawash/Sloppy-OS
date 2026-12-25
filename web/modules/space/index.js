import { h, fill, icon, api, quick, fail, clock, near, countdown, article, leadArticle, poll, player } from '../../lib.js'

const precise = l => /^(Second|Minute|Hour)$/i.test(l.precision)
const title = l => l.mission || `${l.rocket || l.name}, payload not announced`
const launchWhen = l => !l.time ? 'Date not set' : precise(l) ? `${near(new Date(l.time * 1000))}, ${clock(l.time * 1000)}`
  : /day/i.test(l.precision) ? near(new Date(l.time * 1000)) : new Date(l.time * 1000).toLocaleDateString('en-GB', { month: 'long', year: 'numeric' })
const stateClass = s => /go for|success|in flight/i.test(s) ? 'go' : /hold|fail|partial/i.test(s) ? 'hold' : ''
const stateText = s => ({ 'Go for Launch': 'Confirmed', 'To Be Confirmed': 'Awaiting confirmation', 'To Be Determined': 'Date may change' })[s] || s

function launches({ view }) {
  const top = h('div'), list = h('div')
  fill(view, h('div.page', top, list))
  fill(list, [0, 1, 2, 3].map(() => h('div.skeleton', { style: { height: '76px', marginBottom: '12px' } })))
  let next = null
  const count = h('div.t')
  const tick = () => { if (next) count.textContent = next.time * 1000 > Date.now() ? countdown(next.time * 1000 - Date.now()) : 'Launching now' }
  const loop = poll(async () => {
    const d = await quick('space/launches')
    const all = d.launches
    next = all.find(l => l.time && precise(l) && l.time * 1000 > Date.now() - 1800e3) || null
    fill(top, next && h('div.nextup', h('div.pic', { style: { backgroundImage: [next.photo, next.image].filter(Boolean).map(u => `url("${u}")`).join(',') } }), h('div.txt', h('div.muted', 'Next launch'), count, h('h2', title(next)),
      h('p.muted', `${next.rocket} · ${next.provider}`), h('p.small.muted', `${launchWhen(next)} your time, from ${next.site || next.pad}`), next.about && h('p.small', next.about),
      next.video && h('div', h('a.btn', { href: next.video, target: '_blank', rel: 'noopener noreferrer' }, icon('play'), 'Watch')))))
    tick()
    fill(list, all.filter(l => l !== next).map(l => h('article.launch', h('div', launchWhen(l)), l.image ? h('img', { src: l.image, alt: '', loading: 'lazy' }) : h('div.noimg'),
      h('div', h('h3', title(l)), h('div.small.dim', `${l.rocket} · ${l.provider} · ${l.site || l.pad}`), l.about && h('p', { title: l.about }, l.about)), h('div.state', { class: stateClass(l.status) }, stateText(l.status)))),
      !all.length && h('div.empty', 'No launches are listed right now.'))
    return d.stale && 'stale'
  }, 15 * 60000)
  const timer = setInterval(tick, 1000)
  return () => { loop.stop(); clearInterval(timer) }
}

function news({ view }) {
  let limit = 30, data = null
  const list = h('div'), pic = h('section.apod'), sun = h('section'), live = h('section')
  fill(view, h('div.page', h('div.spacenews', list, h('div.rail2', live, pic, sun))))
  const draw = () => {
    const names = Object.fromEntries(data.sources.map(s => [s.id, s.name])), items = data.articles
    if (!items.length) return fill(list, h('div.empty', data.loading ? [h('div.spin'), h('p', 'Collecting space news…')] : h('p', 'No space news came through. It\'ll be tried again shortly.')))
    const lead = items.find(a => a.image)
    fill(list, lead && h('div.leads', { style: { gridTemplateColumns: '1fr' } }, leadArticle(lead, names[lead.source])), h('div.articles', { style: { gridTemplateColumns: 'repeat(auto-fill,minmax(360px,1fr))' } }, items.filter(a => a !== lead).slice(0, limit).map(a => article(a, names[a.source]))),
      items.length > limit && h('div', { style: { textAlign: 'center', marginTop: '26px' } }, h('button.btn', { onclick: () => { limit += 30; draw() } }, 'Show more')))
  }
  const loop = poll(async () => { data = await quick('space/news'); draw(); return data.stale ? 'stale' : data.loading > 0 }, 10 * 60000)
  api('space/today').then(({ picture: p, weather: w }) => {
    if (p) fill(pic, h('h2', "NASA's picture of the day"), h('a', { href: p.url, target: '_blank', rel: 'noopener noreferrer' }, p.image && h('img', { src: p.image, alt: p.title, referrerpolicy: 'no-referrer' }), h('h3', p.title)), p.summary && h('p.small.muted', p.summary))
    if (w?.length) {
      const k = w.at(-1).kp, max = Math.max(...w.map(x => x.kp))
      fill(sun, h('h2', 'Solar storms'), h('p', { style: { marginBottom: '12px' } }, k >= 5 ? `A geomagnetic storm is under way (Kp ${k.toFixed(1)}).` : `Quiet right now (Kp ${k.toFixed(1)}).`, max >= 5 && k < 5 ? ' There was a storm in the last 2 days.' : ''),
        h('div.kp', { role: 'img', 'aria-label': `Kp index over the last ${w.length * 3} hours, highest ${max.toFixed(1)}` }, w.map(x => h('i', { class: x.kp >= 5 ? 'hot' : '', style: { height: Math.max(3, x.kp / 9 * 100) + '%' }, title: `${near(new Date(x.time * 1000))}, ${clock(x.time * 1000)}: Kp ${x.kp.toFixed(1)}` }))),
        h('p.small.dim', { style: { marginTop: '8px' } }, `Last ${w.length * 3} hours. 5 or more is a storm, 9 is the most extreme.`))
    }
  }).catch(() => {})
  let on = null
  const loop2 = poll(async () => {
    const d = await api('space/live'), now = d.channels.filter(c => c.now?.live)
    if (on && now.some(c => c.now.video === on)) return d.loading > 0
    fill(live, now.length > 0 && [h('h2', 'Live now'), now.map(c => h('button.look', { onclick: () => { on = c.now.video; fill(live, h('h2', 'Live now'), h('div.watch', player(on, c.now.title)), h('p.small', c.now.title), h('button.btn.quiet', { style: { marginLeft: '-14px' }, onclick: () => { on = null; loop2.now() } }, 'Close')) } }, h('span', c.name), icon('play'), h('small', c.now.title)))])
    return d.loading > 0
  }, 10 * 60000)
  return () => { loop.stop(); loop2.stop() }
}

export default {
  tabs: [['satellites', 'Satellites'], ['sky', 'Night sky'], ['launches', 'Launches'], ['news', 'Space news']],
  mount(o) {
    if (o.tab === 'launches') return launches(o)
    if (o.tab === 'news') return news(o)
    // The 3D code is large, so it only loads when one of these tabs opens.
    let stop = null, gone = false
    const kind = o.tab === 'sky' ? import('./sky.js').then(m => m.skyView) : import('./globe.js').then(m => m.satellites)
    fill(o.view, h('div.empty', h('div.spin')))
    kind.then(run => { if (!gone) { o.view.replaceChildren(); stop = run(o) } }).catch(e => { console.error(e); if (!gone) fill(o.view, h('div.empty', h('h2', "This view couldn't load"), h('p', 'Reload the page to try again.'))) })
    return () => { gone = true; stop?.() }
  },
  widgets({ card, ctx }) {
    const box = h('div', h('div.skeleton', { style: { height: '90px' } }))
    card(1, 'Space', ['#/space/satellites', 'Satellites'], box)
    const launch = h('div.mini'), pass = h('div.mini'), stop = new AbortController()
    let l = null
    const left = h('span.num.muted')
    const tick = () => { if (l) left.textContent = l.time * 1000 > Date.now() ? countdown(l.time * 1000 - Date.now()) : 'now' }
    const timer = setInterval(tick, 1000)
    api('space/launches').then(d => {
      l = d.launches.find(x => x.time && precise(x) && x.time * 1000 > Date.now())
      fill(launch, l ? [h('div.txt', h('a', { href: '#/space/launches' }, title(l)), h('div.small.dim', `Next launch, ${l.rocket}`)), left] : h('span.muted', 'No launch time is set yet.'))
      tick()
    }).catch(() => fill(launch, h('span.muted', "Launch times didn't load.")))
    fill(pass, h('span.muted', 'Looking for the next space station pass…'))
    import('./orbits.js').then(async o => {
      const iss = (await o.group('stations')).find(s => s.id === 25544)
      const all = iss ? await o.passes(iss, ctx.place, { hours: 24 * 10, max: 12, visibleOnly: true, signal: stop.signal }) : []
      const p = all.find(x => x.seenTop >= 25) || all[0] // skip passes that stay near the rooftops
      if (stop.signal.aborted) return
      fill(pass, p ? [h('div.txt', h('a', { href: '#/space/sky' }, 'See the space station'), h('div.small.dim', `Over ${ctx.place.name}, look ${o.compass(p.azSeen)}, up to ${Math.round(p.seenTop)}° high`)), h('span.num.muted', `${near(new Date(p.seenFrom))}, ${clock(p.seenFrom)}`)]
        : h('span.muted', 'The space station isn\'t visible in the next 10 days.'))
    }).catch(() => fill(pass, h('span.muted', "Satellite data didn't load.")))
    fill(box, pass, launch)
    return () => { stop.abort(); clearInterval(timer) }
  },
}
