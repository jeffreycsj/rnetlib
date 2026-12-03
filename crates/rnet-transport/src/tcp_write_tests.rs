use super::write_prefixed;
use std::io::{self, IoSlice};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::AsyncWrite;

struct Writer {
    bytes: Vec<u8>,
    maximum: usize,
    calls: usize,
}
impl AsyncWrite for Writer {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.calls += 1;
        let length = bytes.len().min(self.maximum);
        self.bytes.extend_from_slice(&bytes[..length]);
        Poll::Ready(Ok(length))
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        slices: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.calls += 1;
        let mut remaining = self.maximum;
        for slice in slices {
            let length = slice.len().min(remaining);
            self.bytes.extend_from_slice(&slice[..length]);
            remaining -= length;
        }
        Poll::Ready(Ok(self.maximum - remaining))
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn stream_prefix_and_payload_share_write_and_survive_partial_writes() {
    for maximum in [1, 2, 3, 4, 5, 1024] {
        let mut writer = Writer {
            bytes: vec![],
            maximum,
            calls: 0,
        };
        write_prefixed(&mut writer, b"opaque\0bytes").await.unwrap();
        assert_eq!(&writer.bytes[..4], &12u32.to_be_bytes());
        assert_eq!(&writer.bytes[4..], b"opaque\0bytes");
        if maximum == 1024 {
            assert_eq!(writer.calls, 1, "prefix caused a separate write");
        }
    }
}

#[tokio::test]
async fn stream_zero_write_is_a_visible_error() {
    let mut writer = Writer {
        bytes: vec![],
        maximum: 0,
        calls: 0,
    };
    assert!(write_prefixed(&mut writer, b"data").await.is_err());
}
