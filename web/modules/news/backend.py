"""Headlines from many outlets, live TV through YouTube, and stock heatmaps."""
import json
import re

import feeds
from core import HttpError, fetch

# id: (name, section, feed URL or "google:<site>")
# CNN's own feeds stopped updating in 2023 and MS NOW (the former MSNBC), AP and
# Reuters publish none, so their headlines come from Google News.
SOURCES = {
    "cnn": ("CNN", "us", "google:cnn.com"),
    "msnow": ("MS NOW", "us", "google:ms.now"),
    "nbc": ("NBC News", "us", "https://feeds.nbcnews.com/nbcnews/public/news"),
    "abc": ("ABC News", "us", "https://abcnews.go.com/abcnews/topstories"),
    "cbs": ("CBS News", "us", "https://www.cbsnews.com/latest/rss/main"),
    "fox": ("Fox News", "us", "https://moxie.foxnews.com/google-publisher/latest.xml"),
    "npr": ("NPR", "us", "https://feeds.npr.org/1001/rss.xml"),
    "nyt": ("New York Times", "us", "https://rss.nytimes.com/services/xml/rss/nyt/HomePage.xml"),
    "politico": ("Politico", "us", "https://rss.politico.com/politics-news.xml"),
    "ap": ("AP", "world", "google:apnews.com"),
    "reuters": ("Reuters", "world", "google:reuters.com"),
    "bbc": ("BBC", "world", "https://feeds.bbci.co.uk/news/world/rss.xml"),
    "guardian": ("The Guardian", "world", "https://www.theguardian.com/world/rss"),
    "dw": ("DW", "world", "https://rss.dw.com/rdf/rss-en-all"),
    "france24": ("France 24", "world", "https://www.france24.com/en/rss"),
    "sky": ("Sky News", "world", "https://feeds.skynews.com/feeds/rss/world.xml"),
    "cnbc": ("CNBC", "business", "https://www.cnbc.com/id/100003114/device/rss/rss.html"),
    "bloomberg": ("Bloomberg", "business", "https://feeds.bloomberg.com/markets/news.rss"),
    "marketwatch": ("MarketWatch", "business", "https://feeds.content.dowjones.io/public/rss/mw_topstories"),
    "verge": ("The Verge", "tech", "https://www.theverge.com/rss/index.xml"),
    "ars": ("Ars Technica", "tech", "https://feeds.arstechnica.com/arstechnica/index"),
}

# id: (name, region, YouTube handle, channel id, the outlet's own live page)
CHANNELS = {
    "cnn": ("CNN", "US", "CNN", "UCupvZG-5ko_eiXAupbDfxWw", "https://www.cnn.com/live-tv"),
    "msnow": ("MS NOW", "US", "msnow", "UCaXkIU1QidjPwiAYu6GcHjg", "https://www.ms.now/live"),
    "nbc": ("NBC News NOW", "US", "NBCNews", "UCeY0bbntWzzVIaj2z3QigXg", "https://www.nbcnews.com/now"),
    "abc": ("ABC News Live", "US", "ABCNews", "UCBi2mrWuNuyYy4gbM6fU18Q", "https://abcnews.go.com/live"),
    "cbs": ("CBS News", "US", "CBSNews", "UC8p1vwvWtl6T73JiExfWs1g", "https://www.cbsnews.com/live/"),
    "fox": ("Fox News", "US", "FoxNews", "UCXIJgqnII2ZOINSWNOGFThA", "https://www.foxnews.com/video"),
    "bloomberg": ("Bloomberg", "Business", "markets", "UCIALMKvObZNtJ6AmdCLP7Lg", "https://www.bloomberg.com/live/us"),
    "yahoo": ("Yahoo Finance", "Business", "YahooFinance", "UCEAZeUIeJs0IjQiqTCdVSIg", "https://finance.yahoo.com/live/"),
    "cnbc": ("CNBC", "Business", "CNBCtelevision", "UCrp_UI8XtuYfpiqluWLD7Lw", "https://www.cnbc.com/live-tv/"),
    "aje": ("Al Jazeera English", "World", "aljazeeraenglish", "UCNye-wNBqNL5ZzHSJj3l8Bg", "https://www.aljazeera.com/live"),
    "sky": ("Sky News", "World", "SkyNews", "UCoMdktPbSTixAyNGwb-UYkQ", "https://news.sky.com/watch-live"),
    "dw": ("DW News", "World", "dwnews", "UCknLrEdhRCp1aegoMqRaCZg", "https://www.dw.com/en/live-tv/channel-english"),
    "france24": ("France 24", "World", "France24_en", "UCQfwfsi5VrQ8yKZ-UWmAEFg", "https://www.france24.com/en/live"),
    "euronews": ("Euronews", "World", "euronews", "UCSrZ3UV4jOidv8ppoVuvW9Q", "https://www.euronews.com/live"),
    "reuters": ("Reuters", "World", "Reuters", "UChqUTb7kYRX8-EiaN3XFrSQ", "https://www.reuters.com/video/"),
    "ap": ("AP", "World", "AssociatedPress", "UC52X5wxOL_s5yw0dQk7NtgA", "https://apnews.com/video"),
}

INDICES = [
    ("SP:SPX", "S&P 500", "US"), ("NASDAQ:IXIC", "Nasdaq", "US"), ("DJ:DJI", "Dow Jones", "US"),
    ("CBOE:VIX", "VIX volatility", "US"),
    ("TVC:UKX", "FTSE 100", "Europe"), ("XETR:DAX", "DAX", "Europe"), ("TVC:CAC40", "CAC 40", "Europe"),
    ("TVC:NI225", "Nikkei 225", "Asia"), ("HSI:HSI", "Hang Seng", "Asia"), ("SSE:000001", "Shanghai", "Asia"),
    ("NSE:NIFTY", "Nifty 50", "Asia"),
    ("EGX:EGX30", "EGX 30", "Middle East"), ("TADAWUL:TASI", "Tadawul", "Middle East"),
    ("TVC:GOLD", "Gold", "Assets"), ("TVC:UKOIL", "Brent oil", "Assets"), ("BITSTAMP:BTCUSD", "Bitcoin", "Assets"),
    ("FX_IDC:USDEGP", "USD / EGP", "Assets"),
]
SECTORS = {
    "Electronic Technology": "Hardware & chips", "Technology Services": "Software & internet",
    "Finance": "Finance", "Health Technology": "Pharma & medical", "Health Services": "Health services",
    "Retail Trade": "Retail", "Consumer Non-Durables": "Everyday goods", "Consumer Durables": "Cars & durables",
    "Consumer Services": "Consumer services", "Energy Minerals": "Oil & gas", "Non-Energy Minerals": "Metals & materials",
    "Producer Manufacturing": "Manufacturing", "Process Industries": "Chemicals & process", "Utilities": "Utilities",
    "Industrial Services": "Industrial services", "Commercial Services": "Commercial services",
    "Communications": "Telecom", "Transportation": "Transport", "Distribution Services": "Distribution",
}
COLUMNS = ["name", "description", "close", "change", "Perf.W", "Perf.1M", "Perf.YTD", "market_cap_basic", "sector", "country", "currency"]


def scan(market, query):
    data = fetch(f"https://scanner.tradingview.com/{market}/scan", json.dumps(query).encode(),
                 {"Content-Type": "application/json"})
    return json.loads(data)["data"]


def stocks(region):
    # "is_primary" drops second listings of the same company.
    filters = [{"left": "is_primary", "operation": "equal", "right": True},
               {"left": "type", "operation": "in_range", "right": ["stock", "dr"]},
               {"left": "market_cap_basic", "operation": "greater", "right": 1_000_000_000}]
    if region == "us":
        filters.append({"left": "exchange", "operation": "in_range", "right": ["NASDAQ", "NYSE", "AMEX"]})
        filters.append({"left": "country", "operation": "equal", "right": "United States"})
    else:
        # The US has its own map; next to it every other market would be a sliver.
        filters.append({"left": "country", "operation": "nequal", "right": "United States"})
    rows = scan("america" if region == "us" else "global", {
        "columns": COLUMNS, "filter": filters, "options": {"lang": "en"},
        "sort": {"sortBy": "market_cap_basic", "sortOrder": "desc"}, "range": [0, 500]})
    out, seen = [], set()
    for r in rows:
        v = dict(zip(COLUMNS, r["d"]))
        if not v["market_cap_basic"] or v["change"] is None or v["description"] in seen:
            continue
        seen.add(v["description"])
        out.append({"id": r["s"], "symbol": v["name"], "name": v["description"], "price": v["close"],
                    "currency": v["currency"], "cap": v["market_cap_basic"],
                    "group": SECTORS.get(v["sector"], v["sector"] or "Other") if region == "us" else v["country"] or "Other",
                    "sector": SECTORS.get(v["sector"], v["sector"] or "Other"), "country": v["country"] or "",
                    "change": {"d": v["change"], "w": v["Perf.W"], "m": v["Perf.1M"], "y": v["Perf.YTD"]}})
    if len(out) < 50:
        raise ValueError(f"only {len(out)} stocks came back")
    return out


def indices():
    rows = {r["s"]: r["d"] for r in scan("global", {
        "symbols": {"tickers": [i[0] for i in INDICES]}, "columns": ["close", "change"]})}
    out = [{"id": s, "name": n, "region": g, "price": rows[s][0], "change": rows[s][1]}
           for s, n, g in INDICES if rows.get(s) and rows[s][0] is not None and rows[s][1] is not None]
    if not out:
        raise ValueError("no indices came back")
    return out


def articles(url):
    items = feeds.google_news(url[7:]) if url.startswith("google:") else feeds.feed(url)
    for a in items:
        # Politico links to camera files of up to 10 MB and offers no smaller size.
        if a["image"] and "static.politico.com/" in a["image"] and not 0 < feeds.size(a["image"]) < 400_000:
            a["image"] = None
    return items


def key(title):
    return re.sub(r"[^a-z0-9]+", "", title.lower())[:70]


def setup(app):
    cache, store = app.cache, app.store

    @app.route("GET", "articles")
    def get_articles(req):
        hidden = set(store.get("news", "hidden", []))
        force = req.query.get("refresh") == "1"
        sources, items, jobs = [], [], []
        for sid, (name, section, url) in SOURCES.items():
            info = {"id": sid, "name": name, "section": section, "on": sid not in hidden,
                    "count": 0, "at": None, "error": None, "loading": False}
            sources.append(info)
            if sid in hidden:
                continue
            jobs.append((info, *cache.want(f"news-{sid}", 600, lambda u=url: articles(u), force)))
        running = {f"news-{i['id']}": job for i, _, job in jobs if job}
        done = cache.settle(running) if req.query.get("wait") else {}
        for info, item, job in jobs:
            if fresh := done.get(f"news-{info['id']}"):
                item, job = fresh, None
            info.update(at=item["at"] or None, error=item["error"], loading=job is not None)
            for a in item["value"] or []:
                items.append({**a, "source": info["id"]})
                info["count"] += 1
        items.sort(key=lambda a: -(a["time"] or 0))
        seen, unique = set(), []
        for a in items:
            k = key(a["title"])
            if k not in seen:
                seen.add(k)
                unique.append(a)
        return {"articles": unique, "sources": sources, "loading": sum(s["loading"] for s in sources)}

    @app.route("PUT", "hidden")
    def put_hidden(req):
        value = req.json().get("hidden")
        if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
            raise HttpError(400, "Expected a list of sources.")
        store.set("news", "hidden", [s for s in SOURCES if s in value])
        return {"hidden": store.get("news", "hidden")}

    @app.route("GET", "saved")
    def get_saved(req):
        return {"saved": store.get("news", "saved", [])}

    @app.route("PUT", "saved")
    def put_saved(req):
        a = req.json()
        url, title = feeds.link(a.get("url") if isinstance(a.get("url"), str) else ""), str(a.get("title", ""))[:240]
        if not url or not title:
            raise HttpError(400, "That article has no link.")
        with store.transaction():
            saved = [s for s in store.get("news", "saved", []) if s["url"] != url]
            if a.get("saved"):
                time_ = a.get("time")
                image = feeds.link(a["image"]) if isinstance(a.get("image"), str) else None
                saved.insert(0, {"url": url, "title": title, "source": str(a.get("source", ""))[:40],
                                 "summary": str(a.get("summary", ""))[:300], "image": image,
                                 "time": time_ if isinstance(time_, (int, float)) else None})
            store.set("news", "saved", saved[:500])
        store.backup()
        return {"saved": saved[:500]}

    @app.route("GET", "live")
    def get_live(req):
        out = []
        for cid, (name, region, handle, channel, page) in CHANNELS.items():
            item, job = cache.want(f"live-{cid}", 900, lambda h=handle, c=channel: feeds.youtube_live(h, c),
                                   req.query.get("refresh") == "1")
            out.append({"id": cid, "name": name, "region": region, "page": page, "now": item["value"],
                        "at": item["at"] or None, "error": item["error"], "loading": job is not None})
        return {"channels": out, "loading": sum(c["loading"] for c in out)}

    @app.route("GET", "markets")
    def get_markets(req):
        region = req.query.get("region", "us")
        if region not in ("us", "world"):
            raise HttpError(400, "Unknown region.")
        force = req.query.get("refresh") == "1"
        item = cache.get(f"stocks-{region}", 300, lambda: stocks(region), force=force)
        try:
            idx = cache.get("indices", 300, indices, force=force)["value"]
        except HttpError:
            idx = []
        return {"stocks": item["value"], "at": item["at"], "error": item["error"], "indices": idx}

    @app.route("GET", "indices")
    def get_indices(req):
        item = cache.get("indices", 300, indices)
        return {"indices": item["value"], "at": item["at"]}
