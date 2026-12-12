//! eISCP TCP connection: a stream of incoming messages and a way to send commands.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;

use crate::{Error, Message, Result, frame::FrameDecoder};

/// What the reader reports: a message, an unreadable frame, or the end of the connection.
#[derive(Debug)]
pub enum Incoming {
    Message(Message),
    BadFrame(String),
    Closed(Option<std::io::Error>),
}

/// Connection to a device. Every message the device pushes (answers or spontaneous
/// state changes) arrives through [`Connection::recv`].
pub struct Connection {
    writer: OwnedWriteHalf,
    rx: mpsc::UnboundedReceiver<Incoming>,
    peer: SocketAddr,
}

impl Connection {
    pub async fn connect(addr: SocketAddr, timeout: Duration) -> Result<Self> {
        let stream = tokio::time::timeout(timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::TimedOut, "connection timed out")
            })??;
        stream.set_nodelay(true)?;
        let peer = stream.peer_addr()?;
        let (mut reader, writer) = stream.into_split();
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut dec = FrameDecoder::new();
            let mut buf = vec![0u8; 8192];
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) => {
                        let _ = tx.send(Incoming::Closed(None));
                        return;
                    }
                    Ok(n) => {
                        dec.push(&buf[..n]);
                        loop {
                            match dec.next_frame() {
                                Ok(Some(m)) => {
                                    if tx.send(Incoming::Message(m)).is_err() {
                                        return;
                                    }
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    let _ = tx.send(Incoming::BadFrame(e.to_string()));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Incoming::Closed(Some(e)));
                        return;
                    }
                }
            }
        });
        Ok(Self { writer, rx, peer })
    }

    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    pub async fn send(&mut self, msg: &Message) -> Result<()> {
        self.writer.write_all(&msg.encode()).await?;
        Ok(())
    }

    /// Next event; `None` once the reader has stopped.
    pub async fn recv(&mut self) -> Option<Incoming> {
        self.rx.recv().await
    }

    /// Sends `command` + `QSTN` and waits for the first answer carrying the same command.
    /// Other messages received meanwhile are returned in `others`.
    pub async fn query(
        &mut self,
        command: &str,
        timeout: Duration,
        others: &mut Vec<Message>,
    ) -> Result<Option<Message>> {
        self.send(&Message::new(command, "QSTN")).await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(deadline, self.recv()).await {
                Err(_) => return Ok(None),
                Ok(None) | Ok(Some(Incoming::Closed(_))) => return Err(Error::Closed),
                Ok(Some(Incoming::BadFrame(_))) => continue,
                Ok(Some(Incoming::Message(m))) => {
                    if m.command.eq_ignore_ascii_case(command) {
                        return Ok(Some(m));
                    }
                    others.push(m);
                }
            }
        }
    }
}
