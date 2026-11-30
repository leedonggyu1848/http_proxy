//! Checked-out upstream connection and the response-body wrapper that returns it
//! to the pool on clean end-of-stream or closes it on error or early drop.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use http_inspector_exchange::{BodyLifecycle, BodyPreview, ConnectionId, UpstreamConnection};
use hyper::client::conn::http1 as client_http1;
use tokio::task::AbortHandle;

use super::super::ProxyBody;
use super::key::PoolKey;
use super::store::UpstreamPool;

/// One checked-out or freshly established upstream HTTP/1 connection.
pub(in crate::interception) struct PooledConnection {
    pub(super) id: ConnectionId,
    pub(super) sender: client_http1::SendRequest<ProxyBody>,
    pub(super) driver: AbortHandle,
    pub(super) reused: bool,
}

impl PooledConnection {
    pub(in crate::interception) const fn fresh(
        id: ConnectionId,
        sender: client_http1::SendRequest<ProxyBody>,
        driver: AbortHandle,
    ) -> Self {
        Self {
            id,
            sender,
            driver,
            reused: false,
        }
    }

    pub(in crate::interception) const fn is_reused(&self) -> bool {
        self.reused
    }

    pub(in crate::interception) const fn metadata(&self) -> UpstreamConnection {
        if self.reused {
            UpstreamConnection::reused(self.id)
        } else {
            UpstreamConnection::fresh(self.id)
        }
    }

    pub(in crate::interception) const fn sender_mut(
        &mut self,
    ) -> &mut client_http1::SendRequest<ProxyBody> {
        &mut self.sender
    }

    /// Aborts the background HTTP/1 driver and drops the sender, closing the
    /// underlying socket immediately.
    pub(in crate::interception) fn close(self) {
        self.driver.abort();
        drop(self.sender);
    }

    pub(in crate::interception) fn into_return(
        self,
        pool: Arc<UpstreamPool>,
        key: PoolKey,
        keep_alive: bool,
        request_body: BodyPreview,
    ) -> PoolReturn {
        PoolReturn {
            pool,
            key,
            id: self.id,
            sender: self.sender,
            driver: self.driver,
            keep_alive,
            request_body,
        }
    }
}

/// Owns a connection while its response body is still streaming to the client.
///
/// On clean response-body EOF, returns the connection to the pool when both
/// sides completed cleanly and keep-alive is permitted; on error or early drop,
/// aborts and closes the connection so a desynchronized socket is never reused.
pub(in crate::interception) struct PoolReturn {
    pool: Arc<UpstreamPool>,
    key: PoolKey,
    id: ConnectionId,
    sender: client_http1::SendRequest<ProxyBody>,
    driver: AbortHandle,
    keep_alive: bool,
    request_body: BodyPreview,
}

impl PoolReturn {
    fn finish(self) {
        if self.keep_alive
            && self.request_body.lifecycle() == BodyLifecycle::Complete
            && !self.sender.is_closed()
        {
            self.pool.put(self.key, self.id, self.sender, self.driver);
        } else {
            // Response body reached EOF cleanly without keep-alive; drop the
            // sender so the driver finishes cleanly without cutting off anything.
            drop(self.sender);
        }
    }

    fn discard(self) {
        self.driver.abort();
        drop(self.sender);
    }
}

/// Response body wrapper that returns the underlying upstream connection to the
/// pool as soon as the response body reaches clean end-of-stream.
pub(in crate::interception) struct PoolReturnBody<B> {
    body: B,
    slot: Option<PoolReturn>,
}

impl<B> PoolReturnBody<B>
where
    B: Body,
{
    pub(in crate::interception) fn new(body: B, slot: PoolReturn) -> Self {
        let slot = if body.is_end_stream() {
            slot.finish();
            None
        } else {
            Some(slot)
        };
        Self { body, slot }
    }
}

impl<B> Body for PoolReturnBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.body).poll_frame(context);
        match &polled {
            Poll::Ready(Some(Ok(_))) => {
                if this.body.is_end_stream()
                    && let Some(slot) = this.slot.take()
                {
                    slot.finish();
                }
            }
            Poll::Ready(None) => {
                if let Some(slot) = this.slot.take() {
                    slot.finish();
                }
            }
            Poll::Ready(Some(Err(_))) => {
                if let Some(slot) = this.slot.take() {
                    slot.discard();
                }
            }
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl<B> Drop for PoolReturnBody<B> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            slot.discard();
        }
    }
}
