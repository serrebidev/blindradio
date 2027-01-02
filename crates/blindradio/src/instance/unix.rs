//! wxSingleInstanceChecker trusts a saved PID on Unix. After reboot that
//! PID can belong to an unrelated process, even with no BlindRadio running.
//! Only a live file lock establishes ownership. Never unlink the lock file,
//! as a concurrent launch could then lock a different inode.

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::time::Duration;

pub struct Guard {
	raises: Option<UnixDatagram>,
	_lock: File,
}

impl Guard {
	pub fn raise_requested(&self) -> bool {
		self.raises
			.as_ref()
			.is_some_and(|socket| socket.recv(&mut [0]).is_ok())
	}
}

pub fn claim() -> Option<Guard> {
	let home = std::env::home_dir()?;
	match acquire(&home, &super::service()) {
		Ok(Some(guard)) => Some(guard),
		Ok(None) => std::process::exit(0),
		// As on Windows, an inaccessible home must not prevent startup.
		Err(_) => None,
	}
}

fn acquire(home: &Path, service: &str) -> io::Result<Option<Guard>> {
	let name = service.replace('/', "_");
	let lock = File::options()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.mode(0o600)
		.open(home.join(format!(".{name}.lock")))?;
	let path = home.join(format!(".{name}.sock"));
	// The owner may still be binding the socket or may be shutting down.
	// Retry the lock too, so a closing copy can hand over to this one.
	let mut retries = 5;
	loop {
		match lock.try_lock() {
			Ok(()) => {
				return Ok(Some(Guard {
					raises: listen(&path).ok(),
					_lock: lock,
				}));
			}
			Err(TryLockError::Error(error)) => return Err(error),
			Err(TryLockError::WouldBlock) => {}
		}
		// Never wait for the other UI thread to respond.
		let sent = UnixDatagram::unbound().and_then(|client| {
			client.set_nonblocking(true)?;
			client.send_to(b"r", &path)
		});
		if sent.is_ok() || retries == 0 {
			return Ok(None);
		}
		retries -= 1;
		std::thread::sleep(Duration::from_millis(20));
	}
}

fn listen(path: &Path) -> io::Result<UnixDatagram> {
	// Only the lock owner may replace the previous launch's socket.
	if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
		fs::remove_file(path)?;
	}
	let socket = UnixDatagram::bind(path)?;
	socket.set_nonblocking(true)?;
	Ok(socket)
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Write;
	use std::process;

	#[test]
	fn stale_pid_and_socket_do_not_block_launch() {
		// Run claim in a fresh process with the parent's live PID on disk.
		if std::env::var_os("BLINDRADIO_TEST_CHILD").is_some() {
			let _guard = claim().expect("the first launch must acquire the lock");
			// Emulate an abrupt shutdown without dropping the guard.
			process::exit(0);
		}
		let home = std::env::temp_dir().join(format!("br-{}", process::id()));
		fs::create_dir(&home).unwrap();
		let service = "BlindRadio-test";
		// Simulate a reboot: the old PID now belongs to the test runner.
		let legacy = home.join(service);
		let mut file = File::options()
			.create_new(true)
			.write(true)
			.mode(0o600)
			.open(&legacy)
			.unwrap();
		write!(file, "{}\0", process::id()).unwrap();
		drop(file);
		let launch = || {
			let status = process::Command::new(std::env::current_exe().unwrap())
				.arg("stale_pid_and_socket_do_not_block_launch")
				.env("BLINDRADIO_TEST_CHILD", "1")
				.env("HOME", &home)
				.env("USERNAME", "test")
				.status()
				.unwrap();
			assert!(status.success());
		};
		launch();
		let socket = home.join(".BlindRadio-test.sock");
		assert!(socket.exists());
		let first = acquire(&home, service).unwrap().unwrap();
		assert!(!first.raise_requested());
		launch();
		assert!(first.raise_requested());
		assert!(!first.raise_requested());
		drop(first);
		let next = acquire(&home, service).unwrap().unwrap();
		assert!(acquire(&home, service).unwrap().is_none());
		assert!(next.raise_requested());
		drop(next);
		fs::remove_dir_all(home).unwrap();
	}

	#[test]
	fn unavailable_socket_does_not_disable_locking_or_overwrite_files() {
		let home = std::env::temp_dir().join(format!("br-file-{}", process::id()));
		fs::create_dir(&home).unwrap();
		let path = home.join(".test.sock");
		fs::write(&path, b"keep").unwrap();
		let first = acquire(&home, "test").unwrap().unwrap();
		assert!(acquire(&home, "test").unwrap().is_none());
		assert!(!first.raise_requested());
		assert_eq!(fs::read(path).unwrap(), b"keep");
		drop(first);
		fs::remove_dir_all(home).unwrap();
	}
}
