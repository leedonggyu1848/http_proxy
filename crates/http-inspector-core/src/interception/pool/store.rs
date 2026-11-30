//! Idle-connection store: per-key LIFO queues, lazy and reaper-driven eviction,
//! and shutdown. Entries are collected under the lock and closed outside it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use http_inspector_exchange::ConnectionId;
use hyper::client::conn::http1 as client_http1;
use tokio::task::AbortHandle;

use super::super::ProxyBody;
use super::connection::PooledConnection;
use super::key::PoolKey;

const MIN_REAPER_INTERVAL: Duration = Duration::from_millis(10);
const MAX_REAPER_INTERVAL: Duration = Duration::from_secs(5);

struct IdleEntry {
    id: ConnectionId,
    sender: client_http1::SendRequest<ProxyBody>,
    driver: AbortHandle,
    idle_since: Instant,
}

impl IdleEntry {
    fn is_expired(&self, now: Instant, idle_timeout: Duration) -> bool {
        now.saturating_duration_since(self.idle_since) >= idle_timeout
    }

    fn close(self) {
        self.driver.abort();
        drop(self.sender);
    }
}

struct PoolState {
    idle: HashMap<PoolKey, VecDeque<IdleEntry>>,
    closed: bool,
}

/// Bounded HTTP/1 upstream connection pool shared by one proxy run.
pub(in crate::interception) struct UpstreamPool {
    max_idle_per_host: usize,
    idle_timeout: Duration,
    state: Mutex<PoolState>,
}

pub(super) fn lock_recovering<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl UpstreamPool {
    pub(in crate::interception) fn new(max_idle_per_host: usize, idle_timeout: Duration) -> Self {
        Self {
            max_idle_per_host,
            idle_timeout,
            state: Mutex::new(PoolState {
                idle: HashMap::new(),
                closed: false,
            }),
        }
    }

    /// Interval at which the background reaper evicts expired idle connections.
    pub(in crate::interception) fn reaper_interval(&self) -> Duration {
        (self.idle_timeout / 2).clamp(MIN_REAPER_INTERVAL, MAX_REAPER_INTERVAL)
    }

    /// Checks out a ready idle connection for `key`, discarding any closed or
    /// expired entries along the way. Returns `None` when a fresh dial is needed.
    pub(in crate::interception) async fn checkout(
        &self,
        key: &PoolKey,
    ) -> Option<PooledConnection> {
        loop {
            let mut entry = self.pop_live(key)?;
            if entry.sender.ready().await.is_ok() {
                return Some(PooledConnection {
                    id: entry.id,
                    sender: entry.sender,
                    driver: entry.driver,
                    reused: true,
                });
            }
            entry.close();
        }
    }

    fn pop_live(&self, key: &PoolKey) -> Option<IdleEntry> {
        let now = Instant::now();
        let mut evicted = Vec::new();
        let selected = {
            let mut state = lock_recovering(&self.state);
            if state.closed {
                return None;
            }
            let mut chosen = None;
            let remove_bucket = state.idle.get_mut(key).is_some_and(|queue| {
                // Pop LIFO so the warmest connection is reused first and older
                // idle connections naturally expire at the front.
                while let Some(entry) = queue.pop_back() {
                    if entry.is_expired(now, self.idle_timeout) || entry.sender.is_closed() {
                        evicted.push(entry);
                    } else {
                        chosen = Some(entry);
                        break;
                    }
                }
                queue.is_empty()
            });
            if remove_bucket {
                let _ = state.idle.remove(key);
            }
            drop(state);
            chosen
        };
        for entry in evicted {
            entry.close();
        }
        selected
    }

    /// Returns a healthy keep-alive connection to the pool under `key`.
    pub(in crate::interception) fn put(
        &self,
        key: PoolKey,
        id: ConnectionId,
        sender: client_http1::SendRequest<ProxyBody>,
        driver: AbortHandle,
    ) {
        if self.max_idle_per_host == 0 || self.idle_timeout.is_zero() || sender.is_closed() {
            driver.abort();
            drop(sender);
            return;
        }
        let now = Instant::now();
        let entry = IdleEntry {
            id,
            sender,
            driver,
            idle_since: now,
        };
        let mut evicted = Vec::new();
        {
            let mut state = lock_recovering(&self.state);
            if state.closed {
                evicted.push(entry);
            } else {
                let queue = state.idle.entry(key).or_default();
                drain_stale(queue, now, self.idle_timeout, &mut evicted);
                queue.push_back(entry);
                while queue.len() > self.max_idle_per_host {
                    if let Some(oldest) = queue.pop_front() {
                        evicted.push(oldest);
                    }
                }
            }
            drop(state);
        }
        for stale in evicted {
            stale.close();
        }
    }

    /// Evicts and closes every expired or already-closed idle connection.
    pub(in crate::interception) fn evict_expired(&self) {
        let now = Instant::now();
        let mut evicted = Vec::new();
        {
            let mut state = lock_recovering(&self.state);
            for queue in state.idle.values_mut() {
                drain_stale(queue, now, self.idle_timeout, &mut evicted);
            }
            state.idle.retain(|_, queue| !queue.is_empty());
        }
        for entry in evicted {
            entry.close();
        }
    }

    /// Marks the pool closed and immediately closes every idle connection.
    pub(in crate::interception) fn close_all(&self) {
        let mut evicted = Vec::new();
        {
            let mut state = lock_recovering(&self.state);
            state.closed = true;
            for (_, queue) in state.idle.drain() {
                evicted.extend(queue);
            }
        }
        for entry in evicted {
            entry.close();
        }
    }

    #[cfg(test)]
    pub(in crate::interception) fn idle_count(&self, key: &PoolKey) -> usize {
        lock_recovering(&self.state)
            .idle
            .get(key)
            .map_or(0, VecDeque::len)
    }

    #[cfg(test)]
    pub(in crate::interception) fn total_idle(&self) -> usize {
        lock_recovering(&self.state)
            .idle
            .values()
            .map(VecDeque::len)
            .sum()
    }
}

fn drain_stale(
    queue: &mut VecDeque<IdleEntry>,
    now: Instant,
    idle_timeout: Duration,
    evicted: &mut Vec<IdleEntry>,
) {
    let mut kept = VecDeque::with_capacity(queue.len());
    while let Some(entry) = queue.pop_front() {
        if entry.is_expired(now, idle_timeout) || entry.sender.is_closed() {
            evicted.push(entry);
        } else {
            kept.push_back(entry);
        }
    }
    *queue = kept;
}
