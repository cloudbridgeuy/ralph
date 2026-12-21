use std::io::{BufRead, BufReader, ErrorKind};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::time::Duration;

const READ_LIMIT: Duration = Duration::from_secs(15);

pub(crate) fn pair() -> std::io::Result<(UnixStream, UnixStream)> {
    let (client, server) = UnixStream::pair()?;
    server.set_read_timeout(Some(READ_LIMIT))?;
    Ok((client, server))
}

pub(crate) fn next_line(reader: &mut BufReader<UnixStream>, line: &mut String) -> bool {
    line.clear();
    match reader.read_line(line) {
        Ok(read) => read > 0,
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            panic!(
                "stub server saw neither a request nor the client's hang-up before its read limit"
            )
        }
        Err(_) => false,
    }
}

pub(crate) fn hang_up(client: UnixStream) {
    if let Err(error) = client.shutdown(Shutdown::Both) {
        assert_eq!(error.kind(), ErrorKind::NotConnected, "{error}");
    }
}

mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "stub server saw neither a request nor the client's hang-up")]
    fn a_stub_that_never_sees_the_hang_up_fails() {
        let (_client, server) = pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        next_line(&mut BufReader::new(server), &mut String::new());
    }
}
