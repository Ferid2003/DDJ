use std::sync::LazyLock;

use serde_json::Value;
use songbird::input::{Input, YoutubeDl};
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

/// The next track of the video's YouTube Mix, for autoplay.
pub async fn related(id: &str) -> Option<Track> {
    let mix = format!("https://www.youtube.com/watch?v={id}&list=RD{id}");
    let j = ytdlp(&["--flat-playlist", "--playlist-items", "2-6", &mix]).await?;
    j["entries"].as_array()?.iter().filter_map(track).find(|t| t.id != id)
}

pub fn input(track: &Track) -> Input {
    YoutubeDl::new(HTTP.clone(), track.url.clone()).into()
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

    #[tokio::test]
    #[ignore = "runs real yt-dlp against YouTube"]
    async fn resolves_a_search_and_finds_a_related_track() {
        let t = resolve("never gonna give you up").await.expect("search result");
        assert!(!t.id.is_empty() && t.url.starts_with("https://"), "{t:?}");
        let r = related(&t.id).await.expect("related track");
        assert_ne!(r.id, t.id);
        println!("resolved {t:?}\nrelated  {r:?}");
    }
}
