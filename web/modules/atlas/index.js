import { h, fill, api, dialog, toast, fail, icon } from '/lib.js'

// Copies the progress out of the original Grad Atlas file; dragged to the bookmarks bar.
const COPY = `javascript:(()=>{const o={};for(const k of Object.keys(localStorage))if(/^(gradAtlas|atlas)-/.test(k))o[k]=localStorage[k];prompt('Copy this, then paste it into Sloppy Web:',JSON.stringify(o))})()`

function bring(reload) {
  const box = h('textarea.field', { rows: 4, placeholder: 'Paste it here', 'aria-label': 'Copied progress', style: { width: '100%' } })
  const mark = h('a.mark', { onclick: e => { e.preventDefault(); toast('Drag this button to your bookmarks bar.') } }, 'Copy Grad Atlas progress')
  mark.setAttribute('href', COPY)
  return dialog(close => h('div', h('h2', 'Bring over your old progress'),
    h('p.muted', 'Your ticks and saved programs from the old file are still in the browser you used. This moves them here and replaces what Sloppy Web has now.'),
    h('ol.how', h('li', h('span', 'Drag this to your bookmarks bar:'), h('div', mark)),
      h('li', h('span', 'Open the old Grad Atlas file, click that bookmark, and copy the text it shows.')),
      h('li', h('span', 'Paste the text here:'), box)),
    h('div.actions', h('button.btn', { onclick: close }, 'Cancel'), h('button.btn.main', {
      onclick: async () => {
        let v
        try { v = JSON.parse(box.value) } catch { v = null }
        if (!v || typeof v !== 'object' || !Object.keys(v).some(k => k.startsWith('gradAtlas-'))) return toast("That text isn't Grad Atlas progress. Copy all of it and try again.", { bad: true })
        try { await api('atlas/progress', { method: 'PUT', body: v }); close(); reload(); toast('Your progress is here now.') } catch (e) { fail(e) }
      },
    }, 'Bring it over'))), 'Bring over your old progress')
}

export default {
  mount({ view, right }) {
    view.classList.add('fill')
    const state = h('span.small.dim', 'Progress is saved on the tablet')
    const frame = h('iframe.atlas', { title: 'Grad Atlas', src: '/api/atlas/page' })
    const reload = () => { frame.src = '/api/atlas/page' }
    const heard = e => {
      if (e.origin !== location.origin || e.source !== frame.contentWindow || !e.data?.atlas) return
      const bad = e.data.atlas === 'failed'
      state.textContent = bad ? "Couldn't save. Trying again…" : 'Saved on the tablet'
      state.className = bad ? 'small down' : 'small dim'
    }
    addEventListener('message', heard)
    fill(right, state, h('button.btn', { onclick: () => bring(reload) }, 'Bring over old progress'),
      h('a.btn', { href: '/api/atlas/page', target: '_blank' }, icon('open'), 'Full page'))
    api('atlas/status').then(s => fill(view, s.ready ? h('div.atlas-wrap', frame)
      : h('div.empty', { style: { flex: '1' } }, h('h2', "Grad Atlas isn't on the tablet yet"), h('p', 'Run scripts/deploy-web.sh on your computer to copy it over.')))).catch(fail)
    return () => removeEventListener('message', heard)
  },
}
