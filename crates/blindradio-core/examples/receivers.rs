//! Plays receivers from the live lists and says what came: `cargo run -p blindradio-core --example receivers [per_list]`.
//! Tunes each KiwiSDR, UberSDR and OpenWebRX once. Never tunes the others: people are listening. An
//! OpenWebRX with nobody else on it goes to the band of its folder, as in the app.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blindradio_core::Engine;
use blindradio_core::receiver::{self, Kind};
use blindradio_core::sources::{Endpoints, Node, Sort, Sources};
use blindradio_core::station::Station;
use blindradio_core::stream::{StreamEvent, start};

const RUN: Duration = Duration::from_secs(18);

fn main() -> blindradio_core::Result<()> {
	let count: usize = std::env::args().nth(1).and_then(|n| n.parse().ok()).unwrap_or(4);
	let engine = Engine::new(&std::env::temp_dir().join("blindradio-receivers/cache.json"), 48_000)?;
	let sources = Sources::new(engine.ctx.client.clone(), Endpoints::default());
	let mut picked: Vec<Station> = Vec::new();
	for list in ["receivers/fm/Germany", "receivers/am/Italy", "receivers/dab/Germany", "receivers/vhf/Germany"] {
		let rows = engine.rt.block_on(sources.children(list, Sort::default()))?;
		println!("{list}: {} rows", rows.len());
		let gap = (rows.len() / count).max(1);
		picked.extend(rows.into_iter().step_by(gap).take(count).filter_map(|n| match n {
			Node::Station(s) => Some(s),
			_ => None,
		}));
	}
	let threads: Vec<_> = picked.into_iter().map(|station| {
		let ctx = engine.ctx.clone();
		std::thread::spawn(move || {
			let events = Arc::new(Mutex::new(Vec::new()));
			let (seen, began) = (events.clone(), Instant::now());
			let stream = start(&station, &ctx, Box::new(move |e: StreamEvent| {
				seen.lock().unwrap().push(format!("{:.1}s {e:?}", began.elapsed().as_secs_f32()));
			}));
			let (mut buf, mut frames, mut peak) = (vec![0.0f32; 9600], 0usize, 0.0f32);
			let mut tuned = false;
			while began.elapsed() < RUN {
				let n = stream.ring.pop_into(&mut buf);
				frames += n;
				peak = buf[..n].iter().fold(peak, |p, s| p.max(s.abs()));
				if !tuned && began.elapsed() > RUN / 2
					&& let Some(s) = receiver::state(&station.url)
				{
					tuned = true;
					if matches!(s.kind, Kind::Kiwi | Kind::OpenWebRx | Kind::Uber) {
						receiver::tune(&station.url, s.step(s.hz, None, true), Some("usb"));
					}
				}
				std::thread::sleep(Duration::from_millis(50));
			}
			let state = receiver::state(&station.url);
			format!("{} {}\n  samples {frames} peak {peak:.3}\n  {:?}\n  {:?}", station.name, station.url, state, events.lock().unwrap())
		})
	}).collect();
	for t in threads {
		println!("{}", t.join().unwrap());
	}
	Ok(())
}
