// Turns the Grad Atlas project's data files into the one JSON file the module reads.
//   node web/deploy/atlas-data.mjs <Grad Atlas project folder> > atlas.json
// The result is a personal plan: it goes to the tablet, never into this repository.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const dir = process.argv[2]
const code = ['data', 'expansion', 'america', 'space', 'more'].map(f => readFileSync(join(dir, f + '.js'), 'utf8')).join('\n')
const { urls, countries, fields, unis, programs, entry, rates, qs, aid, overrides, awardIndex, rounds, plan, stateOf, usSearch } =
  new Function(code + '\nreturn {urls,countries,fields,unis,programs,entry,rates,qs,aid,overrides,awardIndex,rounds,plan,stateOf,usSearch}')()

const FUNDS = { 'Tuition + living': ['Full scholarship', 2], 'No tuition': ['No tuition', 2], 'Tuition waiver': ['Tuition scholarship', 2], 'Research funding': ['Paid research', 1], 'Partial funding': ['Partial scholarship', 1], 'Check funding': ['Check funding', 0], 'Self-funded': ['Self-funded', 0] }
const problems = []
const link = (key, where) => {
  if (!/^https?:\/\//.test(urls[key] || '')) problems.push(`${where}: no address for "${key}"`)
  return urls[key]
}
const fund = (a, where) => {
  if (!a || !FUNDS[a[2]]) { problems.push(`${where}: no funding`); return null }
  const [name, place, type, date, text, how, key] = a
  return { name, place, date, text, how, type: FUNDS[type][0], level: FUNDS[type][1], url: link(key, where) }
}

const list = programs.map(p => {
  const over = overrides[p.url] || {}, [uni, city, country, dates, timing, source, full] = unis[p.u]
  const [academic, materials, req, other, otherName] = entry[p.url] || []
  if (!academic) problems.push(`${p.url}: no requirements`)
  const src = p.u === 'us16' ? p.url : over.source || source, r = rates[p.url], rank = qs[p.u]
  return {
    key: p.url, degree: p.degree, name: p.name, uni, full: full?.length > 5 ? full : uni,
    city: p.url === 'us21_B13.1' ? 'Silicon Valley' : city, country,
    fields: [...p.tags].map(Number), summary: p.summary, tip: p.prep,
    // [opens, closes] of the Fall 2028 round, when last year's dates are known
    round: rounds[p.url] || (over.dates ? null : rounds[p.u]) || null,
    dates: over.dates || dates, timing: over.timing || timing,
    fund: fund(over.funding || aid[p.u], p.url), academic, materials,
    req: link(req, p.url), other: other ? [link(other, p.url), otherName] : null,
    rate: r ? { value: r[0], year: String(r[1]), note: r[2], url: link(r[3], p.url), offer: p.u === 'ub' } : null,
    rank: rank ? { value: String(rank[0]).replace('=', ''), url: rank[1] } : null,
    url: link(p.url, p.url), source: urls[src] || null,
    find: [stateOf(p), usSearch(p.u)].join(' ').trim(),
  }
})

// The scholarships that cover full tuition or more; the others are on each program.
const names = { sa: 'Saarland University', tud: 'TU Darmstadt', che: 'TU Chemnitz', tuh: 'Hamburg University of Technology' }
const awards = ['fb', 'er', 'eth', 'ki', 'sa', 'tud', 'che', 'tuh', 'bme', 'kt', 'aa', 'mil'].map(k => {
  const a = fund(awardIndex[k], k)
  return names[k] ? { ...a, name: names[k] } : a
})

if (new Set(list.map(p => p.key)).size !== list.length) problems.push('two programs share a key')
if (problems.length) { console.error('Grad Atlas data has problems:\n  ' + problems.join('\n  ')); process.exit(1) }
process.stdout.write(JSON.stringify({
  countries: Object.fromEntries(Object.entries(countries).map(([k, v]) => [k, v[0]])), fields, programs: list, awards,
  stages: plan.map(([date, name, , text, tasks]) => ({ date, name, text, tasks: tasks.map(([id, label, old]) => ({ id, label, old })) })),
  // Ids used by the first version of the site, for progress saved back then.
  oldPrograms: [null, 'b1', null, 'c11', 'c4', 'b0', null, 'd4', null, 'b2', 'c8', 'd7', 'e1', 'd2', 'd1', 'c9', 'c5', 'e6', 'ep', 'signal'],
  spacex: urls['sp-x'],
}))
