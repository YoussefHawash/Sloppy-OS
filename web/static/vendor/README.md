# Vendored files

Bundled with esbuild from npm; only the parts in use.

| File | Package | Licence |
|---|---|---|
| globe.js | three 0.188.0 | MIT, © three.js authors |
| sat.js | satellite.js 7.2.0 | MIT, © Shashwat Kandadai, UCSC and contributors |
| astro.js | astronomy-engine 2.1.19 | MIT, © Don Cross |
| topo.js | topojson-client 3.1.0 | ISC, © Mike Bostock |
| countries-50m.json | world-atlas 2.0.2 (Natural Earth) | ISC, © Mike Bostock; data public domain |
| sky.json | d3-celestial 0.7.35, trimmed to magnitude 6 | BSD-3-Clause, © Olaf Frohn |
| geist-*.woff2 | @fontsource-variable/geist, geist-mono 5.3.1 | OFL-1.1, © Vercel and basement.studio |

`globe.js` exports the classes `modules/space/globe.js` imports, `sat.js` the SGP4 and coordinate
functions used in `modules/space/orbits.js`, and `astro.js` the functions used in `modules/space/sky.js`.
