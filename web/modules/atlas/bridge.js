// Runs inside the Grad Atlas page, before its own script. Restores the progress saved
// on the tablet, then sends every change back, so any computer shows the same plan.
(() => {
  const mine = k => /^(gradAtlas|atlas)-/.test(k)
  let saved = {}
  try { saved = JSON.parse(document.getElementById('sloppy-saved').textContent) } catch {}
  try {
    for (const k of Object.keys(localStorage)) if (mine(k) && !(k in saved)) localStorage.removeItem(k)
    for (const [k, v] of Object.entries(saved)) localStorage.setItem(k, v)
  } catch {}

  let waiting = {}, timer = 0, busy = false
  const tell = state => parent.postMessage({ atlas: state }, location.origin)
  async function send() {
    if (busy || !Object.keys(waiting).length) return
    const batch = waiting
    waiting = {}; busy = true
    try {
      const r = await fetch('/api/atlas/progress', { method: 'PUT', headers: { 'X-Sloppy-Web': '1', 'Content-Type': 'application/json' }, body: JSON.stringify(batch), keepalive: true })
      if (!r.ok) throw 0
      tell('saved')
    } catch {
      waiting = { ...batch, ...waiting }
      tell('failed')
      timer = setTimeout(send, 5000)
    }
    busy = false
    if (Object.keys(waiting).length && !timer) timer = setTimeout(send, 200)
  }
  const set = Storage.prototype.setItem
  Storage.prototype.setItem = function (k, v) {
    const before = this === localStorage && mine(k) ? this.getItem(k) : null
    set.call(this, k, v)
    if (this !== localStorage || !mine(k) || before === String(v)) return
    waiting[k] = String(v)
    clearTimeout(timer)
    timer = setTimeout(() => { timer = 0; send() }, 250)
  }
  addEventListener('pagehide', send)
})()
