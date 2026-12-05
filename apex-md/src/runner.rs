//! The thread around the core: it drains the input ring, flushes the interface feed on a timer
//! and waits when there is nothing to do. Everything that depends on time is here, not in the core.

use crate::clock::Clock;
use crate::conflate::UiQuote;
use crate::engine::{Core, Handler};
use crate::event::MdEvent;
use crate::ring::{Consumer, Producer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// What the core thread does when its ring is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Idle {
    /// Look again at once: lowest latency, one processor core always busy.
    Spin,
    /// Spin briefly, then yield, then sleep for this long at a time: kinder to a laptop, and an
    /// event arriving during a sleep waits for it to end.
    Backoff { sleep: Duration },
}

const SPINS: u32 = 64;
const YIELDS: u32 = 32;

#[derive(Debug, Clone, Copy)]
pub struct RunConfig {
    pub idle: Idle,
    /// Most events applied between looks at the clock and the stop flag.
    pub batch: usize,
    /// How often changed quotes go to the interface.
    pub ui_interval: Duration,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            idle: Idle::Backoff {
                sleep: Duration::from_micros(50),
            },
            batch: 256,
            // 20 times a second.
            ui_interval: Duration::from_millis(50),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the core thread panicked")]
pub struct CorePanicked;

/// A running core. The thread ends, giving the core back, once the input ring is empty and its
/// producer is gone, or when told to stop.
pub struct CoreThread<H> {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Core<H>>,
}

pub fn spawn<H: Handler + Send + 'static>(
    core: Core<H>,
    input: Consumer<MdEvent>,
    ui: Option<Producer<UiQuote>>,
    config: RunConfig,
    clock: impl Clock,
) -> std::io::Result<CoreThread<H>> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let handle = std::thread::Builder::new()
        .name("apex-md-core".into())
        .spawn(move || run(core, input, ui, &flag, config, clock))?;
    Ok(CoreThread { stop, handle })
}

fn run<H: Handler>(
    mut core: Core<H>,
    mut input: Consumer<MdEvent>,
    mut ui: Option<Producer<UiQuote>>,
    stop: &AtomicBool,
    config: RunConfig,
    clock: impl Clock,
) -> Core<H> {
    let batch = config.batch.max(1);
    let interval = u64::try_from(config.ui_interval.as_nanos()).unwrap_or(u64::MAX);
    let mut flushed_at = clock.now_ns();
    let mut idle_rounds = 0u32;
    loop {
        // Both are read before polling, so that nothing sent before them is missed.
        let stopping = stop.load(Ordering::Acquire);
        let last_chance = !input.is_producer_alive();
        let taken = core.poll(&mut input, batch);
        if let Some(sink) = ui.as_mut() {
            let now = clock.now_ns();
            if now.saturating_sub(flushed_at) >= interval {
                core.flush_ui(sink);
                flushed_at = now;
            }
        }
        if stopping {
            // One ringful at most: a producer that keeps sending cannot hold the stop off.
            let ringful = input.capacity();
            core.poll(&mut input, ringful);
            break;
        }
        if taken > 0 {
            idle_rounds = 0;
            continue;
        }
        if last_chance {
            break;
        }
        idle_rounds = idle_rounds.saturating_add(1);
        match config.idle {
            Idle::Backoff { sleep } if idle_rounds > SPINS + YIELDS => std::thread::sleep(sleep),
            Idle::Backoff { .. } if idle_rounds > SPINS => std::thread::yield_now(),
            _ => std::hint::spin_loop(),
        }
    }
    if let Some(sink) = ui.as_mut() {
        core.flush_ui(sink);
    }
    core
}

impl<H> CoreThread<H> {
    /// Stop after what is already in the ring.
    pub fn stop(self) -> Result<Core<H>, CorePanicked> {
        self.stop.store(true, Ordering::Release);
        self.join()
    }

    /// Wait for the producer to leave and the ring to empty.
    pub fn join(self) -> Result<Core<H>, CorePanicked> {
        self.handle.join().map_err(|_| CorePanicked)
    }
}
