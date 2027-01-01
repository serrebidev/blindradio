pub mod ac3;
pub mod decode;
pub mod encoded_ring;
pub mod eq;
pub mod error;
pub mod history;
pub mod hls;
pub mod import;
mod latm;
pub mod library;
mod live;
mod live_direct;
pub mod mp2;
pub mod net;
pub mod output;
pub mod page;
pub mod playlist;
pub mod receiver;
pub mod recognize;
pub mod record;
pub mod replacement;
pub mod resample;
pub mod scrobble;
mod secret;
pub mod schedule;
pub mod segments;
pub mod stretch;
pub mod ring;
pub mod ringfeed;
pub mod settings;
pub mod sleep;
pub mod sources;
pub mod station;
mod station_page;
pub mod store;
pub mod stream;
pub mod sync;
pub mod timeshift;
pub mod tuner;

pub use error::{CoreError, Result};

use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use stream::EngineCtx;

/// Owns the network runtime; `ctx` is what streams and the tuner need.
pub struct Engine {
	/// Shut down in `Drop` without waiting, so a slow DNS lookup cannot hold up exit.
	pub rt: ManuallyDrop<tokio::runtime::Runtime>,
	pub ctx: EngineCtx,
}

impl Drop for Engine {
	fn drop(&mut self) {
		// Keeps the resolved final URLs for faster cold starts next run.
		let _ = self.ctx.cache.lock().save();
		// SAFETY: `rt` is never used again; this is the only place it is taken.
		let rt = unsafe { ManuallyDrop::take(&mut self.rt) };
		rt.shutdown_background();
	}
}

impl Engine {
	pub fn new(cache_path: &Path, out_rate: u32) -> Result<Engine> {
		let rt = tokio::runtime::Builder::new_multi_thread()
			// A search asks every directory at once, beside the streams.
			.worker_threads(std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
			.enable_all()
			.build()?;
		let ctx = EngineCtx {
			rt: rt.handle().clone(),
			client: net::client(),
			cache: Arc::new(parking_lot::Mutex::new(net::ResolveCache::load(cache_path))),
			taps: Default::default(),
			out_rate,
			retry_window: Duration::from_secs(60),
		};
		Ok(Engine {
			rt: ManuallyDrop::new(rt),
			ctx,
		})
	}
}

/// Marks a text in a fixed table for the translators. `patois::t` translates it where it is shown.
pub(crate) const fn t(text: &'static str) -> &'static str {
	text
}
