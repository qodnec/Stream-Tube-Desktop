//! Recommendations without an account: videos related to what was watched and
//! searched in Stream Tube. Everything it starts from is the local history; the
//! only requests are YouTube's ordinary "related videos" and search calls.
use crate::api::innertube;
use crate::api::types::{Item, VideoItem};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Recent videos the feed is built from, and how many come from further back.
const RECENT_SEEDS: usize = 6;
const OLDER_SEEDS: usize = 2;
const SEARCHES: usize = 3;
/// A finished feed is reused for a while; building one takes ~8 requests.
const KEEP: Duration = Duration::from_secs(20 * 60);
/// At most this many videos of one channel: YouTube's related lists lean on the
/// channel being watched, and one busy channel used to fill the feed (#309).
const PER_CHANNEL: usize = 4;

static CACHE: Mutex<Option<(Vec<Item>, Instant, u64)>> = Mutex::new(None);

/// Whether there's anything to base recommendations on.
pub fn available() -> bool {
    !crate::incognito::active()
        && crate::store::settings_snapshot().history_enabled
        && !crate::store::history_list("", 1).is_empty()
}

/// A fingerprint of the newest history entries, so a fresh watch rebuilds the feed.
fn history_mark() -> u64 {
    crate::store::history_list("", 3).iter().map(|h| h.watched_at as u64).sum()
}

/// Videos related to the local watch and search history, newest interests first,
/// without anything already watched. Empty when there's no history.
pub fn for_you() -> Vec<Item> {
    let mark = history_mark();
    if let Some((items, at, m)) = CACHE.lock().as_ref() {
        if at.elapsed() < KEEP && *m == mark {
            return items.clone();
        }
    }
    let history = crate::store::history_list("", 400);
    if history.is_empty() {
        return Vec::new();
    }
    let watched: HashSet<String> = history.iter().map(|h| h.video.id.clone()).collect();
    // seeds: the latest long videos (one per channel, for variety) plus a couple older ones
    let mut channels = HashSet::new();
    let longs: Vec<&VideoItem> = history
        .iter()
        .map(|h| &h.video)
        .filter(|v| !v.is_short)
        .filter(|v| channels.insert(v.channel_id.clone().unwrap_or_else(|| v.channel_name.clone())))
        .collect();
    let mut seeds: Vec<String> = longs.iter().take(RECENT_SEEDS).map(|v| v.id.clone()).collect();
    {
        use rand::seq::IndexedRandom;
        let older: Vec<&&VideoItem> = longs.iter().skip(RECENT_SEEDS).collect();
        seeds.extend(older.choose_multiple(&mut rand::rng(), OLDER_SEEDS).map(|v| v.id.clone()));
    }
    USED.lock().extend(seeds.iter().cloned()); // home-more (fork feature)
    let queries = crate::store::search_history("", SEARCHES);
    let lists: Vec<Vec<VideoItem>> = std::thread::scope(|s| {
        let mut hs = Vec::new();
        for id in &seeds {
            hs.push(s.spawn(move || innertube::watch_next(id, None).map(|w| videos(w.related)).unwrap_or_default()));
        }
        for q in &queries {
            hs.push(s.spawn(move || {
                innertube::search(q, &Default::default()).map(|p| videos(p.items).into_iter().take(8).collect()).unwrap_or_default()
            }));
        }
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let out = mix(lists, watched);
    if !out.is_empty() {
        *CACHE.lock() = Some((out.clone(), Instant::now(), mark));
    }
    out
}

/// home-more (fork feature): videos the feed was already built from (`for_you`, `more`).
static USED: std::sync::LazyLock<Mutex<HashSet<String>>> = std::sync::LazyLock::new(Default::default);
/// How many videos each further batch starts from: from the history, and from the feed.
const MORE_FROM_HISTORY: usize = 3;
const MORE_FROM_FEED: usize = 3;

/// home-more (fork feature): the next batch below a feed that shows `shown`. It goes
/// further back in the history, and on from videos already in the feed, so it doesn't
/// run out. An error when nothing could be fetched; empty when there is nothing new.
pub fn more(shown: &[VideoItem]) -> anyhow::Result<Vec<Item>> {
    let history = crate::store::history_list("", 400);
    let mut skip: HashSet<String> = history.iter().map(|h| h.video.id.clone()).collect();
    skip.extend(shown.iter().map(|v| v.id.clone()));
    let mut error = None;
    // a batch can hold nothing new: try other starting points before giving up
    for _ in 0..3 {
        let seeds = {
            let mut used = USED.lock();
            let past: Vec<&VideoItem> = history.iter().map(|h| &h.video).collect();
            let seeds = next_seeds(&past, shown, &used);
            used.extend(seeds.iter().cloned());
            seeds
        };
        if seeds.is_empty() {
            break;
        }
        let results: Vec<anyhow::Result<Vec<VideoItem>>> = std::thread::scope(|s| {
            let hs: Vec<_> = seeds.iter().map(|id| s.spawn(move || innertube::watch_next(id, None).map(|w| videos(w.related)))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("recommendation request failed")))).collect()
        });
        let mut lists = Vec::new();
        for (id, result) in seeds.iter().zip(results) {
            match result {
                Ok(list) => lists.push(list),
                Err(e) => {
                    USED.lock().remove(id);
                    error = Some(e);
                }
            }
        }
        if lists.is_empty() {
            break;
        }
        error = None;
        let out = mix(lists, skip.clone());
        if !out.is_empty() {
            return Ok(out);
        }
    }
    error.map_or(Ok(Vec::new()), Err)
}

/// Unused starting points: the newest in the history (one per channel), then random
/// ones from the feed, which make up for a short history.
fn next_seeds(history: &[&VideoItem], shown: &[VideoItem], used: &HashSet<String>) -> Vec<String> {
    use rand::seq::IndexedRandom;
    let mut channels = HashSet::new();
    let mut seeds: Vec<String> = history
        .iter()
        .filter(|v| !v.is_short && !used.contains(&v.id))
        .filter(|v| channels.insert(channel_key(v)))
        .take(MORE_FROM_HISTORY)
        .map(|v| v.id.clone())
        .collect();
    let feed: Vec<&VideoItem> = shown.iter().filter(|v| !v.is_short && !used.contains(&v.id)).collect();
    let want = MORE_FROM_HISTORY + MORE_FROM_FEED - seeds.len();
    seeds.extend(feed.choose_multiple(&mut rand::rng(), want).map(|v| v.id.clone()));
    seeds
}

/// Round robin across the lists, so every interest shows up near the top. Leaves out
/// `seen`, repeats, and more than a few videos of one channel.
fn mix(lists: Vec<Vec<VideoItem>>, mut seen: HashSet<String>) -> Vec<Item> {
    let mut out = Vec::new();
    let mut per_channel: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut iters: Vec<_> = lists.into_iter().map(|l| l.into_iter()).collect();
    loop {
        let mut any = false;
        for it in iters.iter_mut() {
            // up to two from each list per round
            for _ in 0..2 {
                if let Some(v) = it.next() {
                    any = true;
                    if seen.insert(v.id.clone()) {
                        let count = per_channel.entry(channel_key(&v)).or_default();
                        if *count < PER_CHANNEL {
                            *count += 1;
                            out.push(Item::Video(v));
                        }
                    }
                }
            }
        }
        if !any {
            break;
        }
    }
    spread_by_channel(out)
}

fn channel_key(v: &VideoItem) -> String {
    v.channel_id.clone().filter(|id| !id.is_empty()).unwrap_or_else(|| v.channel_name.clone())
}

/// Keeps the order, but holds a channel's video back while that channel already
/// has two among the last eight, so one channel that uploads a lot can't fill the
/// screen (#309). Nothing is dropped: held-back videos come once there's room.
pub fn spread_by_channel(items: Vec<Item>) -> Vec<Item> {
    const WINDOW: usize = 8;
    const MAX_IN_WINDOW: usize = 2;
    let mut pending: std::collections::VecDeque<Item> = items.into();
    let mut out: Vec<Item> = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let recent: Vec<String> = out
            .iter()
            .rev()
            .take(WINDOW)
            .filter_map(|i| match i {
                Item::Video(v) => Some(channel_key(v)),
                _ => None,
            })
            .collect();
        let fits = pending.iter().position(|i| match i {
            Item::Video(v) => {
                let key = channel_key(v);
                recent.iter().filter(|k| **k == key).count() < MAX_IN_WINDOW
            }
            _ => true,
        });
        // every channel left is crowded: take the next one anyway
        let next = pending.remove(fits.unwrap_or(0)).expect("not empty");
        out.push(next);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(id: &str, channel: &str) -> Item {
        Item::Video(VideoItem { id: id.into(), channel_id: Some(channel.into()), ..Default::default() })
    }

    fn channels(items: &[Item]) -> String {
        items.iter().filter_map(|i| i.as_video()).map(|v| v.channel_id.clone().unwrap()).collect()
    }

    #[test]
    fn a_busy_channel_is_spread_out_without_losing_videos() {
        let items = vec![v("1", "a"), v("2", "a"), v("3", "a"), v("4", "a"), v("5", "b"), v("6", "c"), v("7", "a")];
        let out = spread_by_channel(items);
        assert_eq!(out.len(), 7);
        // two of "a", then the others get a turn before more of "a"
        assert_eq!(channels(&out), "aabcaaa");
    }

    /// home-more (fork feature)
    #[test]
    fn further_batches_start_from_unused_videos() {
        let video = |id: &str, channel: &str| VideoItem { id: id.into(), channel_id: Some(channel.into()), ..Default::default() };
        let history = [video("h1", "a"), video("h2", "a"), video("h3", "b"), video("h4", "c"), video("h5", "d")];
        let past: Vec<&VideoItem> = history.iter().collect();
        let shown: Vec<VideoItem> = (0..10).map(|i| video(&format!("s{i}"), "z")).collect();
        let used: HashSet<String> = ["h1".to_string()].into();
        let seeds = next_seeds(&past, &shown, &used);
        assert_eq!(seeds[..3], ["h2", "h3", "h4"]);
        assert_eq!(seeds.len(), 6);
        assert!(seeds[3..].iter().all(|s| s.starts_with('s')));
        // the history is used up: the feed alone keeps it going
        let used: HashSet<String> = history.iter().map(|v| v.id.clone()).collect();
        assert_eq!(next_seeds(&past, &shown, &used).len(), 6);
        assert!(next_seeds(&past, &[], &used).is_empty());
    }

    /// home-more (fork feature)
    #[test]
    #[ignore = "network"]
    fn live_the_feed_goes_on_past_the_history() {
        for id in ["dQw4w9WgXcQ", "kJQP7kiw5Fk"] {
            crate::store::history_add(v(id, id).as_video().unwrap());
        }
        let mut shown: Vec<VideoItem> = for_you().iter().filter_map(|i| i.as_video().cloned()).collect();
        let mut sizes = vec![shown.len()];
        for _ in 0..8 {
            let batch = more(&shown).unwrap();
            assert!(!batch.is_empty(), "the feed ended: {sizes:?}");
            shown.extend(batch.iter().filter_map(|i| i.as_video().cloned()));
            sizes.push(shown.len());
        }
        println!("feed length after each batch: {sizes:?}");
        let ids: HashSet<&str> = shown.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids.len(), shown.len());
    }

    #[test]
    fn a_batch_leaves_out_what_is_already_shown() {
        let list = |ids: &[&str]| ids.iter().map(|id| v(id, id).as_video().unwrap().clone()).collect::<Vec<_>>();
        let out = mix(vec![list(&["1", "2", "3"]), list(&["2", "4"])], ["1".to_string()].into());
        let mut ids: Vec<_> = out.iter().map(|i| i.as_video().unwrap().id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["2", "3", "4"]);
    }

    #[test]
    fn varied_feeds_keep_their_order() {
        let items = vec![v("1", "a"), v("2", "b"), v("3", "a"), v("4", "c")];
        assert_eq!(channels(&spread_by_channel(items)), "abac");
    }
}

fn videos(items: Vec<Item>) -> Vec<VideoItem> {
    items
        .into_iter()
        .filter_map(|i| match i {
            Item::Video(v) if !v.is_short && !v.is_upcoming => Some(v),
            _ => None,
        })
        .collect()
}
