//! Bounds on the connections of a listener that anyone can reach, like the
//! mirror listener and the enrollment listener: how many are open at once,
//! and how long one may stay silent. Without them, connections that send
//! nothing pile up until the process runs out of file descriptors, and
//! every other listener of that process with it.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, Sleep};

/// What one listener allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Connections open at once. When reached, the listener accepts no
    /// more until one closes: the others wait in the kernel's backlog.
    pub max_connections: usize,
    /// A connection that neither reads nor writes for this long is closed.
    /// `None` keeps silent connections, for peers that authenticate.
    pub idle_timeout: Option<Duration>,
}

impl Limits {
    /// No bound at all.
    pub const NONE: Self = Self {
        max_connections: Semaphore::MAX_PERMITS,
        idle_timeout: None,
    };
}

/// The connection slots of one listener. Clones share them.
#[derive(Debug, Clone)]
pub struct Slots {
    free: Arc<Semaphore>,
    idle_timeout: Option<Duration>,
}

impl Slots {
    pub fn new(limits: Limits) -> Self {
        Self {
            free: Arc::new(Semaphore::new(
                limits.max_connections.clamp(1, Semaphore::MAX_PERMITS),
            )),
            idle_timeout: limits.idle_timeout,
        }
    }

    /// Waits for a free slot. Take it before accepting the connection it
    /// is for.
    pub async fn acquire(&self) -> Slot {
        let permit = self
            .free
            .clone()
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");
        Slot {
            permit,
            idle_timeout: self.idle_timeout,
        }
    }

    /// Slots free now.
    pub fn available(&self) -> usize {
        self.free.available_permits()
    }
}

/// A slot taken for one connection; freed when dropped.
#[derive(Debug)]
pub struct Slot {
    permit: OwnedSemaphorePermit,
    idle_timeout: Option<Duration>,
}

impl Slot {
    /// `io`, holding this slot until it is dropped.
    pub fn hold<S>(self, io: S) -> Limited<S> {
        Limited {
            io,
            idle: self.idle_timeout.map(|after| Idle {
                after,
                deadline: Box::pin(tokio::time::sleep(after)),
            }),
            _slot: self.permit,
        }
    }
}

struct Idle {
    after: Duration,
    deadline: Pin<Box<Sleep>>,
}

/// A connection that holds its listener's slot while open and fails with
/// `TimedOut` once it has neither read nor written for the idle timeout.
pub struct Limited<S> {
    io: S,
    idle: Option<Idle>,
    _slot: OwnedSemaphorePermit,
}

impl<S> std::fmt::Debug for Limited<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limited")
            .field("idle_timeout", &self.idle.as_ref().map(|i| i.after))
            .finish_non_exhaustive()
    }
}

impl<S> Limited<S> {
    pub fn get_ref(&self) -> &S {
        &self.io
    }

    /// What `poll` of the connection gave, with the idle deadline moved
    /// on after progress and checked while there is none.
    fn idle<T>(
        &mut self,
        cx: &mut Context<'_>,
        polled: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        let Some(idle) = &mut self.idle else {
            return polled;
        };
        match polled {
            Poll::Ready(result) => {
                idle.deadline.as_mut().reset(Instant::now() + idle.after);
                Poll::Ready(result)
            }
            Poll::Pending => match idle.deadline.as_mut().poll(cx) {
                Poll::Ready(()) => Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "connection idle for too long",
                ))),
                Poll::Pending => Poll::Pending,
            },
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Limited<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.io).poll_read(cx, buf);
        this.idle(cx, polled)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Limited<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.io).poll_write(cx, buf);
        this.idle(cx, polled)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.io).poll_flush(cx);
        this.idle(cx, polled)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.io).poll_write_vectored(cx, bufs);
        this.idle(cx, polled)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}

/// tonic reads the peer's certificates and address through the stream it
/// is given.
#[cfg(feature = "grpc-server")]
impl<S: tonic::transport::server::Connected> tonic::transport::server::Connected for Limited<S> {
    type ConnectInfo = S::ConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        self.io.connect_info()
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn limits(max_connections: usize, idle: Option<u64>) -> Limits {
        Limits {
            max_connections,
            idle_timeout: idle.map(Duration::from_secs),
        }
    }

    #[tokio::test]
    async fn a_slot_is_held_while_its_connection_is_open() {
        let slots = Slots::new(limits(1, None));
        let (a, _b) = tokio::io::duplex(64);
        let held = slots.acquire().await.hold(a);
        assert_eq!(slots.available(), 0);
        let waiting = tokio::time::timeout(Duration::from_millis(50), slots.acquire()).await;
        assert!(waiting.is_err(), "no second slot");
        drop(held);
        assert_eq!(slots.available(), 1);
        assert_eq!(Slots::new(limits(0, None)).available(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_connection_times_out_and_a_busy_one_does_not() {
        let slots = Slots::new(limits(4, Some(10)));
        let (a, mut b) = tokio::io::duplex(64);
        let mut held = slots.acquire().await.hold(a);
        let mut byte = [0u8; 1];
        // Traffic every 6 seconds keeps it open past the timeout.
        for _ in 0..3 {
            tokio::time::advance(Duration::from_secs(6)).await;
            b.write_all(b"x").await.unwrap();
            held.read_exact(&mut byte).await.unwrap();
        }
        let silent = held.read(&mut byte).await.unwrap_err();
        assert_eq!(silent.kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test(start_paused = true)]
    async fn without_an_idle_timeout_silence_is_fine() {
        let slots = Slots::new(Limits::NONE);
        let (a, mut b) = tokio::io::duplex(64);
        let mut held = slots.acquire().await.hold(a);
        let reader = tokio::spawn(async move {
            let mut byte = [0u8; 1];
            held.read_exact(&mut byte).await.map(|_| byte[0])
        });
        tokio::time::advance(Duration::from_secs(24 * 60 * 60)).await;
        b.write_all(b"y").await.unwrap();
        assert_eq!(reader.await.unwrap().unwrap(), b'y');
    }
}
