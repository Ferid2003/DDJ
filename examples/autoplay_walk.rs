//! Walks autoplay chains with real yt-dlp, YouTube and Deezer, and checks what each mode promises.
//! Every mode and session runs at once; each chain is sequential because every pick depends on the ones before.
//! A session is the songs played before autoplay starts, oldest first.
//!
//!   cargo run --example autoplay_walk [artist|genre|random|all] [STEPS] [SONG]
//!
//! SONG keeps only the sessions with a song that contains it, such as "tarkan".
//!
//! A chain passes when it reaches STEPS picks (default 10), no pick repeats a video or a song of the chain,
//! and its mode's rule holds:
//! - artist: every pick's main artist is the last song's.
//! - genre: every pick's Deezer genre is the session's most common one.
//! - random: different main artists in at least `MIN_ARTISTS` of 10 picks.
//! - genre and random: at least `MIN_ENGLISH` of 10 picks are in English.
//!
//! A repeated song is a video already played, or a Deezer match with the same title as an earlier one's, when the
//! YouTube title names the matched song.
//! Exits 0 only if every chain passes.

use std::{collections::HashSet, fmt::Write};

use ddj::{
    player::Autoplay,
    source::{self, Track},
};

const SESSIONS: [&[&str]; 6] = [
    &["never gonna give you up"],
    &["daft punk one more time"],
    &["billie eilish bad guy"],
    &["queen bohemian rhapsody"],
    &["queen bohemian rhapsody", "coldplay yellow", "muse hysteria", "tarkan simarik"],
    &["tarkan simarik", "sezen aksu gulumse", "mabel matiz antidepresan"],
];
/// Picks of 10 that must be in English unless the mode is artist.
const MIN_ENGLISH: usize = 8;
/// Different artists random mode must reach in 10 picks. The plain YouTube Mix reached 2 to 7 from these
/// seeds (two runs, 2026-12-14), so 8 fails anything that only reorders the Mix.
const MIN_ARTISTS: usize = 8;

/// Deezer's song title without versions: "Get Lucky (Radio Edit - feat. Pharrell)" is "get lucky".
fn song_key(title: &str) -> String {
    title.split(['(', '[']).next().unwrap_or(title).split(" - ").next().unwrap_or("").trim().to_lowercase()
}

/// The song Deezer matched, when the YouTube title names it. Deezer returns its closest song for anything,
/// so a parody like "I'm Gonna Give You Up" would otherwise count as "Never Gonna Give You Up".
fn named_song(d: &source::Deezer, youtube_title: &str) -> Option<String> {
    let words = |s: &str| -> HashSet<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
    };
    let key = song_key(&d.title);
    words(&key).is_subset(&words(youtube_title)).then_some(key)
}

/// The upload's length against the Deezer record's, "CUT" when it is not the record.
fn length(t: &Track, d: Option<&source::Deezer>) -> String {
    match (t.secs, d) {
        (Some(s), Some(d)) => {
            let cut = if s.abs_diff(d.secs) > source::SAME_LENGTH { " CUT" } else { "" };
            format!("{s}s, record {}s{cut}", d.secs)
        },
        (s, _) => format!("{s:?}s"),
    }
}

async fn walk(mode: Autoplay, session: &[&str], steps: usize) -> (String, bool) {
    let mut out = format!("\n# {mode:?} after {session:?}\n");
    let mut played: Vec<Track> = vec![];
    let mut songs: HashSet<String> = HashSet::new();
    let mut genres: Vec<String> = vec![];
    for query in session {
        let Some(t) = source::resolve(query).await else { return (format!("{out}  search failed: {query}\n"), false) };
        let info = source::deezer(&t).await;
        songs.extend(info.as_ref().and_then(|d| named_song(d, &t.title)));
        let _ = writeln!(out, "  0 {} | {} | deezer {:?}", t.id, t.title, info.as_ref().map(|d| (&d.genre, &d.title)));
        genres.extend(info.map(|d| d.genre));
        played.push(t);
    }
    let genre = genres.iter().max_by_key(|g| genres.iter().filter(|o| o == g).count());
    let artist = source::main_artist(&played.last().expect("a session has a song").artist);

    let mut fails: Vec<String> = vec![];
    let (mut cuts, mut english) = (0, 0);
    for i in 1..=steps {
        let Some(t) = source::related(mode, &played).await else {
            fails.push(format!("ran dry after {} picks", i - 1));
            break;
        };
        let info = source::deezer(&t).await;
        let mut flags = vec![];
        if played.iter().any(|p| p.id == t.id) {
            flags.push("REPEATED VIDEO");
        }
        if info.as_ref().and_then(|d| named_song(d, &t.title)).is_some_and(|s| !songs.insert(s)) {
            flags.push("REPEATED SONG");
        }
        if mode == Autoplay::Artist && source::main_artist(&t.artist) != artist {
            flags.push("OTHER ARTIST");
        }
        if mode == Autoplay::Genre && (genre.is_none() || info.as_ref().map(|d| &d.genre) != genre) {
            flags.push("OTHER GENRE");
        }
        let fails_now = flags.len();
        if source::english(&t.artist, &t.title).await {
            english += 1;
        } else {
            flags.push("not English");
        }
        let genre = info.as_ref().map_or("?", |d| d.genre.as_str());
        let song = info.as_ref().map_or("?", |d| d.title.as_str());
        fails.extend(flags[..fails_now].iter().map(|f| format!("pick {i}: {f}")));
        // Not a failure: a Mix can hold a song whose record YouTube does not have.
        let length = length(&t, info.as_ref());
        cuts += usize::from(length.ends_with("CUT"));
        let flags = flags.join(" ");
        let (id, by, title) = (&t.id, &t.artist, &t.title);
        let _ = writeln!(out, "  {i} {id} | {by} | {title} | {length} | deezer {genre:?} {song:?} {flags}");
        played.push(t);
    }
    let picks = &played[session.len()..];
    let artists: HashSet<_> = picks.iter().map(|t| source::main_artist(&t.artist)).collect();
    if mode == Autoplay::Random && artists.len() * 10 < steps * MIN_ARTISTS {
        fails.push(format!("{} artists, want {MIN_ARTISTS} in 10", artists.len()));
    }
    if mode != Autoplay::Artist && english * 10 < steps * MIN_ENGLISH {
        fails.push(format!("{english} English, want {MIN_ENGLISH} in 10"));
    }
    let verdict = if fails.is_empty() { "PASS".into() } else { format!("FAIL: {}", fails.join("; ")) };
    let _ = writeln!(out, "  {} picks, {} artists, {english} English, {cuts} video cuts: {verdict}", picks.len(), artists.len());
    (out, fails.is_empty())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_target(false).init();
    let modes = match std::env::args().nth(1).as_deref() {
        Some("artist") => vec![Autoplay::Artist],
        Some("genre") => vec![Autoplay::Genre],
        Some("random") => vec![Autoplay::Random],
        Some("all") | None => vec![Autoplay::Artist, Autoplay::Genre, Autoplay::Random],
        Some(other) => {
            eprintln!("unknown mode {other:?}: artist, genre, random or all");
            std::process::exit(2);
        },
    };
    let steps: usize = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(10);
    let song = std::env::args().nth(3).unwrap_or_default();
    let sessions = SESSIONS.iter().filter(|session| session.iter().any(|q| q.contains(&song)));
    let start = std::time::Instant::now();
    let walks: Vec<_> = modes
        .iter()
        .flat_map(|&mode| sessions.clone().map(move |&session| (mode, session, tokio::spawn(walk(mode, session, steps)))))
        .collect();
    let mut summary = String::new();
    let mut all_pass = true;
    for (mode, session, w) in walks {
        let (out, pass) = w.await.expect("walk");
        print!("{out}");
        all_pass &= pass;
        let _ = writeln!(summary, "{:<6} {mode:?} {session:?}", if pass { "PASS" } else { "FAIL" });
    }
    println!("\n{summary}{} in {:.0}s", if all_pass { "all passed" } else { "FAILED" }, start.elapsed().as_secs_f64());
    std::process::exit(i32::from(!all_pass));
}
