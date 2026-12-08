use devdeck_core::media::{Monitor, NowPlaying, Track};
use std::{env, time::Duration};
use tokio::time::Instant;

const DEFAULT_TIMEOUT_SECS: u64 = 120;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let timeout_secs = env::args()
        .nth(1)
        .map(|value| value.parse::<u64>())
        .transpose()?
        .unwrap_or(DEFAULT_TIMEOUT_SECS);
    let monitor = Monitor::start();
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut last = None;
    let mut first_track: Option<Track> = None;

    loop {
        let current = monitor.current();
        if last.as_ref() != Some(&current) {
            println!("{current:?}");
            last = Some(current.clone());
        }
        if let NowPlaying::Ready { track: Some(track) } = current {
            match &first_track {
                None => {
                    eprintln!("Real-player check: track observed; waiting for a player update.");
                    first_track = Some(track);
                }
                Some(first) if first != &track => {
                    eprintln!("Real-player check passed: a subsequent track snapshot changed.");
                    return Ok(());
                }
                Some(_) => {}
            }
        }
        if Instant::now() >= deadline {
            let reason = if first_track.is_some() {
                "no subsequent track snapshot change was observed"
            } else {
                "no real player track was observed"
            };
            return Err(format!("Timed out after {timeout_secs}s: {reason}").into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
