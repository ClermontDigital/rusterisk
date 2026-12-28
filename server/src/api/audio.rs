//! Sends a recording, in small parts, so that many listeners do not fill the memory.

use std::io;

use axum::{
    body::{Body, Bytes},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{
            ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, IF_RANGE,
            RANGE,
        },
    },
    response::{IntoResponse, Response},
};
use http_body_util::channel::Channel;
use tracing::warn;

use super::{error::ApiError, limit::Counted};
use crate::voicemail::Recording;

const PART: u64 = 64 * 1024;

/// Nobody keeps a copy of what somebody said: no browser, and nothing between it and us.
fn keep_no_copy(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

/// The whole of it or, for a player that jumps to a place in it, what is asked for. `held` is what
/// the sending takes up, and is given back when the last part has gone or nobody listens any more.
pub fn play(recording: Recording, headers: &HeaderMap, held: Option<Counted<u32>>) -> Response {
    let len = recording.len();
    // We give no name to a version, so nobody can ask for a range of the same version.
    let range = headers
        .get(RANGE)
        .filter(|_| !headers.contains_key(IF_RANGE));
    let range = range.and_then(|range| range.to_str().ok());
    let (status, from, to) = match range.map_or(Asked::Everything, |range| asked(range, len)) {
        Asked::Everything => (StatusCode::OK, 0, len),
        Asked::Part(from, to) => (StatusCode::PARTIAL_CONTENT, from, to),
        Asked::Nothing => {
            let mut response = ApiError::NO_SUCH_PART.into_response();
            let all = HeaderValue::try_from(format!("bytes */{len}"));
            if let Ok(all) = all {
                response.headers_mut().insert(CONTENT_RANGE, all);
            }
            keep_no_copy(&mut response);
            return response;
        }
    };
    let mut response = (status, stream(recording, from, to, held)).into_response();
    keep_no_copy(&mut response);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(to - from));
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(part) = HeaderValue::try_from(format!("bytes {from}-{}/{len}", to - 1))
    {
        headers.insert(CONTENT_RANGE, part);
    }
    response
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Everything,
    /// From the first number to just before the second.
    Part(u64, u64),
    /// It starts after the end.
    Nothing,
}

/// One range. A server may ignore others, and those that make no sense.
fn asked(range: &str, len: u64) -> Asked {
    let Some((first, last)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
        return Asked::Everything;
    };
    let number = |text: &str| {
        let is_number = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        // One that is too large for us is larger than any recording.
        is_number.then(|| text.parse().unwrap_or(u64::MAX))
    };
    let (from, to) = match (number(first), number(last)) {
        (Some(from), Some(last)) if from > last => return Asked::Everything,
        (Some(from), Some(last)) => (from, last.saturating_add(1)),
        (Some(from), None) if last.is_empty() => (from, len),
        // The last so many bytes.
        (None, Some(0)) if first.is_empty() => return Asked::Nothing,
        (None, Some(count)) if first.is_empty() => (len.saturating_sub(count), len),
        _ => return Asked::Everything,
    };
    if from >= len {
        Asked::Nothing
    } else {
        Asked::Part(from, to.min(len))
    }
}

fn stream(recording: Recording, from: u64, to: u64, held: Option<Counted<u32>>) -> Body {
    let (mut sender, body) = Channel::<Bytes, io::Error>::new(1);
    tokio::spawn(async move {
        // Until this ends, whichever way.
        let _held = held;
        let mut at = from;
        while at < to {
            let part = PART.min(to - at);
            // It fits, because a part is small.
            let read = recording.read(at, usize::try_from(part).unwrap_or(0));
            let bytes = match read.await {
                Ok(bytes) => bytes,
                Err(error) => {
                    warn!(%error, "a recording was cut short");
                    // So that this is not taken for the end.
                    sender.abort(io::Error::other(error));
                    return;
                }
            };
            if sender.send_data(bytes.into()).await.is_err() {
                // Nobody listens any more.
                return;
            }
            at += part;
        }
    });
    Body::new(body)
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;

    use super::*;
    use crate::voicemail::office::{Office, Sample, ago, number, recording};

    #[test]
    fn ranges() {
        for (range, expected) in [
            ("bytes=0-", Asked::Part(0, 1000)),
            ("bytes=0-0", Asked::Part(0, 1)),
            ("bytes=200-299", Asked::Part(200, 300)),
            ("bytes=200-5000", Asked::Part(200, 1000)),
            ("bytes=999-", Asked::Part(999, 1000)),
            ("bytes=-100", Asked::Part(900, 1000)),
            ("bytes=-5000", Asked::Part(0, 1000)),
            ("bytes=0-99999999999999999999999", Asked::Part(0, 1000)),
            ("bytes=1000-", Asked::Nothing),
            ("bytes=1000-1001", Asked::Nothing),
            ("bytes=99999999999999999999999-", Asked::Nothing),
            ("bytes=-0", Asked::Nothing),
            ("bytes=300-200", Asked::Everything),
            ("bytes=0-1,5-6", Asked::Everything),
            ("bytes=-", Asked::Everything),
            ("bytes=a-b", Asked::Everything),
            ("bytes=+1-5", Asked::Everything),
            ("bytes=1", Asked::Everything),
            ("seconds=0-1", Asked::Everything),
            ("", Asked::Everything),
        ] {
            assert_eq!(asked(range, 1000), expected, "{range}");
        }
        assert_eq!(asked("bytes=0-", 0), Asked::Nothing);
    }

    #[tokio::test]
    async fn a_player_gets_what_it_asks_for() {
        let office = Office::new().await;
        let (extension, _) = office.add("101").await;
        let sample = Sample::new(ago(60), 1);
        office.leave(extension, &sample);
        let whole = recording(sample.seconds);
        let place = crate::db::MessagePlace {
            number: number("101"),
            extension,
            message: sample.id,
        };
        for (range, status, content_range, expected) in [
            (None, 200, None, &whole[..]),
            (
                Some("bytes=0-"),
                206,
                Some("bytes 0-32043/32044"),
                &whole[..],
            ),
            (
                Some("bytes=20000-"),
                206,
                Some("bytes 20000-32043/32044"),
                &whole[20_000..],
            ),
            (
                Some("bytes=10-99"),
                206,
                Some("bytes 10-99/32044"),
                &whole[10..100],
            ),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(range) = range {
                headers.insert(RANGE, HeaderValue::from_static(range));
            }
            let recording = office.voicemail.open(&place).await.unwrap();
            let response = play(recording, &headers, None);
            assert_eq!(response.status(), status);
            let header = |name| {
                let value = response.headers().get(name);
                value.map(|value| value.to_str().unwrap().to_owned())
            };
            assert_eq!(header(CONTENT_TYPE).as_deref(), Some("audio/wav"));
            assert_eq!(header(CACHE_CONTROL).as_deref(), Some("no-store"));
            assert_eq!(header(ACCEPT_RANGES).as_deref(), Some("bytes"));
            assert_eq!(header(CONTENT_LENGTH), Some(expected.len().to_string()));
            assert_eq!(header(CONTENT_RANGE).as_deref(), content_range);
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert!(body == expected, "{range:?}");
        }

        // A part of one version only. We name no version, so that is all of it.
        let mut headers = HeaderMap::new();
        headers.insert(RANGE, HeaderValue::from_static("bytes=10-99"));
        headers.insert(IF_RANGE, HeaderValue::from_static("\"a version\""));
        let recording = office.voicemail.open(&place).await.unwrap();
        let response = play(recording, &headers, None);
        assert_eq!(response.status(), 200);
        assert!(!response.headers().contains_key(CONTENT_RANGE));
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(body == whole[..]);

        let mut headers = HeaderMap::new();
        headers.insert(RANGE, HeaderValue::from_static("bytes=32044-"));
        let recording = office.voicemail.open(&place).await.unwrap();
        let response = play(recording, &headers, None);
        assert_eq!(response.status(), 416);
        assert_eq!(response.headers()[CONTENT_RANGE], "bytes */32044");
        assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
        assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn a_recording_that_is_cut_short_does_not_end_like_a_whole_one() {
        let office = Office::new().await;
        let (extension, _) = office.add("101").await;
        let sample = Sample::new(ago(60), 1);
        office.leave(extension, &sample);
        let place = crate::db::MessagePlace {
            number: number("101"),
            extension,
            message: sample.id,
        };
        let recording = office.voicemail.open(&place).await.unwrap();
        // Most of it goes while somebody is about to listen.
        let file = office.folder(extension).join(format!("{}.wav", sample.id));
        let file = std::fs::OpenOptions::new().write(true).open(file).unwrap();
        file.set_len(100).unwrap();

        let response = play(recording, &HeaderMap::new(), None);
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()[CONTENT_LENGTH], "32044");
        let body = to_bytes(response.into_body(), usize::MAX).await;
        assert!(body.is_err(), "{body:?}");
    }
}
