//! Reading what a drag offers while it is still hovering, as GTK and Qt do.
//!
//! A destination may call `wl_data_offer.receive` at any time between the
//! offer's `enter` and its end, not only on drop, so an app can show what it
//! would take (a file's icon, say) before the user lets go. Each read goes
//! through a non-blocking socket the event loop watches, so a source that is
//! slow or never writes holds up nothing; a read is answered once per offer
//! and MIME type, and the offer's end drops every read still open.

use std::collections::HashMap;
use std::io::{ErrorKind, Read};

/// The most a hover read keeps. A preview needs a path list or a short text,
/// not a whole image; past this the read is given up rather than held.
pub(crate) const HOVER_READ_LIMIT: usize = 4 * 1024 * 1024;

/// Where one MIME type's data stands for the offer under the pointer.
#[derive(Debug)]
pub(crate) enum ReadState {
    /// Asked for; the socket waits for the next event-loop pass to be watched.
    Queued,
    /// Being read; the token removes the watch when the offer ends first.
    Reading(calloop::RegistrationToken),
    /// Read to the end: asked again, it is answered from here.
    Done(Vec<u8>),
    /// The source failed or sent too much: not asked of it again.
    Failed,
}

/// What a request for `mime` gets, given the reads the offer has so far.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer<'a> {
    /// The offer does not have it, or the read failed before.
    Nothing,
    /// Already read: hand it over again.
    Cached(&'a [u8]),
    /// A read is under way; its result answers this request too.
    Pending,
    /// Start a read.
    Start,
}

/// The reads of the offer currently hovering a surface, by MIME type.
#[derive(Debug, Default)]
pub(crate) struct OfferReads {
    by_mime: HashMap<String, ReadState>,
}

impl OfferReads {
    /// What a request for `mime` gets when the offer advertises `offered`.
    pub(crate) fn answer(&self, offered: &[String], mime: &str) -> Answer<'_> {
        if !offered.iter().any(|m| m == mime) {
            return Answer::Nothing;
        }
        match self.by_mime.get(mime) {
            None => Answer::Start,
            Some(ReadState::Queued | ReadState::Reading(_)) => Answer::Pending,
            Some(ReadState::Done(data)) => Answer::Cached(data),
            Some(ReadState::Failed) => Answer::Nothing,
        }
    }

    pub(crate) fn queued(&mut self, mime: &str) {
        self.by_mime.insert(mime.to_owned(), ReadState::Queued);
    }

    /// The watch for `mime` started; `false` when nothing waits for it any
    /// more and the watch should go.
    pub(crate) fn watching(&mut self, mime: &str, token: calloop::RegistrationToken) -> bool {
        match self.by_mime.get_mut(mime) {
            Some(read @ ReadState::Queued) => {
                *read = ReadState::Reading(token);
                true
            }
            _ => false,
        }
    }

    /// The read of `mime` ended with `result`. Returns the data to hand over.
    pub(crate) fn finished(&mut self, mime: &str, result: Option<Vec<u8>>) -> Option<&[u8]> {
        let read = self
            .by_mime
            .entry(mime.to_owned())
            .or_insert(ReadState::Failed);
        *read = match result {
            Some(data) => ReadState::Done(data),
            None => ReadState::Failed,
        };
        match read {
            ReadState::Done(data) => Some(data),
            _ => None,
        }
    }

    /// The data read for `mime`, if its read finished.
    pub(crate) fn data(&self, mime: &str) -> Option<&[u8]> {
        match self.by_mime.get(mime) {
            Some(ReadState::Done(data)) => Some(data),
            _ => None,
        }
    }

    /// The watches still open, to be removed as the offer ends.
    pub(crate) fn tokens(&self) -> impl Iterator<Item = calloop::RegistrationToken> + '_ {
        self.by_mime.values().filter_map(|read| match read {
            ReadState::Reading(token) => Some(*token),
            _ => None,
        })
    }
}

/// How far one pass of [`pump`] got.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pump {
    /// Nothing more to read now; the source has not closed its end.
    More,
    /// The source closed its end: `buf` holds everything it sent.
    Done,
    /// A read error, or more than `limit` bytes.
    Failed,
}

/// Read what `reader` has now into `buf` without blocking.
pub(crate) fn pump(mut reader: impl Read, buf: &mut Vec<u8>, limit: usize) -> Pump {
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return Pump::Done,
            Ok(n) => {
                if buf.len() + n > limit {
                    return Pump::Failed;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Pump::More,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Pump::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    fn offered() -> Vec<String> {
        vec!["text/uri-list".into(), "text/plain".into()]
    }

    fn token() -> calloop::RegistrationToken {
        // A real token, from a loop that only exists to hand one out.
        let event_loop: calloop::EventLoop<()> = calloop::EventLoop::try_new().unwrap();
        let (_ping, source) = calloop::ping::make_ping().unwrap();
        event_loop
            .handle()
            .insert_source(source, |_, _, _| {})
            .unwrap()
    }

    #[test]
    fn a_type_the_offer_lacks_is_never_read() {
        let reads = OfferReads::default();
        assert_eq!(reads.answer(&offered(), "image/png"), Answer::Nothing);
    }

    #[test]
    fn a_second_request_while_reading_waits_for_the_first() {
        let mut reads = OfferReads::default();
        assert_eq!(reads.answer(&offered(), "text/uri-list"), Answer::Start);
        reads.queued("text/uri-list");
        assert_eq!(reads.answer(&offered(), "text/uri-list"), Answer::Pending);
        assert!(reads.watching("text/uri-list", token()));
        assert_eq!(reads.answer(&offered(), "text/uri-list"), Answer::Pending);
        assert_eq!(reads.tokens().count(), 1);
    }

    #[test]
    fn a_finished_read_answers_later_requests_from_the_cache() {
        let mut reads = OfferReads::default();
        reads.queued("text/uri-list");
        assert!(reads.watching("text/uri-list", token()));
        let data = b"file:///home/a/Music\r\n".to_vec();
        assert_eq!(
            reads.finished("text/uri-list", Some(data.clone())),
            Some(&data[..])
        );
        assert_eq!(
            reads.answer(&offered(), "text/uri-list"),
            Answer::Cached(&data)
        );
        assert_eq!(reads.data("text/uri-list"), Some(&data[..]));
        assert_eq!(reads.tokens().count(), 0, "a finished read holds no watch");
    }

    #[test]
    fn a_failed_read_is_not_asked_again() {
        let mut reads = OfferReads::default();
        reads.queued("text/plain");
        assert_eq!(reads.finished("text/plain", None), None);
        assert_eq!(reads.answer(&offered(), "text/plain"), Answer::Nothing);
    }

    #[test]
    fn a_watch_nobody_waits_for_is_refused() {
        let mut reads = OfferReads::default();
        assert!(!reads.watching("text/uri-list", token()));
    }

    #[test]
    fn pump_never_blocks_on_a_source_that_has_not_written() {
        let (reader, _writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut buf = Vec::new();
        assert_eq!(pump(&reader, &mut buf, HOVER_READ_LIMIT), Pump::More);
        assert!(buf.is_empty());
    }

    #[test]
    fn pump_gathers_writes_until_the_source_closes() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut buf = Vec::new();
        writer.write_all(b"file:///a\r\n").unwrap();
        assert_eq!(pump(&reader, &mut buf, HOVER_READ_LIMIT), Pump::More);
        writer.write_all(b"file:///b\r\n").unwrap();
        drop(writer);
        assert_eq!(pump(&reader, &mut buf, HOVER_READ_LIMIT), Pump::Done);
        assert_eq!(buf, b"file:///a\r\nfile:///b\r\n");
    }

    #[test]
    fn pump_gives_up_past_the_limit() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        writer.write_all(&[b'x'; 64]).unwrap();
        let mut buf = Vec::new();
        assert_eq!(pump(&reader, &mut buf, 32), Pump::Failed);
    }

    #[test]
    fn pump_reads_more_than_one_chunk() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let sent = vec![7u8; 40 * 1024];
        let feeder = std::thread::spawn(move || {
            writer.write_all(&sent).unwrap();
        });
        let mut buf = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match pump(&reader, &mut buf, HOVER_READ_LIMIT) {
                Pump::Done => break,
                Pump::More if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                other => panic!("{other:?} after {} bytes", buf.len()),
            }
        }
        feeder.join().unwrap();
        assert_eq!(buf.len(), 40 * 1024);
    }
}
