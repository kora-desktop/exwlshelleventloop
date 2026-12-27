//! Writing what a drag of ours carries to the program that takes it.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::OwnedFd;

/// What a new pipe takes at once, whoever reads it.
const AT_ONCE: usize = 4096;

/// Writes `data` to the pipe `to`. Its reader takes it at its own pace, or never, so more than the
/// pipe surely holds is written on a thread of its own, which ends when the reader does.
pub(crate) fn give(to: OwnedFd, data: &[u8]) -> io::Result<()> {
    let mut to = File::from(to);
    if data.len() <= AT_ONCE {
        return to.write_all(data);
    }
    let data = data.to_vec();
    let thread = std::thread::Builder::new().name("dnd-write".into());
    thread.spawn(move || {
        if let Err(e) = to.write_all(&data) {
            log::debug!("the data of a drag was not read to its end: {e}");
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn the_app_goes_on_while_nobody_reads_its_drag() {
        for size in [0, AT_ONCE, 1 << 20] {
            let (mut read, write) = io::pipe().unwrap();
            let (goes_on, went_on) = channel();
            let data = vec![7; size];
            let sent = data.clone();
            std::thread::spawn(move || goes_on.send(give(write.into(), &sent)));
            let given = went_on.recv_timeout(Duration::from_secs(20));
            given.expect("it waits for its reader").unwrap();
            let mut got = Vec::new();
            read.read_to_end(&mut got).unwrap();
            assert!(got == data, "{} of {size} bytes came", got.len());
        }
    }
}
