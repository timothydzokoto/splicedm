use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{watch, Mutex};
use tokio::time::Instant;

use crate::state::ControlSignal;

const MIN_BURST_BYTES: f64 = 64.0 * 1024.0;

struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

/// Shared async token-bucket rate limiter supporting live limit adjustments
/// across all concurrent downloads and segment workers.
///
/// A limit of `0` disables throttling with a lock-free atomic fast path.
pub struct BandwidthLimiter {
    limit_bps: AtomicU64,
    bucket: Mutex<BucketState>,
}

impl BandwidthLimiter {
    pub fn new(limit_bps: u64) -> Self {
        let initial_burst = burst_capacity(limit_bps);
        Self {
            limit_bps: AtomicU64::new(limit_bps),
            bucket: Mutex::new(BucketState {
                tokens: initial_burst,
                last_refill: Instant::now(),
            }),
        }
    }

    pub fn limit_bps(&self) -> u64 {
        self.limit_bps.load(Ordering::Relaxed)
    }

    /// Updates the global bandwidth cap in bytes per second (`0` = unlimited).
    pub async fn set_limit_bps(&self, limit_bps: u64) {
        self.limit_bps.store(limit_bps, Ordering::Relaxed);
        let mut guard = self.bucket.lock().await;
        guard.last_refill = Instant::now();
        guard.tokens = burst_capacity(limit_bps);
    }

    /// Consumes `bytes` from the global token bucket, sleeping cooperatively if
    /// needed. Returns `false` if interrupted by a Pause or Cancel signal.
    pub async fn acquire(
        &self,
        bytes: usize,
        stop_rx: &mut watch::Receiver<ControlSignal>,
    ) -> bool {
        if bytes == 0 {
            return true;
        }

        // Lock-free fast path when unlimited.
        if self.limit_bps.load(Ordering::Relaxed) == 0 {
            return true;
        }

        let needed = bytes as f64;
        loop {
            let limit = self.limit_bps.load(Ordering::Relaxed);
            if limit == 0 {
                return true;
            }
            if *stop_rx.borrow() != ControlSignal::Running {
                return false;
            }

            let wait_duration = {
                let mut state = self.bucket.lock().await;
                let now = Instant::now();
                let elapsed = now.duration_since(state.last_refill).as_secs_f64();
                let rate = limit as f64;
                let cap = burst_capacity(limit);
                state.tokens = (state.tokens + elapsed * rate).min(cap);
                state.last_refill = now;

                if state.tokens >= needed {
                    state.tokens -= needed;
                    None
                } else {
                    // Consume what's available (or allow small negative debt up to one chunk)
                    // and wait for the deficit to refill.
                    let deficit = needed - state.tokens;
                    state.tokens = 0.0;
                    let secs = (deficit / rate).clamp(0.005, 0.5);
                    Some(Duration::from_secs_f64(secs))
                }
            };

            let Some(delay) = wait_duration else {
                return true;
            };

            let sleep = tokio::time::sleep(delay);
            tokio::pin!(sleep);
            let stopped = tokio::select! {
                biased;
                res = stop_rx.wait_for(|&sig| sig != ControlSignal::Running) => res.is_ok(),
                () = &mut sleep => false,
            };

            if stopped {
                return false;
            }
        }
    }
}

fn burst_capacity(limit_bps: u64) -> f64 {
    if limit_bps == 0 {
        return MIN_BURST_BYTES;
    }
    ((limit_bps as f64) * 0.25).max(MIN_BURST_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_mode_acquires_immediately() {
        let limiter = BandwidthLimiter::new(0);
        let (_tx, mut rx) = watch::channel(ControlSignal::Running);
        let start = Instant::now();
        assert!(limiter.acquire(1024 * 1024, &mut rx).await);
        assert!(start.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test]
    async fn throttled_mode_paces_bytes_and_respects_cancel() {
        // 200 KiB/s -> burst 64 KiB, requesting 128 KiB must sleep ~300 ms.
        let limiter = BandwidthLimiter::new(200 * 1024);
        let (_tx, mut rx) = watch::channel(ControlSignal::Running);

        // Drain initial burst first.
        assert!(limiter.acquire(64 * 1024, &mut rx).await);

        let start = Instant::now();
        assert!(limiter.acquire(40 * 1024, &mut rx).await);
        assert!(start.elapsed() >= Duration::from_millis(120));

        // Verify cooperative cancellation interrupts a long throttle wait immediately.
        limiter.set_limit_bps(10 * 1024).await;
        let (cancel_tx, mut cancel_rx) = watch::channel(ControlSignal::Running);
        assert!(limiter.acquire(64 * 1024, &mut cancel_rx).await);

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let _ = cancel_tx.send(ControlSignal::Cancel);
        });

        let t0 = Instant::now();
        let acquired = limiter.acquire(50 * 1024, &mut cancel_rx).await;
        assert!(!acquired);
        assert!(t0.elapsed() < Duration::from_millis(300));
    }
}
