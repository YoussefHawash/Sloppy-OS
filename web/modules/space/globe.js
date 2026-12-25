// The satellite globe. Earth-fixed frame: the globe stands still and the Sun moves.
import * as T from '../../vendor/globe.js'
import { feature, mesh } from '../../vendor/topo.js'
import { gstime, eciToEcf, geodeticToEcf } from '../../vendor/sat.js'
import { h, fill, icon, api, fail, clock, day, near, seg } from '../../lib.js'
import { group, eci, ground, sunDir, sunlit, passes, compass, observer, rec, RE, DEG } from './orbits.js'

const K = 1 / RE // scene units: Earth's radius = 1
const toScene = (p, out = new T.Vector3()) => out.set(p.x * K, p.z * K, -p.y * K)
// Orbit classes, validated for colour-blind separation on the dark background.
const CLASS = [['#3987e5', 'Low, under 2,000 km'], ['#d55181', 'Medium'], ['#c98500', 'High and geostationary']]
const classOf = s => s.period < 128 ? 0 : s.period < 1200 ? 1 : 2

let earthTexture
async function texture() {
  if (earthTexture) return earthTexture
  const topo = await (await fetch(new URL('../../vendor/countries-50m.json', import.meta.url))).json()
  const W = 4096, H = 2048, c = document.createElement('canvas')
  c.width = W; c.height = H
  const g = c.getContext('2d'), X = lon => (lon + 180) / 360 * W, Y = lat => (90 - lat) / 180 * H
  // Red channel = land, green = borders and coasts, blue = grid.
  g.fillStyle = '#000'; g.fillRect(0, 0, W, H)
  g.strokeStyle = 'rgb(0 0 90)'; g.lineWidth = 1.5; g.beginPath()
  for (let lon = -180; lon <= 180; lon += 30) { g.moveTo(X(lon), 0); g.lineTo(X(lon), H) }
  for (let lat = -60; lat <= 60; lat += 30) { g.moveTo(0, Y(lat)); g.lineTo(W, Y(lat)) }
  g.stroke()
  const land = feature(topo, topo.objects.land)
  const polys = (land.features || [land]).flatMap(f => f.geometry.type === 'Polygon' ? [f.geometry.coordinates] : f.geometry.coordinates)
  g.fillStyle = 'rgb(255 0 0)'
  for (const poly of polys) {
    g.beginPath()
    // Rings that cross the 180° line jump from one edge to the other. Unroll them, then
    // draw copies one world to each side so both edges are filled.
    for (const ring of poly) {
      const out = []
      let turn = 0
      ring.forEach(([a, b], i) => {
        if (i) { const d = a - ring[i - 1][0]; if (d > 180) turn -= 360; else if (d < -180) turn += 360 }
        out.push([a + turn, b])
      })
      if (Math.abs(out.at(-1)[0] - out[0][0]) > 180) { // it goes around a pole
        const pole = out[0][1] < 0 ? -90 : 90
        out.push([out.at(-1)[0], pole], [out[0][0], pole])
      }
      for (const by of [-360, 0, 360]) out.forEach(([a, b], i) => i ? g.lineTo(X(a + by), Y(b)) : g.moveTo(X(a + by), Y(b)))
    }
    g.fill('evenodd')
  }
  const line = (geo, style, w) => {
    g.strokeStyle = style; g.lineWidth = w; g.lineJoin = 'round'; g.beginPath()
    for (const l of geo.coordinates) l.forEach(([a, b], i) => i && Math.abs(a - l[i - 1][0]) < 180 ? g.lineTo(X(a), Y(b)) : g.moveTo(X(a), Y(b)))
    g.stroke()
  }
  line(mesh(topo, topo.objects.countries, (a, b) => a !== b), 'rgb(255 110 0)', 2)
  line(mesh(topo, topo.objects.land), 'rgb(255 255 0)', 2.6)
  return earthTexture = c
}

export function satellites({ view, ctx }) {
  view.classList.add('fill')
  const stop = new AbortController(), canvas = h('canvas', { 'aria-label': 'Globe with satellites. Drag to turn it, scroll to zoom.' })
  const rows = h('div.rows'), count = h('div.count'), info = h('div.float.satinfo'), time = h('span.num')
  const pick = h('select.field', { 'aria-label': 'Satellite group', onchange: () => load(pick.value) })
  const find = h('input.field', { type: 'search', placeholder: 'Search this group', 'aria-label': 'Search satellites', oninput: () => drawRows() })
  info.hidden = true
  let rate = 1, base = Date.now(), wall = performance.now()
  const now = () => base + (performance.now() - wall) * rate
  const setRate = r => { base = r === 'now' ? Date.now() : now(); wall = performance.now(); rate = r === 'now' ? 1 : r; dirty() }
  const speeds = seg([['1', 'Real time'], ['60', '1 min/s'], ['600', '10 min/s']], '1', r => setRate(+r), 'Speed')
  const holder = h('div.globe', canvas,
    h('div.float.finder', h('div.ctl', pick, find, count, h('div.key', CLASS.map(([c, n]) => h('span', { style: {} }, n)))), rows),
    info, h('div.float.speed', time, speeds, h('button.btn.quiet', { onclick: () => { setRate('now'); speeds.children[0].click() } }, 'Back to now')))
  holder.querySelectorAll('.key span').forEach((s, i) => s.style.setProperty('--c', CLASS[i][0]))
  fill(view, holder)

  let renderer
  try { renderer = new T.WebGLRenderer({ canvas, antialias: true }) } catch {
    fill(view, h('div.empty', { style: { flex: '1' } }, h('h2', "This browser can't draw the globe"), h('p', 'It needs WebGL. Turn on hardware acceleration in the browser settings, or use the Sky tab.')))
    return
  }
  renderer.setPixelRatio(Math.min(devicePixelRatio, 2))
  renderer.setClearColor(0x04060a)
  const scene = new T.Scene(), cam = new T.PerspectiveCamera(38, 1, .05, 100)
  const here = toScene(geodeticToEcf(observer(ctx.place)))
  cam.position.copy(here).multiplyScalar(4.7)
  const turn = new T.OrbitControls(cam, canvas)
  Object.assign(turn, { enableDamping: true, dampingFactor: .08, enablePan: false, minDistance: 1.25, maxDistance: 22, rotateSpeed: .55, zoomSpeed: .8 })
  turn.addEventListener('change', () => { frames = Math.max(frames, 2) })

  const sun = { value: new T.Vector3(1, 0, 0) }
  const earth = new T.Mesh(new T.SphereGeometry(1, 128, 64), new T.ShaderMaterial({
    uniforms: { map: { value: null }, sun },
    vertexShader: 'varying vec2 u;varying vec3 n;varying vec3 w;void main(){u=uv;n=normalize(position);w=position;gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.);}',
    fragmentShader: `uniform sampler2D map;uniform vec3 sun;varying vec2 u;varying vec3 n;varying vec3 w;
      void main(){vec3 m=texture2D(map,u).rgb;float day=smoothstep(-.12,.16,dot(n,sun));
      vec3 sea=mix(vec3(.018,.034,.06),vec3(.035,.105,.18),day),land=mix(vec3(.055,.085,.115),vec3(.16,.30,.35),day),edge=mix(vec3(.13,.21,.27),vec3(.34,.56,.62),day);
      vec3 c=mix(sea,land,m.r);c=mix(c,edge,m.g*.85);c+=vec3(.05,.09,.12)*m.b*(.35+day*.5);
      float rim=1.-max(0.,dot(n,normalize(cameraPosition-w)));c+=vec3(.05,.22,.32)*pow(rim,3.5)*(.3+day);
      gl_FragColor=vec4(pow(c,vec3(1./1.35)),1.);}`,
  }))
  earth.visible = false
  const air = new T.Mesh(new T.SphereGeometry(1.045, 96, 48), new T.ShaderMaterial({
    side: T.BackSide, transparent: true, blending: T.AdditiveBlending, depthWrite: false, uniforms: { sun },
    vertexShader: 'varying vec3 n;varying vec3 w;void main(){n=normalize(position);w=position;gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.);}',
    fragmentShader: 'uniform vec3 sun;varying vec3 n;varying vec3 w;void main(){float r=max(0.,-dot(n,normalize(cameraPosition-w)));float d=smoothstep(-.3,.5,dot(n,sun));gl_FragColor=vec4(vec3(.1,.5,.7)*pow(r*3.4,2.4)*(.12+.6*d),1.);}',
  }))
  scene.add(earth, air)
  texture().then(c => {
    const t = new T.CanvasTexture(c)
    t.anisotropy = 8; t.generateMipmaps = true; t.minFilter = T.LinearMipmapLinearFilter
    earth.material.uniforms.map.value = t; earth.visible = true; dirty()
  }).catch(fail)

  // Your place, as a small ring that always faces up from the surface.
  const spot = new T.Points(new T.BufferGeometry().setAttribute('position', new T.BufferAttribute(new Float32Array(here.clone().multiplyScalar(1.004).toArray()), 3)), dots(14, true))
  scene.add(spot)

  function dots(size, ring) {
    return new T.ShaderMaterial({
      transparent: true, depthWrite: false, uniforms: { now: { value: 0 }, size: { value: size }, ratio: { value: renderer.getPixelRatio() } },
      vertexShader: ring ? 'uniform float size,ratio;void main(){gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.);gl_PointSize=size*ratio;}'
        // Each satellite is computed now and then; in between, it coasts along its velocity.
        : 'uniform float now,size,ratio;attribute vec3 vel;attribute float at;attribute vec3 col;varying vec3 c;void main(){c=col;vec4 p=modelViewMatrix*vec4(position+vel*(now-at),1.);gl_Position=projectionMatrix*p;gl_PointSize=at<-1e8?0.:size*ratio*clamp(4.2/-p.z,.6,1.7);}',
      fragmentShader: ring ? 'void main(){float d=length(gl_PointCoord-.5);float a=max(smoothstep(.5,.44,d)*smoothstep(.32,.38,d),smoothstep(.16,.1,d));if(a<.02)discard;gl_FragColor=vec4(.13,.83,.93,a);}'
        : 'varying vec3 c;void main(){float d=length(gl_PointCoord-.5);float a=smoothstep(.5,.3,d);if(a<.02)discard;gl_FragColor=vec4(c,a);}',
    })
  }
  let sats = [], points = null, cursor = 0, chosen = null, path = null, epoch = 0, frames = 2, picked = 0, passJob = null
  const dirty = () => { frames = Math.max(frames, 3) }

  function build() {
    if (points) { scene.remove(points); points.geometry.dispose(); points.material.dispose() }
    const n = sats.length, geo = new T.BufferGeometry(), col = new Float32Array(n * 3), c = new T.Color()
    const attr = (name, arr, k) => { const a = new T.BufferAttribute(arr, k); a.setUsage(T.DynamicDrawUsage); geo.setAttribute(name, a) }
    sats.forEach((s, i) => { c.set(CLASS[classOf(s)][0]); col.set([c.r ** .4545, c.g ** .4545, c.b ** .4545], i * 3) })
    attr('position', new Float32Array(n * 3), 3); attr('vel', new Float32Array(n * 3), 3); attr('at', new Float32Array(n).fill(-1e9), 1)
    geo.setAttribute('col', new T.BufferAttribute(col, 3))
    points = new T.Points(geo, dots(n > 3000 ? 3.4 : n > 400 ? 5 : 8))
    points.frustumCulled = false
    scene.add(points)
    cursor = 0
    // Times go to the GPU as seconds since `epoch`: a float can't hold a Unix time.
    epoch = now()
  }
  /** Move the next `budget` satellites to their exact place for time t. */
  function advance(t, budget) {
    if (!points || !sats.length) return
    const date = new Date(t), g = gstime(date), at = (t - epoch) / 1000, w = 7.2921159e-5
    const P = points.geometry.attributes.position, V = points.geometry.attributes.vel, A = points.geometry.attributes.at
    const end = performance.now() + budget
    for (let k = 0; k < sats.length; k++) {
      if ((k & 31) === 0 && performance.now() > end) break
      const i = cursor
      cursor = (cursor + 1) % sats.length
      const p = eci(sats[i], date)
      if (!p) { A.array[i] = -1e9; continue }
      const r = eciToEcf(p.position, g), v = eciToEcf(p.velocity, g)
      v.x += w * r.y; v.y -= w * r.x
      P.array[i * 3] = r.x * K; P.array[i * 3 + 1] = r.z * K; P.array[i * 3 + 2] = -r.y * K
      V.array[i * 3] = v.x * K; V.array[i * 3 + 1] = v.z * K; V.array[i * 3 + 2] = -v.y * K
      A.array[i] = at
    }
    P.needsUpdate = V.needsUpdate = A.needsUpdate = true
  }

  const lineMat = new T.LineBasicMaterial({ color: 0xe8edf2, transparent: true, opacity: .75 })
  const halo = new T.Points(new T.BufferGeometry().setAttribute('position', new T.BufferAttribute(new Float32Array(3), 3)), dots(22, true))
  halo.visible = false; halo.frustumCulled = false; scene.add(halo)
  /** One full orbit around where the satellite is now, frozen in space. */
  function drawPath(t) {
    if (path) { scene.remove(path); path.geometry.dispose(); path = null }
    if (!chosen) return
    const g = gstime(new Date(t)), pts = [], v = new T.Vector3()
    for (let i = 0; i <= 240; i++) {
      const p = eci(chosen, new Date(t + (i / 240 - .5) * chosen.period * 60e3))
      if (p) pts.push(...toScene(eciToEcf(p.position, g), v).toArray())
    }
    path = new T.Line(new T.BufferGeometry().setAttribute('position', new T.BufferAttribute(new Float32Array(pts), 3)), lineMat)
    path.frustumCulled = false
    scene.add(path)
  }

  let facts
  function choose(s) {
    chosen = s; passJob?.abort()
    rows.querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', String(+b.dataset.id === s?.id)))
    info.hidden = !s; halo.visible = !!s; size()
    drawPath(now()); dirty()
    if (!s) return
    facts = h('dl.facts')
    const list = h('div', h('p.small.muted', 'Working out when it passes over you…'))
    fill(info, h('header', h('h2', s.name), h('button.icon-btn', { 'aria-label': 'Close', onclick: () => choose(null) }, icon('close'))), facts,
      h('h3', `Next passes over ${ctx.place.name}`), list,
      h('div', { style: { marginTop: '14px' } }, h('a.small.muted', { href: `https://www.n2yo.com/satellite/?s=${s.id}`, target: '_blank', rel: 'noopener noreferrer' }, 'More about this satellite')))
    drawFacts()
    passJob = new AbortController()
    const { signal } = passJob
    setTimeout(async () => {
      if (signal.aborted) return
      if (s.period > 600) return fill(list, h('p.small.muted', 'It orbits too high and slowly to have passes. Its position over the ground is shown above.'))
      const all = await passes(s, ctx.place, { hours: 240, max: 80, signal })
      if (signal.aborted) return
      const soon = all.slice(0, 4), seen = all.find(p => p.visible && p.seenTop >= 20) || all.find(p => p.visible)
      fill(list, seen && !soon.includes(seen) ? [passRow(seen), soon.slice(0, 3).map(passRow)] : soon.map(passRow), !all.length && h('p.small.muted', "It doesn't rise more than 10° above your horizon in the next 10 days."),
        all.length > 0 && !seen && h('p.small.dim', "You won't be able to see it in the next 10 days: it passes in daylight or in Earth's shadow."))
    }, 30)
  }
  function drawFacts() {
    const t = new Date(now()), g = ground(chosen, t), p = eci(chosen, t)
    if (!g) return fill(facts, h('dt', 'Its orbit data is too old to place it.'))
    const ns = `${Math.abs(g.lat).toFixed(1)}° ${g.lat < 0 ? 'S' : 'N'}, ${Math.abs(g.lon).toFixed(1)}° ${g.lon < 0 ? 'W' : 'E'}`
    fill(facts, [['Over', ns], ['Height', `${Math.round(g.alt).toLocaleString('en-US')} km`], ['Speed', `${Math.round(g.speed * 3600).toLocaleString('en-US')} km/h`],
      ['One orbit', chosen.period < 120 ? `${Math.round(chosen.period)} min` : `${(chosen.period / 60).toFixed(1)} h`], ['Launched', chosen.launched], ['In sunlight', sunlit(p.position, sunDir(t)) ? 'Yes' : 'No']]
      .map(([k, v]) => [h('dt', k), h('dd.num', v)]))
  }

  function drawRows() {
    const q = find.value.trim().toLowerCase(), hit = q ? sats.filter(s => s.name.toLowerCase().includes(q) || String(s.id) === q) : sats
    fill(count, h('span', `${sats.length.toLocaleString('en-US')} satellites`), q && h('span', `${hit.length.toLocaleString('en-US')} found`))
    fill(rows, hit.slice(0, 200).map(s => h('button', { 'data-id': s.id, 'aria-pressed': String(chosen?.id === s.id), onclick: () => { choose(s); face(s) } }, h('span', s.name), h('span.dim.num', s.period < 128 ? `${Math.round(6378 * ((s.period / 84.49) ** (2 / 3) - 1) / 10) * 10} km` : ''))),
      hit.length > 200 && h('p.small.dim', { style: { padding: '8px' } }, 'Search to find the rest.'), !hit.length && sats.length > 0 && h('p.small.muted', { style: { padding: '8px' } }, 'No satellite matches that.'))
  }
  function face(s) {
    const p = eci(s, new Date(now()))
    if (!p) return
    const goal = toScene(eciToEcf(p.position, gstime(new Date(now())))).normalize(), from = cam.position.clone().normalize(), d = cam.position.length(), t0 = performance.now()
    const far = Math.max(d, Math.min(20, Math.hypot(p.position.x, p.position.y, p.position.z) * K * 1.5))
    const go = () => {
      const k = Math.min(1, (performance.now() - t0) / 700), e = 1 - (1 - k) ** 3
      cam.position.copy(from).lerp(goal, e).normalize().multiplyScalar(d + (far - d) * e)
      dirty()
      if (k < 1 && !stop.signal.aborted) requestAnimationFrame(go)
    }
    go()
  }

  // Picking: project every satellite and take the nearest dot in front of the Earth.
  function at(e) {
    if (!points) return null
    const b = canvas.getBoundingClientRect(), mx = e.clientX - b.left, my = e.clientY - b.top
    const P = points.geometry.attributes.position.array, V = points.geometry.attributes.vel.array, A = points.geometry.attributes.at.array, t = (now() - epoch) / 1000, v = new T.Vector3()
    let best = null, near = 11
    const cd = cam.position.length()
    for (let i = 0; i < sats.length; i++) {
      if (A[i] < -1e8) continue
      const dt = t - A[i]
      v.set(P[i * 3] + V[i * 3] * dt, P[i * 3 + 1] + V[i * 3 + 1] * dt, P[i * 3 + 2] + V[i * 3 + 2] * dt)
      const x = v.x - cam.position.x, y = v.y - cam.position.y, z = v.z - cam.position.z, len = Math.hypot(x, y, z)
      const along = -(x * cam.position.x + y * cam.position.y + z * cam.position.z) / len // toward Earth's centre
      const miss = Math.sqrt(Math.max(0, cd * cd - along * along))
      if (miss < 1 && along > 0 && len > along) continue // behind the globe
      v.project(cam)
      if (v.z > 1) continue
      const d = Math.hypot((v.x + 1) / 2 * b.width - mx, (1 - v.y) / 2 * b.height - my)
      if (d < near) { near = d; best = sats[i] }
    }
    return best
  }
  let down = null, label = h('div.tip', { hidden: true, style: { position: 'absolute' } }), hoverAt = 0
  holder.append(label)
  canvas.addEventListener('pointerdown', e => { down = [e.clientX, e.clientY]; label.hidden = true })
  canvas.addEventListener('pointerup', e => { if (down && Math.hypot(e.clientX - down[0], e.clientY - down[1]) < 5) { const s = at(e); if (s) choose(s) } down = null })
  canvas.addEventListener('pointermove', e => {
    if (down || performance.now() - hoverAt < 50) return
    hoverAt = performance.now()
    const s = at(e), b = holder.getBoundingClientRect()
    label.hidden = !s; canvas.style.cursor = s ? 'pointer' : ''
    if (s) { label.textContent = s.name; label.style.left = e.clientX - b.left + 14 + 'px'; label.style.top = e.clientY - b.top + 14 + 'px' }
  })
  canvas.addEventListener('pointerleave', () => { label.hidden = true })

  async function load(id) {
    const want = ++picked
    fill(rows, h('div.empty', h('div.spin'), h('p', id === 'active' || id === 'starlink' ? 'Loading thousands of orbits…' : 'Loading orbits…')))
    fill(count)
    try {
      const got = await group(id)
      if (want !== picked || stop.signal.aborted) return
      sats = got
      choose(null); build(); drawRows(); dirty()
      const iss = id === 'stations' && sats.find(s => s.id === 25544)
      if (iss) choose(iss)
    } catch (e) { if (want === picked) fill(rows, h('div.empty', h('p', e.message), h('button.btn', { onclick: () => load(id) }, 'Try again'))) }
  }

  const size = () => {
    const w = holder.clientWidth, hh = holder.clientHeight
    if (!w || !hh) return
    renderer.setSize(w, hh, false); cam.aspect = w / hh
    // The side panels cover part of the view, so centre the globe in what's left.
    cam.setViewOffset(w, hh, w > 900 ? (info.hidden ? -138 : 12) : 0, 0, w, hh)
    cam.updateProjectionMatrix(); dirty()
  }
  const watch = new ResizeObserver(size)
  watch.observe(holder)
  let raf = 0, tick = 0, drawn = 0, pathAt = 0
  function loop(ts) {
    raf = requestAnimationFrame(loop)
    if (document.hidden) return
    turn.update()
    // 30 frames a second in real time is plenty; full speed while dragging or fast-forwarding.
    if (frames <= 0 && rate === 1 && ts - drawn < 33) return
    frames--; drawn = ts
    const t = now(), date = new Date(t)
    // A float loses sub-second precision after a few days of fast-forward: start over.
    if (Math.abs(t - epoch) > 5 * 864e5) build()
    advance(t, rate > 1 ? 9 : 4)
    toScene(eciToEcf(sunDir(date), gstime(date)), sun.value).normalize()
    if (points) points.material.uniforms.now.value = (t - epoch) / 1000
    if (chosen) {
      const p = eci(chosen, date)
      halo.visible = !!p
      if (p) { toScene(eciToEcf(p.position, gstime(date)), new T.Vector3()).toArray(halo.geometry.attributes.position.array); halo.geometry.attributes.position.needsUpdate = true }
      if (ts - pathAt > (rate > 1 ? 60 : 2000)) { pathAt = ts; drawPath(t) }
    }
    if (ts - tick > 500) { tick = ts; time.textContent = `${day(date)}, ${clock(date)}:${String(date.getSeconds()).padStart(2, '0')}`; if (chosen) drawFacts() }
    renderer.render(scene, cam)
  }
  size(); raf = requestAnimationFrame(loop)
  api('space/groups').then(({ groups }) => {
    if (stop.signal.aborted) return
    fill(pick, groups.map(g => h('option', { value: g.id }, g.name)))
    pick.value = 'stations'
    load('stations')
  }).catch(e => fill(rows, h('div.empty', h('p', e.message))))
  return () => {
    stop.abort(); passJob?.abort(); picked++
    cancelAnimationFrame(raf); watch.disconnect(); turn.dispose()
    scene.traverse(o => { o.geometry?.dispose(); o.material?.dispose?.() })
    earth.material.uniforms.map.value?.dispose()
    renderer.dispose(); renderer.forceContextLoss()
  }
}

export function passRow(p) {
  const seen = p.visible, from = new Date(seen ? p.seenFrom : p.rise)
  return h('div.pass', h('span', `${near(from)}, `, h('span.num', clock(from))), seen ? h('em', 'Visible') : h('span.dim.small', 'Not visible'),
    h('small', `${Math.max(1, Math.round((seen ? p.seenTo - p.seenFrom : p.set - p.rise) / 60e3))} min, from ${compass(seen ? p.azSeen : p.azRise)}, up to ${Math.round(seen ? p.seenTop : p.top)}° high`))
}
