use std::{collections::HashSet, sync::LazyLock};

use serde_json::Value;
use serenity::async_trait;
use songbird::input::{
    AudioStream, AudioStreamError, Compose, Input, YoutubeDl, core::io::MediaSource, metadata::YoutubeDlOutput,
};
use tokio::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub url: String,
    pub id: String,
}

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(reqwest::Client::new);

/// A search term or a URL, resolved to its first track.
pub async fn resolve(query: &str) -> Option<Track> {
    // The `ytsearch1:` prefix also keeps a query starting with `-` from being read as a yt-dlp flag.
    let target = if query.starts_with("https://") || query.starts_with("http://") {
        query.to_owned()
    } else {
        format!("ytsearch1:{query}")
    };
    let j = ytdlp(&["--no-playlist", "--flat-playlist", &target]).await?;
    match j["entries"].as_array() {
        Some(entries) => track(entries.first()?),
        None => track(&j),
    }
}

/// The first song in the last played track's YouTube Mix that `played` has not had yet, for autoplay.
pub async fn related(played: &[Track]) -> Option<Track> {
    let id = &played.last()?.id;
    let mix = format!("https://www.youtube.com/watch?v={id}&list=RD{id}");
    // 24 entries cost the same single request as 5.
    let j = ytdlp(&["--flat-playlist", "--playlist-items", "2-25", &mix]).await?;
    j["entries"].as_array()?.iter().filter_map(track).find(|t| is_new(t, played))
}

/// Neither the same video nor another upload of the same song.
fn is_new(t: &Track, played: &[Track]) -> bool {
    let (ours, all) = (song(&t.title), words(&t.title));
    played.iter().all(|p| p.id != t.id && !same_song(&ours, &words(&p.title)) && !same_song(&song(&p.title), &all))
}

/// Every word of one title's song is in the other title: "bury a friend" is "Billie Eilish - bury a friend (Live
/// 2019)", and "Queen - We Will Rock You" is "WE WILL ROCK YOU - QUEEN ROCK MONTREAL 1981".
// ponytail: title heuristic. It misses re-uploads with extra words on both sides and skips a different song
// whose words contain a played one's, both cheap with 24 candidates. Compare durations if either bites.
fn same_song(song: &HashSet<String>, title: &HashSet<String>) -> bool {
    !song.is_empty() && song.is_subset(title)
}

/// The song's words: the title after "Artist - ".
/// Dropping the artist matches covers and live takes ("David Gilmour - High Hopes" is "Pink Floyd - High Hopes").
fn song(title: &str) -> HashSet<String> {
    words(split(title).map_or(title, |(_, song)| song))
}

fn split(title: &str) -> Option<(&str, &str)> {
    [" - ", " – "].iter().find_map(|d| title.split_once(d))
}

/// Lowercase words outside brackets, without numbers or words every upload adds, in order.
fn words<C: FromIterator<String>>(text: &str) -> C {
    const NOISE: [&str; 17] = [
        "official", "video", "music", "audio", "lyrics", "lyric", "live", "hd", "4k", "remastered", "remaster",
        "full", "ft", "feat", "by", "version", "vertical",
    ];
    let mut depth = 0u32;
    let mut kept = String::new();
    for c in text.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => kept.extend(c.to_lowercase()),
            _ => {},
        }
    }
    kept.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()) && !NOISE.contains(w))
        .map(str::to_owned)
        .collect()
}

/// A track whose yt-dlp lookup already ran, so playing it only opens the stream.
pub struct Resolved {
    ytdl: YoutubeDl<'static>,
    out: YoutubeDlOutput,
}

#[async_trait]
impl Compose for Resolved {
    fn create(&mut self) -> Result<AudioStream<Box<dyn MediaSource>>, AudioStreamError> {
        Err(AudioStreamError::Unsupported)
    }

    async fn create_async(&mut self) -> Result<AudioStream<Box<dyn MediaSource>>, AudioStreamError> {
        self.ytdl.get_stream(&self.out).await
    }

    fn should_create_async(&self) -> bool {
        true
    }
}

/// Runs the yt-dlp lookup songbird would otherwise run when the track starts.
// ponytail: YouTube stream URLs expire after about 6 h, so a lookup made before a longer track would fail to play.
pub async fn lookup(track: &Track) -> Option<Resolved> {
    let mut ytdl = YoutubeDl::new(HTTP.clone(), track.url.clone());
    let out = ytdl.query(1).await.inspect_err(|e| tracing::warn!("yt-dlp {}: {e}", track.url)).ok()?;
    Some(Resolved { ytdl, out: out.into_iter().next()? })
}

/// Plays `resolved` when the lookup already ran, else looks the track up when it starts.
pub fn input(track: &Track, resolved: Option<Resolved>) -> Input {
    match resolved {
        Some(r) => Input::Lazy(Box::new(r)),
        None => YoutubeDl::new(HTTP.clone(), track.url.clone()).into(),
    }
}

async fn ytdlp(args: &[&str]) -> Option<Value> {
    let out = Command::new("yt-dlp")
        .args(["-J", "--no-warnings"])
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .inspect_err(|e| tracing::error!("yt-dlp: {e}"))
        .ok()?;
    if !out.status.success() {
        tracing::warn!("yt-dlp {args:?}: {}", String::from_utf8_lossy(&out.stderr).trim());
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn track(e: &Value) -> Option<Track> {
    let id = e["id"].as_str()?.to_owned();
    let url = match e["webpage_url"].as_str().or(e["url"].as_str()) {
        Some(u) => u.to_owned(),
        None => format!("https://www.youtube.com/watch?v={id}"),
    };
    let title = e["title"].as_str().unwrap_or("Unknown").to_owned();
    Some(Track { title, url, id })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, title: &str) -> Track {
        Track { title: title.into(), url: String::new(), id: id.into() }
    }

    #[test]
    fn another_upload_of_a_played_song_is_not_new() {
        // Pairs autoplay served back to back before this check existed.
        let same = [
            ("Modern Talking - Cheri Cheri Lady (Official Video)", "Modern Talking - Cheri Cheri Lady (Goldene Europa 1985)"),
            ("Billie Eilish - bury a friend", "bury a friend"),
            ("Queen – Bohemian Rhapsody (Official Video Remastered)", "Queen - Bohemian Rhapsody 1981 Live Video Full HD"),
            ("Scorpions - Wind Of Change (Official Music Video)", "Wind of Change (LYRICS) by Scorpions ♪"),
            ("Scorpions - Holiday", "Holiday (lyrics) by Scorpions ♪"),
            ("Pink Floyd - High Hopes (PULSE Restored & Re-Edited)", "David Gilmour - High Hopes (Live At Pompeii)"),
            ("Queen - We Will Rock You (Live Aid 1985)", "WE WILL ROCK YOU - QUEEN ROCK MONTREAL 1981"),
        ];
        for (played, next) in same {
            assert!(!is_new(&t("b", next), &[t("a", played)]), "{next:?} should repeat {played:?}");
        }
        assert!(!is_new(&t("a", "anything"), &[t("a", "Modern Talking - Brother Louie")]));
    }

    #[test]
    fn a_different_song_by_the_same_artist_is_new() {
        let played = [t("a", "Billie Eilish - bad guy"), t("b", "Scorpions - Wind Of Change")];
        for next in ["Billie Eilish - bury a friend", "Billie Eilish, Khalid - lovely", "Scorpions - Still Loving You", "Holiday"] {
            assert!(is_new(&t("c", next), &played), "{next:?}");
        }
    }

    #[tokio::test]
    #[ignore = "runs real yt-dlp against YouTube"]
    async fn resolves_a_search_and_finds_a_related_track() {
        let t = resolve("never gonna give you up").await.expect("search result");
        assert!(!t.id.is_empty() && t.url.starts_with("https://"), "{t:?}");
        let r = related(std::slice::from_ref(&t)).await.expect("related track");
        assert_ne!(r.id, t.id);
        println!("resolved {t:?}\nrelated  {r:?}");
    }
}
