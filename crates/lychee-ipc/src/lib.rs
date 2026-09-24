//! Local newline-delimited JSON commands for a running viewer.

use std::path::PathBuf;

/// A command sent to the viewer over its local socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Next,
    Prev,
    /// Jump to an image by its 1-based index.
    Goto(usize),
    Close,
    Reload,
}

/// Listen for commands at `path` while this subscription is active.
///
/// The socket is created when iced starts the subscription, not when this
/// function is called. An existing path is never removed or replaced. On
/// non-Unix targets, local Unix sockets are unavailable, so this subscription
/// produces no messages.
pub fn subscription(path: PathBuf) -> iced::Subscription<Command> {
    #[cfg(unix)]
    {
        iced::Subscription::run_with(path, |path| listener_stream(path))
    }

    #[cfg(not(unix))]
    {
        let _ = path;
        iced::Subscription::none()
    }
}

#[cfg(unix)]
mod unix {
    use super::Command;
    use async_io::Async;
    use iced::futures::{
        SinkExt, Stream, StreamExt,
        future::{Either, select},
        stream::{BoxStream, SelectAll},
    };
    use serde::Deserialize;
    use std::{
        fs, io,
        os::unix::{
            fs::FileTypeExt,
            fs::MetadataExt,
            net::{UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
    };

    const MAX_LINE: usize = 4096;

    #[derive(Deserialize)]
    #[serde(tag = "command", rename_all = "lowercase", deny_unknown_fields)]
    enum WireCommand {
        Next,
        Prev,
        Goto { index: usize },
        Close,
        Reload,
    }

    impl WireCommand {
        fn into_command(self) -> Option<Command> {
            match self {
                Self::Next => Some(Command::Next),
                Self::Prev => Some(Command::Prev),
                Self::Goto { index: 0 } => None,
                Self::Goto { index } => Some(Command::Goto(index)),
                Self::Close => Some(Command::Close),
                Self::Reload => Some(Command::Reload),
            }
        }
    }

    // A pathname socket survives closing its listener. Track the inode created
    // by our successful bind so cleanup does not unlink a replacement.
    struct OwnedSocket {
        listener: Async<UnixListener>,
        _path: SocketPath,
    }

    impl OwnedSocket {
        fn bind(path: PathBuf) -> io::Result<Self> {
            // UnixListener::bind refuses existing paths, including stale sockets.
            // In particular, never unlink first: the existing socket may belong
            // to another viewer (or be an unrelated file).
            let listener = UnixListener::bind(&path)?;
            let metadata = fs::symlink_metadata(&path)?;
            let owned = SocketPath {
                path,
                device: metadata.dev(),
                inode: metadata.ino(),
            };
            let listener = Async::new(listener)?;
            Ok(Self {
                listener,
                _path: owned,
            })
        }
    }

    // Keep cleanup armed even if registration with the async reactor fails.
    struct SocketPath {
        path: PathBuf,
        device: u64,
        inode: u64,
    }

    impl Drop for SocketPath {
        fn drop(&mut self) {
            if let Ok(metadata) = fs::symlink_metadata(&self.path)
                && metadata.file_type().is_socket()
                && metadata.dev() == self.device
                && metadata.ino() == self.inode
            {
                let _ = fs::remove_file(&self.path);
            }
        }
    }

    struct Client {
        stream: Async<UnixStream>,
        chunk: [u8; MAX_LINE],
        start: usize,
        end: usize,
        line: Vec<u8>,
        discarding: bool,
    }

    impl Client {
        fn new(stream: Async<UnixStream>) -> Self {
            Self {
                stream,
                chunk: [0; MAX_LINE],
                start: 0,
                end: 0,
                line: Vec::new(),
                discarding: false,
            }
        }

        async fn next_command(&mut self) -> Option<Command> {
            use iced::futures::AsyncReadExt;

            loop {
                if self.start == self.end {
                    self.end = self.stream.read(&mut self.chunk).await.ok()?;
                    if self.end == 0 {
                        return None;
                    }
                    self.start = 0;
                }

                let remaining = &self.chunk[self.start..self.end];
                let newline = remaining.iter().position(|byte| *byte == b'\n');
                let segment = &remaining[..newline.unwrap_or(remaining.len())];
                self.start += segment.len() + usize::from(newline.is_some());

                if !self.discarding {
                    if self.line.len() + segment.len() > MAX_LINE {
                        self.line.clear();
                        self.discarding = true;
                    } else {
                        self.line.extend_from_slice(segment);
                    }
                }

                if newline.is_some() {
                    if self.discarding {
                        self.discarding = false;
                    } else {
                        let command = serde_json::from_slice::<WireCommand>(&self.line)
                            .ok()
                            .and_then(WireCommand::into_command);
                        self.line.clear();
                        if command.is_some() {
                            return command;
                        }
                    }
                    self.line.clear();
                }
            }
        }
    }

    fn client_commands(stream: Async<UnixStream>) -> BoxStream<'static, Command> {
        iced::futures::stream::unfold(Client::new(stream), |mut client| async move {
            let command = client.next_command().await?;
            Some((command, client))
        })
        .boxed()
    }

    pub(super) fn listener_stream(path: &Path) -> impl Stream<Item = Command> + use<> {
        let path = path.to_path_buf();
        iced::stream::channel(100, async move |mut output| {
            let socket = match OwnedSocket::bind(path) {
                Ok(socket) => socket,
                Err(error) => {
                    eprintln!("lychee: cannot listen for commands: {error}");
                    return;
                }
            };
            let mut clients: SelectAll<BoxStream<'static, Command>> = SelectAll::new();

            loop {
                if clients.is_empty() {
                    match socket.listener.accept().await {
                        Ok((stream, _)) => clients.push(client_commands(stream)),
                        Err(error) => {
                            eprintln!("lychee: socket accept failed: {error}");
                            break;
                        }
                    }
                    continue;
                }

                let incoming = socket.listener.accept();
                let next = clients.next();
                iced::futures::pin_mut!(incoming, next);
                match select(incoming, next).await {
                    Either::Left((Ok((stream, _)), _)) => clients.push(client_commands(stream)),
                    Either::Left((Err(error), _)) => {
                        eprintln!("lychee: socket accept failed: {error}");
                        break;
                    }
                    Either::Right((Some(command), _)) => {
                        if output.send(command).await.is_err() {
                            break;
                        }
                    }
                    Either::Right((None, _)) => {}
                }
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use iced::futures::future::Either;
        use std::{
            io::Write,
            path::Path,
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };

        async fn receive(stream: &mut (impl Stream<Item = Command> + Unpin)) -> Command {
            let next = stream.next();
            let timeout = async_io::Timer::after(Duration::from_secs(5));
            iced::futures::pin_mut!(next, timeout);
            match select(next, timeout).await {
                Either::Left((Some(command), _)) => command,
                _ => panic!("timed out waiting for a socket command"),
            }
        }

        fn connect_when_ready(path: &Path) -> UnixStream {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(stream) = UnixStream::connect(path) {
                    return stream;
                }
                assert!(Instant::now() < deadline, "listener did not bind");
                thread::sleep(Duration::from_millis(5));
            }
        }

        #[test]
        fn multiple_clients_and_invalid_lines_do_not_stop_listener() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("commands.sock");
            let client_path = path.clone();
            let (finish_slow, slow_ready) = mpsc::sync_channel::<()>(0);
            let writer = thread::spawn(move || {
                let mut slow = connect_when_ready(&client_path);
                slow.write_all(b"{\"command\":\"pr").unwrap();
                let mut fast = UnixStream::connect(&client_path).unwrap();
                fast.write_all(b"not json\n{\"command\":\"goto\",\"index\":0}\n{\"command\":\"next\"}\n{\"command\":\"goto\",\"index\":3}\n{\"command\":\"close\"}\n{\"command\":\"reload\"}\n").unwrap();
                slow_ready.recv().unwrap();
                slow.write_all(b"ev\"}\n").unwrap();
            });

            iced::futures::executor::block_on(async {
                let mut stream = Box::pin(listener_stream(&path));
                assert_eq!(receive(&mut stream).await, Command::Next);
                assert_eq!(receive(&mut stream).await, Command::Goto(3));
                assert_eq!(receive(&mut stream).await, Command::Close);
                assert_eq!(receive(&mut stream).await, Command::Reload);
                finish_slow.send(()).unwrap();
                assert_eq!(receive(&mut stream).await, Command::Prev);
                drop(stream);
            });
            writer.join().unwrap();
            assert!(!path.exists(), "subscription must remove its own socket");
        }

        #[test]
        fn preexisting_socket_is_never_unlinked() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("already-running.sock");
            let original = UnixListener::bind(&path).unwrap();
            assert!(OwnedSocket::bind(path.clone()).is_err());
            assert!(path.exists());
            drop(original);
        }

        #[test]
        fn replaced_socket_path_is_not_unlinked_on_shutdown() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("replaced.sock");
            let socket = OwnedSocket::bind(path.clone()).unwrap();
            fs::remove_file(&path).unwrap();
            let replacement = UnixListener::bind(&path).unwrap();
            drop(socket);
            assert!(UnixStream::connect(&path).is_ok());
            drop(replacement);
        }

        #[test]
        fn oversized_line_does_not_hide_following_command() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("long-line.sock");
            let client_path = path.clone();
            let writer = thread::spawn(move || {
                let mut client = connect_when_ready(&client_path);
                client.write_all(&vec![b'x'; MAX_LINE + 512]).unwrap();
                client.write_all(b"\n{\"command\":\"next\"}\n").unwrap();
            });
            iced::futures::executor::block_on(async {
                let mut stream = Box::pin(listener_stream(&path));
                assert_eq!(receive(&mut stream).await, Command::Next);
            });
            writer.join().unwrap();
            assert!(!path.exists());
        }
    }
}

#[cfg(unix)]
use unix::listener_stream;
