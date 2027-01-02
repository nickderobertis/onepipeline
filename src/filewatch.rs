//! Being told that a file changed, so a wait on one ends when it does.
//!
//! A reply's command and its run's driver wait for each other through two files of the run's
//! channel. Each looks at a fixed interval, which is kept: a [`Watch`] only ends a wait
//! early. One is never relied on — a host with no watch left to give, or whose watches this
//! build does not use, and a partner whose write was missed, are all found by the next look.
//!
//! Linux's inotify is the one implementation. Elsewhere [`Watch::on`] answers none.

use std::path::Path;
use std::time::Duration;

/// Wait until `watch` is told of a change, and at most `at_most` — the whole of it where
/// there is no watch.
pub(crate) fn wait(watch: Option<&Watch>, at_most: Duration) {
    match watch {
        Some(watch) => watch.wait(at_most),
        None => std::thread::sleep(at_most),
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::Watch;
#[cfg(not(target_os = "linux"))]
pub(crate) use none::Watch;

#[cfg(not(target_os = "linux"))]
mod none {
    use super::{Duration, Path};

    /// No watch: this build uses none on this platform.
    pub(crate) enum Watch {}

    impl Watch {
        pub(crate) fn on(_dir: &Path, _names: &'static [&'static str]) -> Option<Self> {
            None
        }

        pub(crate) fn wait(&self, _at_most: Duration) {
            match *self {}
        }

        pub(crate) fn telling(self, _tell: impl Fn() -> bool + Send + 'static) -> Option<Told> {
            match self {}
        }
    }

    /// A watch's thread, of which there is none.
    pub(crate) enum Told {}
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Duration, Path};
    use std::io::Read as _;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, RawFd};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    /// What one wait ended on.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ended {
        Moved,
        Elapsed,
        Stopped,
    }

    /// A watch on some files of one directory.
    pub(crate) struct Watch {
        events: std::fs::File,
        names: &'static [&'static str],
    }

    impl Watch {
        /// Watch the files of `dir` that `names` names, whether or not each exists yet. None
        /// where the host gives no watch: the caller's own looks are then all it has.
        pub(crate) fn on(dir: &Path, names: &'static [&'static str]) -> Option<Self> {
            let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
            // SAFETY: `inotify_init1` takes flags alone, and answers a descriptor nothing
            // else holds, which the `File` then owns and closes.
            let events = unsafe {
                let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
                if fd < 0 {
                    return None;
                }
                std::fs::File::from_raw_fd(fd)
            };
            // SAFETY: the descriptor is the live one above, and `dir` is a NUL-terminated
            // path that outlives the call.
            let added = unsafe {
                libc::inotify_add_watch(
                    events.as_raw_fd(),
                    dir.as_ptr(),
                    libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO,
                )
            };
            (added >= 0).then_some(Self { events, names })
        }

        pub(crate) fn wait(&self, at_most: Duration) {
            let _ = self.ended(Some(at_most), None);
        }

        /// Call `tell` on a thread of its own at every change, until it answers `false` or
        /// what this answers is dropped.
        pub(crate) fn telling(self, tell: impl Fn() -> bool + Send + 'static) -> Option<Told> {
            let (held, stopped) = UnixStream::pair().ok()?;
            std::thread::Builder::new()
                .name("file-watch".to_owned())
                .spawn(move || {
                    while self.ended(None, Some(stopped.as_raw_fd())) == Ended::Moved && tell() {}
                })
                .ok()?;
            Some(Told { _held: held })
        }

        fn ended(&self, at_most: Option<Duration>, stop: Option<RawFd>) -> Ended {
            let deadline = at_most.map(|at_most| Instant::now() + at_most);
            loop {
                let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
                // Rounded up, so a wait never spins through its last part of a millisecond.
                let millis = left.map_or(-1, |left| {
                    i32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
                });
                let asked = |fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let mut waited = [asked(self.events.as_raw_fd()), asked(stop.unwrap_or(-1))];
                // SAFETY: `waited` is two live, writable `pollfd`s, and a negative
                // descriptor among them is one `poll` passes over.
                let ready = unsafe { libc::poll(waited.as_mut_ptr(), 2, millis) };
                if waited[1].revents != 0 {
                    return Ended::Stopped;
                }
                if waited[0].revents != 0 && self.named() {
                    return Ended::Moved;
                }
                // An interrupted wait is waited again; one that cannot be made at all waits
                // out its time, as with no watch.
                let refused = ready < 0
                    && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted;
                match left {
                    Some(left) if refused => {
                        std::thread::sleep(left);
                        return Ended::Elapsed;
                    }
                    None if refused => return Ended::Stopped,
                    Some(left) if left.is_zero() => return Ended::Elapsed,
                    _ => {}
                }
            }
        }

        /// Read what is queued, and say whether any of it is about a file this watches — or
        /// may be, where the kernel dropped some.
        fn named(&self) -> bool {
            const HEADER: usize = std::mem::size_of::<libc::inotify_event>();
            let mut buffer = [0_u8; 4096];
            let mut found = false;
            while let Ok(read) = (&self.events).read(&mut buffer) {
                let mut at = 0;
                while at + HEADER <= read {
                    let word = |from: usize| {
                        let mut bytes = [0_u8; 4];
                        bytes.copy_from_slice(&buffer[at + from..at + from + 4]);
                        u32::from_ne_bytes(bytes)
                    };
                    let (mask, length) = (word(4), word(12) as usize);
                    let end = (at + HEADER + length).min(read);
                    let name = buffer[at + HEADER..end]
                        .split(|byte| *byte == 0)
                        .next()
                        .unwrap_or_default();
                    found |= mask & libc::IN_Q_OVERFLOW != 0
                        || self.names.iter().any(|named| named.as_bytes() == name);
                    at = end;
                }
                if read == 0 {
                    break;
                }
            }
            found
        }
    }

    /// A watch's thread, which ends once this is dropped.
    pub(crate) struct Told {
        _held: UnixStream,
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A wait ends at a change of a file it names, made before it or during it, and at
        /// no other file's; the thread of one ends with what holds it.
        #[test]
        fn a_wait_ends_at_a_named_files_change_alone() {
            let dir =
                std::env::temp_dir().join(format!("onepipeline-filewatch-{}", crate::sys::pid()));
            std::fs::create_dir_all(&dir).expect("a directory");
            let watch = Watch::on(&dir, &["named"]).expect("a watch");
            let waited = |watch: &Watch, at_most| watch.ended(Some(at_most), None);
            let (short, long) = (Duration::from_millis(50), Duration::from_secs(30));

            std::fs::write(dir.join("other"), "1").expect("written");
            assert_eq!(waited(&watch, short), Ended::Elapsed);
            std::fs::write(dir.join("named"), "1").expect("written");
            assert_eq!(waited(&watch, long), Ended::Moved);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(short);
                    std::fs::write(dir.join("named"), "2").expect("written");
                });
                assert_eq!(waited(&watch, long), Ended::Moved);
            });

            let (tell, told) = std::sync::mpsc::channel();
            let held = Watch::on(&dir, &["named"])
                .and_then(|watch| watch.telling(move || tell.send(()).is_ok()))
                .expect("a thread");
            std::fs::write(dir.join("named"), "3").expect("written");
            told.recv_timeout(long).expect("told of the change");
            drop(held);
            // The thread drops its sender as it ends.
            while told.recv_timeout(long).is_ok() {}
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
