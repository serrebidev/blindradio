//! One copy at a time: a second launch raises the first and exits.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Guard, claim};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Guard, claim};

/// The mutex and the IPC service both carry this, so it is per user.
pub fn service() -> String {
	let user = std::env::var("USERNAME")
		.or_else(|_| std::env::var("USER"))
		.unwrap_or_default();
	format!("BlindRadio-{user}")
}
