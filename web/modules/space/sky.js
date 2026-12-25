// The night sky from the user's place: stars, constellations, planets and satellites.
// Stereographic view of the dome; drag to look around, scroll to zoom.
import * as A from '../../vendor/astro.js'
import { h, fill, icon, clock, near, memory } from '../../lib.js'
import { group, look, observer, passes, compass, sunlit, sunDir, DEG } from './orbits.js'

const BODIES = [['Sun', '#ffd76a', 13], ['Moon', '#e9edf2', 12], ['Venus', '#fff3d1', 5.5], ['Jupiter', '#f3dcb7', 5], ['Mars', '#ff9466', 4], ['Saturn', '#ecd9a4', 4], ['Mercury', '#d9d3c9', 3.4], ['Uranus', '#a9e3e6', 2.4], ['Neptune', '#8fb0ff', 2.2]]
let sky
const starColor = bv => bv < 0 ? '#b4cbff' : bv < .3 ? '#dbe6ff' : bv < .6 ? '#fffaf0' : bv < 1.1 ? '#ffe6c0' : '#ffc79a'

export function skyView({ view, ctx }) {
  view.classList.add('fill')
  const place = ctx.place, obs = new A.Observer(place.lat, place.lon, 50), geo = observer(place)
  const canvas = h('canvas', { 'aria-label': `The sky over ${place.name}. Drag to look around, scroll to zoom.` }), g = canvas.getContext('2d')
  const what = h('div.float.what', { hidden: true }), side = h('aside'), label = h('span.num')
  const slider = h('input', { type: 'range', min: -720, max: 720, step: 5, value: 0, 'aria-label': 'Hours from now', oninput: () => { offset = +slider.value * 60e3; stale() } })
  const show = memory.get('sky-show', { lines: true, names: true, sats: true })
  const abort = new AbortController()
  let az = place.lat >= 0 ? 180 : 0, alt = 38, fov = 95, offset = 0, W = 0, H = 0, sats = [], chosen = null, frame = 0, spots = [], bodies = [], timer
  fill(view, h('div.sky', h('div.dome', canvas, what, h('div.float', label, slider, h('button.btn.quiet', { onclick: () => { slider.value = 0; offset = 0; stale() } }, 'Now'))), side))

  const when = () => new Date(Date.now() + offset)
  const redraw = () => { frame ||= requestAnimationFrame(() => { frame = 0; draw() }) }
  const stale = () => { compute(); redraw() }

  let matrix = null, sunAlt = -90
  function compute() {
    const t = when(), time = A.MakeTime(t)
    matrix = A.Rotation_EQJ_HOR(time, obs).rot // to x north, y west, z up
    bodies = BODIES.map(([name, color, size]) => {
      const e = A.Equator(name, time, obs, true, true), hz = A.Horizon(time, obs, e.ra, e.dec, 'normal')
      return { name, color, size, az: hz.azimuth, alt: hz.altitude, kind: 'body' }
    })
    sunAlt = bodies[0].alt
    label.textContent = `${near(t)}, ${clock(t)}`
  }
  // Star directions as unit vectors, once; every frame is then one matrix product.
  function prepare() {
    const vec = (ra, de) => { const a = ra * DEG, d = de * DEG; return [Math.cos(d) * Math.cos(a), Math.cos(d) * Math.sin(a), Math.sin(d)] }
    sky.v = sky.stars.map(s => vec(s[0], s[1])); sky.c = sky.stars.map(s => starColor(s[3]))
    sky.cv = sky.constellations.map(c => vec(c[4], c[5]))
    sky.lv = sky.lines.flatMap(([, ls]) => ls.map(l => l.flatMap(([ra, de], i) => { // subdivide, so long lines curve with the dome
      const b = vec(ra, de)
      if (!i) return [b]
      const a = vec(...l[i - 1]), n = Math.max(1, Math.ceil(Math.acos(Math.min(1, a[0] * b[0] + a[1] * b[1] + a[2] * b[2])) / DEG / 6))
      return Array.from({ length: n }, (_, k) => { const f = (k + 1) / n, p = a.map((x, j) => x + (b[j] - x) * f), len = Math.hypot(...p); return p.map(x => x / len) })
    })))
  }
  const hor = v => { const m = matrix; return [v[0] * m[0][0] + v[1] * m[1][0] + v[2] * m[2][0], v[0] * m[0][1] + v[1] * m[1][1] + v[2] * m[2][1], v[0] * m[0][2] + v[1] * m[1][2] + v[2] * m[2][2]] }
  const dir = (a, e) => [Math.cos(e * DEG) * Math.cos(a * DEG), -Math.cos(e * DEG) * Math.sin(a * DEG), Math.sin(e * DEG)]
  let F, R, U, scale
  function camera() {
    F = dir(az, alt); R = [-Math.sin(az * DEG), -Math.cos(az * DEG), 0]
    U = [R[1] * F[2] - R[2] * F[1], R[2] * F[0] - R[0] * F[2], R[0] * F[1] - R[1] * F[0]]
    scale = Math.min(W, H * 1.5) / 2 / (2 * Math.tan(fov * DEG / 4))
  }
  function project(p) {
    const f = p[0] * F[0] + p[1] * F[1] + p[2] * F[2]
    if (f < -.55) return null
    const k = 2 / (1 + f) * scale
    return [W / 2 + (p[0] * R[0] + p[1] * R[1]) * k, H / 2 - (p[0] * U[0] + p[1] * U[1] + p[2] * U[2]) * k]
  }
  const inside = (p, m = 30) => p && p[0] > -m && p[1] > -m && p[0] < W + m && p[1] < H + m

  function text(s, x, y, color, font = '12.5px Geist', align = 'left') { g.font = font; g.fillStyle = color; g.textAlign = align; g.fillText(s, x, y) }
  function draw() {
    if (!W || !matrix) return
    camera()
    const day = Math.max(0, Math.min(1, (sunAlt + 14) / 16)) // 0 at night, 1 by day
    const top = [6, 9, 18].map((c, i) => c + [18, 34, 60][i] * day), low = [12, 18, 32].map((c, i) => c + [30, 52, 72][i] * day)
    const bg = g.createLinearGradient(0, 0, 0, H)
    bg.addColorStop(0, `rgb(${top.map(Math.round)})`); bg.addColorStop(1, `rgb(${low.map(Math.round)})`)
    g.fillStyle = bg; g.fillRect(0, 0, W, H)
    spots = []
    if (sky) {
      if (show.lines) {
        g.strokeStyle = '#5f86ad66'; g.lineWidth = 1; g.beginPath()
        for (const l of sky.lv) {
          let pen = false
          for (const v of l) {
            const d = hor(v), p = d[2] > -.02 ? project(d) : null
            if (!p) { pen = false; continue }
            pen ? g.lineTo(p[0], p[1]) : g.moveTo(p[0], p[1]); pen = true
          }
        }
        g.stroke()
      }
      const zoom = Math.sqrt(95 / fov), faint = 4.6 + Math.log2(95 / fov) * 1.4 + .6
      for (let i = 0; i < sky.v.length; i++) {
        const s = sky.stars[i]
        if (s[2] > faint) break
        const d = hor(sky.v[i])
        if (d[2] < 0) continue
        const p = project(d)
        if (!inside(p)) continue
        const r = Math.max(.55, (3.1 - s[2] * .48) * zoom * .8)
        g.globalAlpha = Math.min(1, 1.15 - s[2] * .12)
        g.fillStyle = sky.c[i]; g.beginPath(); g.arc(p[0], p[1], r, 0, 7); g.fill()
        g.globalAlpha = 1
        if (s[4]) spots.push({ x: p[0], y: p[1], name: s[4], kind: 'star', mag: s[2], v: sky.v[i] })
        if (s[4] && s[2] < 1.4 + (95 / fov - 1) * 1.6) text(s[4], p[0] + r + 5, p[1] + 4, '#aab8c8')
      }
      if (show.names) sky.constellations.forEach((c, i) => {
        if (c[3] > (fov > 80 ? 1 : fov > 45 ? 2 : 3)) return
        const d = hor(sky.cv[i]), p = d[2] > .03 ? project(d) : null
        if (inside(p)) text(c[2], p[0], p[1], '#6d92b8', '500 13px Geist', 'center')
      })
    }
    for (const b of [...bodies].reverse()) {
      if (b.alt < -1) continue
      const p = project(dir(b.az, b.alt))
      if (!inside(p)) continue
      if (b.name === 'Moon') moon(p, b)
      else {
        const glow = g.createRadialGradient(p[0], p[1], 0, p[0], p[1], b.size * 3.2)
        glow.addColorStop(0, b.color); glow.addColorStop(.32, b.color); glow.addColorStop(.36, b.color + '55'); glow.addColorStop(1, b.color + '00')
        g.fillStyle = glow; g.beginPath(); g.arc(p[0], p[1], b.size * 3.2, 0, 7); g.fill()
      }
      text(b.name, p[0] + b.size + 6, p[1] + 4, '#f3e6c4', '600 13px Geist')
      spots.push({ ...b, x: p[0], y: p[1] })
    }
    if (show.sats && sats.length) {
      const t = when(), sun = sunDir(t)
      for (const s of sats) {
        const l = look(s, t, geo)
        if (!l || l.el < 0) continue
        const p = project(dir(l.az, l.el))
        if (!inside(p)) continue
        const lit = sunlit(l.pos, sun), on = chosen?.sat === s
        g.fillStyle = lit ? '#22d3ee' : '#3f6d78'
        g.beginPath(); g.moveTo(p[0], p[1] - 4.5); g.lineTo(p[0] + 4.5, p[1]); g.lineTo(p[0], p[1] + 4.5); g.lineTo(p[0] - 4.5, p[1]); g.fill()
        if (s.id === 25544 || s.id === 48274 || s.id === 20580 || on) text(s.name, p[0] + 9, p[1] + 4, '#7fe3f2')
        spots.push({ x: p[0], y: p[1], name: s.name, kind: 'sat', sat: s, az: l.az, alt: l.el, range: l.range, lit })
      }
    }
    ground()
    if (chosen) {
      const now = spots.find(s => s.name === chosen.name && s.kind === chosen.kind)
      if (now) { g.strokeStyle = '#22d3ee'; g.lineWidth = 1.6; g.beginPath(); g.arc(now.x, now.y, 15, 0, 7); g.stroke(); chosen = now }
      describe()
    }
  }
  function moon(p, b) {
    const phase = A.MoonPhase(when()), r = b.size
    // Turn the lit side toward the Sun as seen on screen.
    const s = project(dir(bodies[0].az, bodies[0].alt)) || project(dir(bodies[0].az, Math.max(-60, bodies[0].alt)))
    const a = s ? Math.atan2(s[1] - p[1], s[0] - p[0]) : phase < 180 ? 0 : Math.PI, k = Math.cos(phase * DEG)
    g.save(); g.translate(p[0], p[1]); g.rotate(a)
    g.fillStyle = '#2b3442'; g.beginPath(); g.arc(0, 0, r, 0, 7); g.fill()
    g.fillStyle = b.color; g.beginPath(); g.arc(0, 0, r, -Math.PI / 2, Math.PI / 2); g.ellipse(0, 0, Math.abs(k) * r, r, 0, Math.PI / 2, -Math.PI / 2, k > 0); g.fill()
    g.restore()
  }
  function ground() {
    // Fill everything below the horizon by walking along it across the view.
    const pts = []
    for (let a = -170; a <= 170; a += 2.5) { const p = project(dir(az + a, 0)); if (p && p[0] > -W * 2 && p[0] < W * 3 && Math.abs(p[1]) < H * 6) pts.push(p) }
    const down = project(dir(az, -Math.max(1, 1)))
    if (pts.length > 2 && down) {
      g.beginPath(); pts.forEach((p, i) => i ? g.lineTo(p[0], p[1]) : g.moveTo(p[0], p[1]))
      g.lineTo(pts.at(-1)[0], Math.max(H * 2, pts.at(-1)[1])); g.lineTo(pts[0][0], Math.max(H * 2, pts[0][1])); g.closePath()
      g.fillStyle = '#0a0d10f2'; g.fill(); g.strokeStyle = '#35506399'; g.lineWidth = 1.2; g.stroke()
    }
    for (const [n, a] of [['North', 0], ['NE', 45], ['East', 90], ['SE', 135], ['South', 180], ['SW', 225], ['West', 270], ['NW', 315]]) {
      const p = project(dir(a, -2.6))
      if (inside(p, 0)) text(n, p[0], p[1] + 8, n.length > 2 ? '#e8edf2' : '#7d8b9a', n.length > 2 ? '600 14px Geist' : '12.5px Geist', 'center')
    }
  }

  function describe() {
    const c = chosen
    let a = c.az, e = c.alt
    if (c.v) { const d = hor(c.v); e = Math.asin(d[2]) / DEG; a = (Math.atan2(-d[1], d[0]) / DEG + 360) % 360 }
    what.hidden = false
    const kind = c.kind === 'sat' ? `Satellite, ${Math.round(c.range).toLocaleString('en-US')} km away${c.lit ? '' : ', in Earth\'s shadow'}` : c.kind === 'star' ? `Star, magnitude ${c.mag.toFixed(1)}` : c.name === 'Sun' ? 'Our star' : c.name === 'Moon' ? `${Math.round(A.Illumination('Moon', when()).phase_fraction * 100)}% lit` : 'Planet'
    fill(what, h('h3', c.name), h('div.small.muted', kind), h('div.small', e < 0 ? 'Below the horizon' : `Look ${compass(a)}, ${Math.round(e)}° up`))
  }
  function pointAt(a, e) {
    const a0 = az, e0 = alt, da = ((a - az + 540) % 360) - 180, t0 = performance.now(), to = Math.max(12, Math.min(80, e))
    const go = () => { const k = Math.min(1, (performance.now() - t0) / 500), s = 1 - (1 - k) ** 3; az = (a0 + da * s + 360) % 360; alt = e0 + (to - e0) * s; redraw(); if (k < 1 && !abort.signal.aborted) requestAnimationFrame(go) }
    go()
  }

  let from = null
  canvas.addEventListener('pointerdown', e => { from = { x: e.clientX, y: e.clientY, az, alt, moved: false }; canvas.setPointerCapture(e.pointerId) })
  canvas.addEventListener('pointermove', e => {
    if (!from) return
    const dx = e.clientX - from.x, dy = e.clientY - from.y
    if (Math.hypot(dx, dy) > 4) from.moved = true
    if (!from.moved) return
    const k = 1 / scale / DEG
    az = (from.az - dx * k / Math.max(.25, Math.cos(alt * DEG)) + 720) % 360; alt = Math.max(-5, Math.min(89, from.alt + dy * k)); redraw()
  })
  canvas.addEventListener('pointerup', e => {
    if (from && !from.moved) {
      const b = canvas.getBoundingClientRect(), x = e.clientX - b.left, y = e.clientY - b.top
      const hit = spots.map(s => [Math.hypot(s.x - x, s.y - y) - (s.kind === 'body' ? 6 : 0), s]).sort((p, q) => p[0] - q[0])[0]
      chosen = hit && hit[0] < 18 ? hit[1] : null
      what.hidden = !chosen
      redraw()
    }
    from = null
  })
  canvas.addEventListener('pointercancel', () => { from = null })
  canvas.addEventListener('wheel', e => { e.preventDefault(); fov = Math.max(12, Math.min(140, fov * Math.exp(e.deltaY * .0012))); redraw() }, { passive: false })

  const resize = new ResizeObserver(() => {
    const r = Math.min(devicePixelRatio, 2), b = canvas.parentElement.getBoundingClientRect()
    W = b.width; H = b.height; canvas.width = W * r; canvas.height = H * r; g.setTransform(r, 0, 0, r, 0, 0); redraw()
  })
  resize.observe(canvas.parentElement)

  const planets = h('div'), tonight = h('div', h('p.small.muted', 'Looking for bright satellites…')), darkness = h('p.small.muted')
  const toggle = (k, n) => h('label', h('input', { type: 'checkbox', checked: show[k], onchange: e => { show[k] = e.target.checked; memory.set('sky-show', show); redraw() } }), n)
  fill(side, h('section', h('h2', `Tonight over ${place.name}`), darkness, h('div', { style: { height: '8px' } }), planets),
    h('section', h('h2', 'Satellites you can see'), tonight),
    h('section', h('h2', 'Show'), h('div.toggles', toggle('lines', 'Constellation lines'), toggle('names', 'Constellation names'), toggle('sats', 'Satellites'))),
    h('p.small.dim', 'Drag to look around, scroll to zoom, and click anything to see what it is. ', h('a', { href: '#/settings', style: { color: 'var(--accent)' } }, 'Change location')))

  /** Jump the clock to a moment (within the slider's day) and look that way. */
  function visit(t, a, e, name, kind) {
    const m = Math.max(-720, Math.min(1440, (t - Date.now()) / 60e3))
    slider.max = Math.max(720, Math.ceil(m / 5) * 5); slider.value = m; offset = t - Date.now()
    chosen = { name, kind, az: a, alt: e, range: 0, mag: 0, lit: true, x: -99, y: -99 }
    stale(); pointAt(a, e)
  }
  function plan() {
    const now = new Date(), sun = A.Body.Sun, noonish = new Date(now)
    const isDark = A.Horizon(A.MakeTime(now), obs, ...(e => [e.ra, e.dec])(A.Equator('Sun', now, obs, true, true)), 'normal').altitude < -6
    const dusk = isDark ? { date: now } : A.SearchAltitude(sun, obs, -1, now, 2, -6)
    if (!dusk) { darkness.textContent = "It doesn't get dark at this time of year."; return null }
    const dawn = A.SearchAltitude(sun, obs, +1, dusk.date, 2, -6)
    const set = A.SearchRiseSet(sun, obs, -1, now, 1)
    darkness.textContent = isDark ? `Dark until ${dawn ? clock(dawn.date) : 'morning'}.` : `Sunset at ${set ? clock(set.date) : '–'}, dark from ${clock(dusk.date)}${dawn ? ` until ${clock(dawn.date)}` : ''}.`
    const end = dawn ? dawn.date.getTime() : dusk.date.getTime() + 8 * 3600e3, start = dusk.date.getTime()
    // For each planet, the darkest-hours moment when it stands highest.
    const seen = []
    for (const [name] of BODIES.slice(1, 6)) {
      let best = null
      for (let t = start; t <= end; t += 15 * 60e3) {
        const e = A.Equator(name, new Date(t), obs, true, true), z = A.Horizon(new Date(t), obs, e.ra, e.dec, 'normal')
        if (z.altitude > 8 && (!best || z.altitude > best.alt)) best = { t, alt: z.altitude, az: z.azimuth }
      }
      if (best) seen.push({ name, ...best })
    }
    fill(planets, seen.map(p => h('button.look', { onclick: () => visit(p.t, p.az, p.alt, p.name, 'body') }, h('span', p.name), h('span.num.muted', clock(p.t)), h('small', `Highest in the ${compass(p.az)}, ${Math.round(p.alt)}° up`))),
      !seen.length && h('p.small.muted', 'No bright planets are up tonight.'))
    return { start, end }
  }
  async function findPasses(night) {
    if (!night) return fill(tonight, h('p.small.muted', 'None while the sky stays bright.'))
    const [bright, stations] = await Promise.all([group('visual'), group('stations')])
    const all = [...stations.filter(s => s.id === 25544 || s.id === 48274), ...bright.filter(s => s.id !== 25544 && s.id !== 48274)]
    sats = all; redraw()
    const found = [], hours = (night.end - night.start) / 3600e3
    for (const s of all) {
      if (abort.signal.aborted) return
      found.push(...await passes(s, place, { from: new Date(night.start), hours, min: 20, max: 2, visibleOnly: true, signal: abort.signal }))
      await new Promise(r => setTimeout(r))
    }
    if (abort.signal.aborted) return
    // Stations first in weight: they're by far the brightest. Then the highest passes.
    const score = p => (p.sat.id === 25544 ? 200 : p.sat.id === 48274 ? 150 : 0) + p.seenTop - (/rocket body|debris/.test(p.sat.name) ? 25 : 0)
    const best = found.filter(p => p.seenTop > 35 || p.sat.id === 25544 || p.sat.id === 48274).sort((a, b) => score(b) - score(a)).slice(0, 10).sort((a, b) => a.seenFrom - b.seenFrom)
    fill(tonight, best.map(p => { const mid = (p.seenFrom + p.seenTo) / 2, l = look(p.sat, new Date(mid), geo); return h('button.look', { onclick: () => visit(mid, l.az, l.el, p.sat.name, 'sat') }, h('span', p.sat.name), h('span.num.muted', clock(p.seenFrom)), h('small', `From ${compass(p.azSeen)}, up to ${Math.round(p.seenTop)}° high`)) }),
      !best.length && h('p.small.muted', 'No bright passes tonight.'))
  }
  compute()
  const ready = sky ? Promise.resolve() : fetch(new URL('../../vendor/sky.json', import.meta.url)).then(r => r.json()).then(d => { sky = d })
  ready.then(() => { if (!sky.v) prepare(); redraw() }).catch(() => {})
  document.fonts?.load('500 13px Geist').then(redraw)
  setTimeout(() => { if (!abort.signal.aborted) findPasses(plan()).catch(e => { if (!abort.signal.aborted) fill(tonight, h('p.small.muted', e.message)) }) }, 60)
  let n = 0
  timer = setInterval(() => { if (document.hidden || from) return; if (++n % 5 === 0) compute(); redraw() }, 1000)
  return () => { abort.abort(); clearInterval(timer); cancelAnimationFrame(frame); resize.disconnect() }
}
