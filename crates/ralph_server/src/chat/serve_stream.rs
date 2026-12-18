use ralph_core::serve_access::{auth_line, ConnectTarget};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const DIAL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum ServeStream {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl From<UnixStream> for ServeStream {
    fn from(stream: UnixStream) -> Self {
        Self::Unix(stream)
    }
}

impl From<TcpStream> for ServeStream {
    fn from(stream: TcpStream) -> Self {
        Self::Tcp(stream)
    }
}

macro_rules! both {
    ($self:expr, $s:ident => $body:expr) => {
        match $self {
            ServeStream::Unix($s) => $body,
            ServeStream::Tcp($s) => $body,
        }
    };
}

impl ServeStream {
    pub fn dial(target: &ConnectTarget) -> io::Result<Self> {
        let (host, port, token) = match target {
            ConnectTarget::Socket(path) => return UnixStream::connect(path).map(Self::Unix),
            ConnectTarget::Remote { host, port, token } => (host, *port, token),
        };
        let addr = (host.to_string(), port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::from(io::ErrorKind::HostUnreachable))?;
        let mut stream = TcpStream::connect_timeout(&addr, DIAL_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.write_all(auth_line(token).as_bytes())?;
        Ok(Self::Tcp(stream))
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        match self {
            Self::Unix(s) => s.try_clone().map(Self::Unix),
            Self::Tcp(s) => s.try_clone().map(Self::Tcp),
        }
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        both!(self, s => s.set_read_timeout(timeout))
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        both!(self, s => s.set_write_timeout(timeout))
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        both!(self, s => s.set_nonblocking(nonblocking))
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        both!(self, s => s.shutdown(how))
    }
}

impl Read for ServeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        both!(self, s => s.read(buf))
    }
}

impl Write for ServeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        both!(self, s => s.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        both!(self, s => s.flush())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_clone_writes_what_the_peer_reads_as_one_line() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let stream = ServeStream::from(ours);
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream.try_clone().unwrap().write_all(b"hello\n").unwrap();
        let mut line = String::new();
        let mut peer = BufReader::new(theirs);
        peer.read_line(&mut line).unwrap();
        assert_eq!(line, "hello\n");
        stream.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 1];
        let mut reader = stream.try_clone().unwrap();
        assert_eq!(
            reader.read(&mut buf).map_err(|e| e.kind()),
            Err(io::ErrorKind::WouldBlock)
        );
        stream.shutdown(Shutdown::Write).unwrap();
    }
}
