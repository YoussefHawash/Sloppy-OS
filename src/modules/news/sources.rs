//! Where the news comes from. All were checked on 2026-12-29 with this app's own name.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Politics,
    Tech,
    Space,
    World,
}
pub const SECTIONS: [Section; 4] = [Section::Politics, Section::Tech, Section::Space, Section::World];

impl Section {
    pub fn name(self) -> &'static str {
        match self {
            Section::Politics => "US politics",
            Section::Tech => "Tech",
            Section::Space => "Space",
            Section::World => "World",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Section::Politics => 0xf2707a,
            Section::Tech => 0x22d3ee,
            Section::Space => 0x9d8cf8,
            Section::World => 0x3ddc97,
        }
    }
    /// Hours until a story counts for a third. Space moves slower.
    pub fn lasts(self) -> f64 {
        if self == Section::Space { 40.0 } else { 14.0 }
    }
}

pub const REGIONS: [&str; 5] = ["Middle East", "Africa", "Asia", "Europe", "Americas"];

pub struct Feed {
    pub outlet: &'static str,
    pub section: Section,
    /// Index into `REGIONS`.
    pub region: Option<usize>,
    /// An address, or `google:<search>` for an outlet without a feed of its own.
    pub url: &'static str,
    /// The outlet lets this app read its article pages. Otherwise it shows the summary and
    /// offers to open the story on the PC.
    pub readable: bool,
}

const fn feed(outlet: &'static str, section: Section, url: &'static str) -> Feed {
    Feed { outlet, section, region: None, url, readable: true }
}
const fn world(outlet: &'static str, region: usize, url: &'static str) -> Feed {
    Feed { outlet, section: Section::World, region: Some(region), url, readable: true }
}
impl Feed {
    /// Counts as an outlet reporting a story, but brings no stories of its own. Google News
    /// gives headlines only, and not always from the section that was asked for; ABC's
    /// politics feed is half American football.
    pub fn witness(&self) -> bool {
        self.url.starts_with("google:") || self.outlet == "ABC News"
    }
}
const fn closed(f: Feed) -> Feed {
    Feed { readable: false, ..f }
}

use Section::*;
const ME: usize = 0;
const AFRICA: usize = 1;
const ASIA: usize = 2;
const EUROPE: usize = 3;
const AMERICAS: usize = 4;

pub const FEEDS: &[Feed] = &[
    // US politics, from across the spectrum.
    feed("NPR", Politics, "https://feeds.npr.org/1014/rss.xml"),
    feed("PBS", Politics, "https://www.pbs.org/newshour/feeds/rss/politics"),
    closed(feed("Washington Post", Politics, "https://feeds.washingtonpost.com/rss/politics")),
    feed("Fox News", Politics, "https://moxie.foxnews.com/google-publisher/politics.xml"),
    feed("CBS News", Politics, "https://www.cbsnews.com/latest/rss/politics"),
    feed("NBC News", Politics, "https://feeds.nbcnews.com/nbcnews/public/politics"),
    feed("ABC News", Politics, "https://abcnews.go.com/abcnews/politicsheadlines"),
    feed("The Guardian", Politics, "https://www.theguardian.com/us-news/us-politics/rss"),
    closed(feed("Politico", Politics, "https://rss.politico.com/politics-news.xml")),
    closed(feed("The Hill", Politics, "https://thehill.com/homenews/feed/")),
    closed(feed("New York Times", Politics, "https://rss.nytimes.com/services/xml/rss/nyt/Politics.xml")),
    closed(feed("Wall Street Journal", Politics, "https://feeds.content.dowjones.io/public/rss/socialpoliticsfeed")),
    closed(feed("AP", Politics, "google:site:apnews.com politics when:2d")),
    closed(feed("CNN", Politics, "google:site:cnn.com politics when:2d")),
    closed(feed("MS NOW", Politics, "google:site:ms.now when:2d")),
    // Tech
    feed("The Verge", Tech, "https://www.theverge.com/rss/index.xml"),
    feed("Ars Technica", Tech, "https://feeds.arstechnica.com/arstechnica/index"),
    feed("TechCrunch", Tech, "https://techcrunch.com/feed/"),
    feed("Wired", Tech, "https://www.wired.com/feed/rss"),
    feed("BBC", Tech, "https://feeds.bbci.co.uk/news/technology/rss.xml"),
    feed("Engadget", Tech, "https://www.engadget.com/rss.xml"),
    feed("The Register", Tech, "https://www.theregister.com/headlines.atom"),
    feed("MIT Technology Review", Tech, "https://www.technologyreview.com/feed/"),
    feed("The Guardian", Tech, "https://www.theguardian.com/technology/rss"),
    feed("404 Media", Tech, "https://www.404media.co/rss/"),
    feed("CNBC", Tech, "https://www.cnbc.com/id/19854910/device/rss/rss.html"),
    feed("Rest of World", Tech, "https://restofworld.org/feed/latest"),
    closed(feed("New York Times", Tech, "https://rss.nytimes.com/services/xml/rss/nyt/Technology.xml")),
    // Space
    feed("NASA", Space, "https://www.nasa.gov/feed/"),
    feed("ESA", Space, "https://www.esa.int/rssfeed/Our_Activities/Space_Science"),
    feed("Space.com", Space, "https://www.space.com/feeds.xml"),
    feed("SpaceNews", Space, "https://spacenews.com/feed/"),
    feed("NASASpaceflight", Space, "https://www.nasaspaceflight.com/feed/"),
    feed("Universe Today", Space, "https://www.universetoday.com/feed/"),
    feed("Ars Technica", Space, "https://arstechnica.com/space/feed/"),
    feed("The Guardian", Space, "https://www.theguardian.com/science/space/rss"),
    closed(feed("Phys.org", Space, "https://phys.org/rss-feed/space-news/")),
    // World
    feed("BBC", World, "https://feeds.bbci.co.uk/news/world/rss.xml"),
    feed("The Guardian", World, "https://www.theguardian.com/world/rss"),
    feed("DW", World, "https://rss.dw.com/rdf/rss-en-all"),
    feed("France 24", World, "https://www.france24.com/en/rss"),
    feed("NPR", World, "https://feeds.npr.org/1004/rss.xml"),
    // These two are at home in a region, but report on all of them.
    feed("Egypt Independent", World, "https://www.egyptindependent.com/feed/"),
    feed("Euronews", World, "https://www.euronews.com/rss?level=theme&name=news"),
    closed(feed("New York Times", World, "https://rss.nytimes.com/services/xml/rss/nyt/World.xml")),
    closed(feed("Sky News", World, "https://feeds.skynews.com/feeds/rss/world.xml")),
    closed(feed("Reuters", World, "google:site:reuters.com/world when:2d")),
    closed(feed("AP", World, "google:site:apnews.com world when:1d")),
    world("BBC", ME, "https://feeds.bbci.co.uk/news/world/middle_east/rss.xml"),
    world("The Guardian", ME, "https://www.theguardian.com/world/middleeast/rss"),
    world("France 24", ME, "https://www.france24.com/en/middle-east/rss"),
    world("BBC", AFRICA, "https://feeds.bbci.co.uk/news/world/africa/rss.xml"),
    world("The Guardian", AFRICA, "https://www.theguardian.com/world/africa/rss"),
    world("France 24", AFRICA, "https://www.france24.com/en/africa/rss"),
    world("AllAfrica", AFRICA, "https://allafrica.com/tools/headlines/rdf/latest/headlines.rdf"),
    world("BBC", ASIA, "https://feeds.bbci.co.uk/news/world/asia/rss.xml"),
    world("The Guardian", ASIA, "https://www.theguardian.com/world/asia/rss"),
    world("France 24", ASIA, "https://www.france24.com/en/asia-pacific/rss"),
    world("CNA", ASIA, "https://www.channelnewsasia.com/api/v1/rss-outbound-feed?_format=xml&category=6511"),
    world("South China Morning Post", ASIA, "https://www.scmp.com/rss/91/feed"),
    closed(world("Times of India", ASIA, "https://timesofindia.indiatimes.com/rssfeeds/296589292.cms")),
    world("BBC", EUROPE, "https://feeds.bbci.co.uk/news/world/europe/rss.xml"),
    world("The Guardian", EUROPE, "https://www.theguardian.com/world/europe-news/rss"),
    world("France 24", EUROPE, "https://www.france24.com/en/europe/rss"),
    world("BBC", AMERICAS, "https://feeds.bbci.co.uk/news/world/latin_america/rss.xml"),
    world("The Guardian", AMERICAS, "https://www.theguardian.com/world/americas/rss"),
    world("France 24", AMERICAS, "https://www.france24.com/en/americas/rss"),
    world("MercoPress", AMERICAS, "https://en.mercopress.com/rss/"),
];

pub struct Channel {
    pub name: &'static str,
    pub about: &'static str,
    /// YouTube handle.
    pub handle: &'static str,
}
const fn tv(name: &'static str, about: &'static str, handle: &'static str) -> Channel {
    Channel { name, about, handle }
}
pub const CHANNELS: &[Channel] = &[
    tv("NBC News NOW", "United States", "NBCNews"),
    tv("ABC News Live", "United States", "ABCNews"),
    tv("CBS News", "United States", "CBSNews"),
    tv("Fox News", "United States", "FoxNews"),
    tv("MS NOW", "United States", "msnow"),
    tv("C-SPAN", "US Congress", "cspan"),
    tv("Al Jazeera English", "Qatar", "aljazeeraenglish"),
    tv("Sky News", "United Kingdom", "SkyNews"),
    tv("DW News", "Germany", "dwnews"),
    tv("France 24", "France", "France24_en"),
    tv("Euronews", "Europe", "euronews"),
    tv("CNA", "Singapore", "channelnewsasia"),
    tv("NHK World", "Japan", "NHKWORLDJAPAN"),
    tv("Bloomberg", "Business", "markets"),
    tv("NASA", "Space", "NASA"),
    tv("NASASpaceflight", "Space", "NASASpaceflight"),
];
