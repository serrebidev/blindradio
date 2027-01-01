//! Compiles `po/*.po` for `patois::embed_domain!` without gettext's `msgfmt`. The Windows and
//! Linux release runners have none: patois-build only warned, and 0.3.49 went out in English.

use std::path::Path;
use std::{env, fs, io};

use patois_build::po::PoDocument;

/// Writes `locale/<lang>/LC_MESSAGES/<crate>.mo` for every `po/<lang>.po` of the crate whose
/// build script calls this. A catalog that cannot be compiled fails the build.
pub fn compile() {
	let root = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
	let domain = env::var("CARGO_PKG_NAME").expect("CARGO_PKG_NAME");
	println!("cargo:rerun-if-changed=po");
	// embed_wx_translations! finds the wxWidgets catalogs by it.
	println!("cargo:rustc-env=PROFILE={}", env::var("PROFILE").expect("PROFILE"));
	compile_dir(&Path::new(&root).join("po"), &Path::new(&root).join("locale"), &domain).expect("po/*.po");
}

fn compile_dir(po: &Path, locale: &Path, domain: &str) -> io::Result<()> {
	for entry in fs::read_dir(po)? {
		let path = entry?.path();
		if path.extension().is_none_or(|e| e != "po") {
			continue;
		}
		let dir = locale.join(path.file_stem().unwrap_or_default()).join("LC_MESSAGES");
		fs::create_dir_all(&dir)?;
		let file = dir.join(format!("{domain}.mo"));
		let mo = mo(&fs::read_to_string(&path)?);
		// The same file again would rebuild the app every time.
		if fs::read(&file).ok().as_ref() != Some(&mo) {
			fs::write(file, mo)?;
		}
	}
	Ok(())
}

/// The GNU `.mo` form of a catalog: two tables of (length, offset), then the texts, each ended
/// by a zero. Originals are sorted, readers search them by halves.
fn mo(po: &str) -> Vec<u8> {
	let mut pairs: Vec<(String, String)> = PoDocument::parse(po)
		.entries
		.into_iter()
		.filter_map(|e| match e.msgid_plural {
			Some(plural) => e
				.msgstr_plural
				.iter()
				.all(|s| !s.is_empty())
				.then(|| (format!("{}\0{plural}", e.msgid), e.msgstr_plural.join("\0"))),
			None => (!e.msgstr.is_empty()).then_some((e.msgid, e.msgstr)),
		})
		.collect();
	if pairs.iter().all(|(id, _)| !id.is_empty()) {
		pairs.push((String::new(), header(po)));
	}
	pairs.sort();
	let count = pairs.len() as u32;
	let (ids, texts): (Vec<String>, Vec<String>) = pairs.into_iter().unzip();
	let mut out = Vec::new();
	let mut word = |n: u32| out.extend(n.to_le_bytes());
	for n in [0x9504_12de, 0, count, 28, 28 + 8 * count, 0, 28 + 16 * count] {
		word(n);
	}
	let mut at = 28 + 16 * count;
	for text in ids.iter().chain(&texts) {
		word(text.len() as u32);
		word(at);
		at += text.len() as u32 + 1;
	}
	for text in ids.iter().chain(&texts) {
		out.extend(text.as_bytes());
		out.push(0);
	}
	out
}

/// The entry with no msgid: it holds the plural rule.
fn header(po: &str) -> String {
	po.split("\n\n")
		.next()
		.unwrap_or_default()
		.lines()
		.skip_while(|l| !l.starts_with("msgstr"))
		.filter_map(|l| l.trim_start_matches("msgstr").trim().strip_prefix('"')?.strip_suffix('"'))
		.map(|l| l.replace("\\n", "\n"))
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn patois_reads_the_catalog_back() {
		let dir = tempfile::tempdir().unwrap();
		let (po, locale) = (dir.path().join("po"), dir.path().join("locale"));
		fs::create_dir(&po).unwrap();
		fs::write(
			po.join("pl.po"),
			r#"msgid ""
msgstr ""
"Language: pl\n"
"Plural-Forms: nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2);\n"

msgid "Stopped"
msgstr "Zatrzymano"

msgid "Say \"{x}\"\n"
msgstr "Powiedz „{x}”\n"

msgid "Untranslated"
msgstr ""

msgid "{n} station"
msgid_plural "{n} stations"
msgstr[0] "{n} stacja"
msgstr[1] "{n} stacje"
msgstr[2] "{n} stacji"
"#,
		)
		.unwrap();
		compile_dir(&po, &locale, "app").unwrap();
		patois::init("app", &locale, "pl");
		assert_eq!(patois::t("Stopped"), "Zatrzymano");
		assert_eq!(patois::t("Say \"{x}\"\n"), "Powiedz „{x}”\n");
		assert_eq!(patois::t("Untranslated"), "Untranslated");
		let many = |n| patois::nt("{n} station", "{n} stations", n);
		assert_eq!([many(1), many(3), many(5)], ["{n} stacja", "{n} stacje", "{n} stacji"]);
	}
}
