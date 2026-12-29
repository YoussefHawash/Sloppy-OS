// Makes assets/space/land.bin: the dots that draw the land on the Space globe, as
// little-endian i16 pairs (longitude, latitude) in tenths of a degree.
//   node scripts/space-land.mjs
import fs from 'node:fs'
const root = new URL('..', import.meta.url), vendor = new URL('web/static/vendor/', root)
const { feature } = await import('data:text/javascript;base64,' + fs.readFileSync(new URL('topo.js', vendor)).toString('base64'))
const topo = JSON.parse(fs.readFileSync(new URL('countries-50m.json', vendor)))
const land = feature(topo, topo.objects.land), STEP = 1.3
const polys = (land.features || [land]).flatMap(f => f.geometry.type === 'Polygon' ? [f.geometry.coordinates] : f.geometry.coordinates).map(poly => poly.map(ring => {
  // Unroll rings that cross the 180° line, and close the one around the pole.
  const out = []
  let turn = 0
  ring.forEach(([a, b], i) => {
    if (i) { const d = a - ring[i - 1][0]; if (d > 180) turn -= 360; else if (d < -180) turn += 360 }
    out.push([a + turn, b])
  })
  if (Math.abs(out.at(-1)[0] - out[0][0]) > 180) { const pole = out[0][1] < 0 ? -90 : 90; out.push([out.at(-1)[0], pole], [out[0][0], pole]) }
  return out
}))
const boxes = polys.map(p => [0, 1].map(k => [Math.min(...p[0].map(q => q[k])), Math.max(...p[0].map(q => q[k]))]))
const inside = (lon, lat) => polys.some((poly, i) => [-360, 0, 360].some(o => {
  const x = lon + o, [[x0, x1], [y0, y1]] = boxes[i]
  if (x < x0 || x > x1 || lat < y0 || lat > y1) return false
  let odd = false
  for (const r of poly) for (let i = 0, j = r.length - 1; i < r.length; j = i++) {
    const [a, b] = r[i], [c, d] = r[j]
    if (b > lat !== d > lat && x < (c - a) * (lat - b) / (d - b) + a) odd = !odd
  }
  return odd
}))
const out = []
for (let lat = -89; lat <= 89; lat += STEP) {
  const n = Math.max(1, Math.round(360 * Math.cos(lat * Math.PI / 180) / STEP))
  for (let i = 0; i < n; i++) { const lon = -180 + 360 * (i + .5) / n; if (inside(lon, lat)) out.push(Math.round(lon * 10), Math.round(lat * 10)) }
}
fs.writeFileSync(new URL('assets/space/land.bin', root), Buffer.from(Int16Array.from(out).buffer))
console.log(out.length / 2, 'dots')
