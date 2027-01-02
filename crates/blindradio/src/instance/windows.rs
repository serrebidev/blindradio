use super::service;
use std::sync::mpsc::{Receiver, channel};

use wxdragon::prelude::*;

/// The first copy's claim on the name: dropping it lets another copy start.
pub struct Guard {
	_checker: SingleInstanceChecker,
	_server: IPCServer,
	raises: Receiver<()>,
}

/// Claims the name. A second copy pokes the first, then exits 0 with no window at all.
pub fn claim() -> Option<Guard> {
	let service = service();
	let checker = SingleInstanceChecker::new(&service, None)?;
	if checker.is_another_running() {
		if let Some(connection) = IPCClient::new().make_connection("localhost", &service, "raise") {
			connection.execute_string("raise");
		}
		std::process::exit(0);
	}
	let (tx, raises) = channel();
	let server = IPCServer::new(move |_topic| {
		// The IPC thread: the UI thread picks it up in `poll`.
		let _ = tx.send(());
		Some(IPCConnection::builder().build())
	});
	let _ = server.create(&service);
	Some(Guard {
		_checker: checker,
		_server: server,
		raises,
	})
}

impl Guard {
	pub fn raise_requested(&self) -> bool {
		self.raises.try_recv().is_ok()
	}
}
