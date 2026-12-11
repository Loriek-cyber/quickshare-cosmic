use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::net::TcpStream;

/// A stream that can migrate seamlessly from Bluetooth (BLE Weave / L2CAP CoC /
/// Classic RFCOMM) to a high-speed Wi-Fi TCP socket mid-session while keeping
/// all UKEY2 crypto keys and sequence numbers intact.
#[derive(Debug)]
pub enum MigratableStream {
    Ble(DuplexStream),
    L2cap(bluer::l2cap::Stream),
    Rfcomm(bluer::rfcomm::Stream),
    Tcp(TcpStream),
}

impl crate::hdl::WifiUpgradable for MigratableStream {
    fn is_low_bandwidth(&self) -> bool {
        !matches!(self, MigratableStream::Tcp(_))
    }

    fn upgrade_to_tcp(&mut self, tcp: TcpStream) -> bool {
        *self = MigratableStream::Tcp(tcp);
        true
    }

    fn unsent_bytes(&self) -> Option<usize> {
        match self {
            MigratableStream::Tcp(s) => crate::hdl::outbound::tcp_unsent_bytes(s),
            _ => None,
        }
    }

    fn abort_transport(&self) {
        if let MigratableStream::Tcp(s) = self {
            crate::hdl::outbound::abort_tcp_socket(s);
        }
    }
}

impl AsyncRead for MigratableStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MigratableStream::Ble(s) => Pin::new(s).poll_read(cx, buf),
            MigratableStream::L2cap(s) => Pin::new(s).poll_read(cx, buf),
            MigratableStream::Rfcomm(s) => Pin::new(s).poll_read(cx, buf),
            MigratableStream::Tcp(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MigratableStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            MigratableStream::Ble(s) => Pin::new(s).poll_write(cx, buf),
            MigratableStream::L2cap(s) => Pin::new(s).poll_write(cx, buf),
            MigratableStream::Rfcomm(s) => Pin::new(s).poll_write(cx, buf),
            MigratableStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MigratableStream::Ble(s) => Pin::new(s).poll_flush(cx),
            MigratableStream::L2cap(s) => Pin::new(s).poll_flush(cx),
            MigratableStream::Rfcomm(s) => Pin::new(s).poll_flush(cx),
            MigratableStream::Tcp(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            MigratableStream::Ble(s) => Pin::new(s).poll_shutdown(cx),
            MigratableStream::L2cap(s) => Pin::new(s).poll_shutdown(cx),
            MigratableStream::Rfcomm(s) => Pin::new(s).poll_shutdown(cx),
            MigratableStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}
