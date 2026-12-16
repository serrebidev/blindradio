//! The macOS app bundle and disk image: built on a macOS runner by the workflow.

use std::path::Path;
use std::process::Command;

use shipfitter::macos::{MacApp, dmg, sign};

pub fn dist(root: &Path, dist: &Path) -> Result<(), String> {
	shipfitter::package::cargo_build_release(root, &["blindradio"])
		.map_err(|e| format!("building: {e}"))?;
	let exe = root.join("target/release/blindradio");
	if !exe.is_file() {
		return Err(format!("{} is missing: build first", exe.display()));
	}
	let version = shipfitter::package::crate_version(root, "blindradio")
		.map_err(|e| format!("version: {e}"))?;
	std::fs::create_dir_all(dist).map_err(|e| format!("{}: {e}", dist.display()))?;
	let app = MacApp {
		name: "BlindRadio",
		identifier: "com.serrebidev.blindradio",
		executable: "blindradio",
		version: &version,
		icon: None,
		extra: "",
	};
	let bundle = app
		.bundle(dist, &exe, &[], &[])
		.map_err(|e| format!("bundling: {e}"))?;
	// Without a Developer ID, shipfitter leaves only the linker's signature on
	// the executable. Sign the finished bundle so it also seals Info.plist and resources.
	if !sign(&bundle, &[]).map_err(|e| format!("signing: {e}"))? {
		codesign(&bundle, &["--force", "--sign", "-"])?;
	}
	codesign(&bundle, &["--verify", "--deep", "--strict", "--verbose=2"])?;
	let image = dist.join("BlindRadio.dmg");
	dmg(&bundle, &image).map_err(|e| format!("dmg: {e}"))?;
	// Signed when the runner has the key; a local build without one still makes the image.
	crate::sign_file(&image)?;
	println!("xtask: {}", image.display());
	Ok(())
}

fn codesign(bundle: &Path, args: &[&str]) -> Result<(), String> {
	let status = Command::new("codesign")
		.args(args)
		.arg(bundle)
		.status()
		.map_err(|e| format!("codesign: {e}"))?;
	if !status.success() {
		return Err(format!(
			"codesign {} {} failed: {status}",
			args.join(" "),
			bundle.display()
		));
	}
	Ok(())
}
