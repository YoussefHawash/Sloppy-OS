// Orbit maths shared by the globe, the sky and Home. Positions use SGP4 (satellite.js).
import { json2satrec, propagate, gstime, eciToEcf, eciToGeodetic, ecfToLookAngles, sunPos, jday } from '../../vendor/sat.js'
import { api } from '../../lib.js'

export const RE = 6371, DEG = Math.PI / 180
const cache = {}

export async function group(id) {
  const old = cache[id]
  if (old && Date.now() - old.when < 3600e3) return old.sats
  const d = await api('space/orbits/' + id)
  const sats = []
  for (const r of d.rows) {
    const o = Object.fromEntries(d.fields.map((f, i) => [f, r[i]]))
    const name = FAMOUS[o.NORAD_CAT_ID] || pretty(o.OBJECT_NAME)
    sats.push({ id: o.NORAD_CAT_ID, name, launched: o.OBJECT_ID.slice(0, 4), period: 1440 / o.MEAN_MOTION, incl: o.INCLINATION, o, _rec: null })
  }
  sats.at = d.at
  cache[id] = { when: Date.now(), sats }
  return sats
}
const FAMOUS = { 25544: 'International Space Station', 48274: 'Tiangong space station', 20580: 'Hubble Space Telescope' }
const KEEP = new Set(['ISS', 'CSS', 'GPS', 'NOAA', 'USA', 'GOES', 'BIIR', 'BIIRM', 'BIIF', 'BIII', 'PRN', 'SL', 'CZ', 'H', 'R/B', 'DEB', 'SES', 'II', 'III', 'IV', 'VI', 'VII', 'AO', 'SAOCOM', 'COSMO', 'ESA', 'XMM', 'HST'])
/** CelesTrak writes everything in capitals. */
function pretty(s) {
  return s.replace(/ R\/B/, ' rocket body').replace(/ DEB\b/, ' debris').replace(/\b[A-Z][A-Z/]+/g, w => KEEP.has(w) || w.length < 4 ? w : w[0] + w.slice(1).toLowerCase())
}
/** Built on first use: setting up 17,000 orbits at once would freeze the page. */
export const rec = s => s._rec ||= json2satrec({ EPHEMERIS_TYPE: 0, CLASSIFICATION_TYPE: 'U', ELEMENT_SET_NO: 999, REV_AT_EPOCH: 0, ...s.o })

export function eci(s, date) {
  const p = propagate(rec(s), date)
  return p && p.position && Number.isFinite(p.position.x) ? p : null
}
export function ground(s, date) {
  const p = eci(s, date)
  if (!p) return null
  const g = eciToGeodetic(p.position, gstime(date)), v = p.velocity
  return { lat: g.latitude / DEG, lon: ((g.longitude / DEG + 540) % 360) - 180, alt: g.height, speed: Math.hypot(v.x, v.y, v.z) }
}
/** Unit vector to the Sun in the satellite's inertial frame. */
export function sunDir(date) {
  const j = jday(date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate(), date.getUTCHours(), date.getUTCMinutes(), date.getUTCSeconds())
  const r = sunPos(j).rsun, n = Math.hypot(r.x, r.y, r.z)
  return { x: r.x / n, y: r.y / n, z: r.z / n }
}
export function sunlit(pos, sun) {
  const d = pos.x * sun.x + pos.y * sun.y + pos.z * sun.z
  if (d > 0) return true
  return Math.hypot(pos.x - d * sun.x, pos.y - d * sun.y, pos.z - d * sun.z) > RE
}
export function observer(place) { return { latitude: place.lat * DEG, longitude: place.lon * DEG, height: 0.05 } }

/** Where it is in the sky: azimuth and elevation in degrees, range in km. */
export function look(s, date, obs) {
  const p = eci(s, date)
  if (!p) return null
  const a = ecfToLookAngles(obs, eciToEcf(p.position, gstime(date)))
  return { az: a.azimuth / DEG, el: a.elevation / DEG, range: a.rangeSat, pos: p.position }
}
export function sunElevation(date, obs) {
  const s = sunDir(date), au = 149597870
  return ecfToLookAngles(obs, eciToEcf({ x: s.x * au, y: s.y * au, z: s.z * au }, gstime(date))).elevation / DEG
}
const COMPASS = ['N', 'NNE', 'NE', 'ENE', 'E', 'ESE', 'SE', 'SSE', 'S', 'SSW', 'SW', 'WSW', 'W', 'WNW', 'NW', 'NNW']
export const compass = az => COMPASS[Math.round(((az % 360) + 360) % 360 / 22.5) % 16]

/**
 * Passes above `min` degrees. A pass counts as visible when, at some moment, the
 * satellite is in sunlight while the sky at your place is dark (Sun below −6°).
 * Yields to the page between chunks; pass an AbortSignal to stop early.
 */
export async function passes(s, place, { from = new Date(), hours = 72, min = 10, max = 8, signal, visibleOnly = false } = {}) {
  const obs = observer(place), out = [], t0 = from.getTime(), end = t0 + hours * 3600e3
  if (s.period > 600) return out // too slow to have passes in the usual sense
  const el = t => look(s, new Date(t), obs)?.el ?? -90
  const step = Math.min(60e3, s.period * 600) // a minute, less than any low pass lasts above 10°
  const cross = (a, b, up) => { for (let i = 0; i < 12; i++) { const m = (a + b) / 2; (el(m) > min) === up ? b = m : a = m } return b }
  let before = el(t0), rise = before > min ? t0 : 0, n = 0
  for (let t = t0 + step; t <= end; t += step) {
    if (++n % 400 === 0) { await new Promise(r => setTimeout(r)); if (signal?.aborted) return out }
    const e = el(t)
    if (e > min && !rise) rise = cross(t - step, t, true)
    if (e <= min && rise) {
      const set = cross(t - step, t, false), p = { sat: s, rise, set, top: -90, visible: false }
      for (let i = 0; i <= 40; i++) {
        const at = rise + (set - rise) * i / 40, d = new Date(at), l = look(s, d, obs)
        if (!l) continue
        if (i === 0) p.azRise = l.az
        if (i === 40) p.azSet = l.az
        if (l.el > p.top) { p.top = l.el; p.topAt = at; p.azTop = l.az; p.range = l.range }
        if (sunlit(l.pos, sunDir(d)) && sunElevation(d, obs) < -6) {
          if (!p.visible) { p.visible = true; p.seenFrom = at; p.azSeen = l.az }
          p.seenTo = at; p.seenTop = Math.max(p.seenTop ?? 0, l.el)
        }
      }
      rise = 0
      if (p.top > min && (!visibleOnly || p.visible)) { out.push(p); if (out.length >= max) return out }
    }
    before = e
  }
  return out
}
