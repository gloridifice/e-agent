use portable_pty::MasterPty;
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::BorrowedFd, unix::net::UnixStream},
    sync::Arc,
};

// Linux can leave a full master write asleep even after the slave processes exit.
// Poll both directions because O_NONBLOCK is shared by all copies of the master.
pub(super) fn streams(master: &dyn MasterPty) -> io::Result<(Stream, Stream, UnixStream)> {
    let raw = master
        .as_raw_fd()
        .ok_or_else(|| io::Error::other("Missing PTY master fd"))?;
    // SAFETY: the borrowed master owns this descriptor for the duration of the duplication.
    let file = File::from(unsafe { BorrowedFd::borrow_raw(raw) }.try_clone_to_owned()?);
    fcntl_setfl(&file, fcntl_getfl(&file)? | OFlags::NONBLOCK)?;
    let (closed, wake) = UnixStream::pair()?;
    let stream = Stream(Arc::new((file, closed)));
    Ok((stream.clone(), stream, wake))
}

#[derive(Clone)]
pub(super) struct Stream(Arc<(File, UnixStream)>);

impl Stream {
    fn transfer(
        &self,
        event: PollFlags,
        mut op: impl FnMut(&File) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let (file, closed) = &*self.0;
        loop {
            match op(file) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            let mut fds = [PollFd::new(file, event), PollFd::new(closed, PollFlags::IN)];
            poll(&mut fds, None)?;
            if !fds[1].revents().is_empty() || !fds[0].revents().contains(event) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.transfer(PollFlags::IN, |mut file| file.read(buf))
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.transfer(PollFlags::OUT, |mut file| file.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.0.0).flush()
    }
}
