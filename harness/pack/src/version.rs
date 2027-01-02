//! One version for every part. The root Cargo.toml decides it and every other
//! place is compared with it, including the built MCP App page.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};

const PLACEHOLDER: &str = "{{VERSION}}";

const CRATES: &[(&str, &str)] = &[
    ("", "light-qwen-cloud"),
    ("harness/host/", "light-qwen-cloud-host"),
    ("harness/client/", "light-qwen-cloud-client"),
    ("harness/pack/", "light-qwen-cloud-pack"),
];

const JSON: &[(&str, &str)] = &[
    (".antigravity-plugin/plugin.json", "/version"),
    ("harness/package/package.json", "/version"),
    ("antigravity/app/package.json", "/version"),
    ("antigravity/app/package-lock.json", "/version"),
    ("antigravity/app/package-lock.json", "/packages//version"),
];

/// Sources that may spell the version out as a quoted literal.
const LITERALS: &[&str] = &[
    "antigravity/app/src/bridge.ts",
    "antigravity/app/scripts/build.mjs",
];

const PAGE: &str = "antigravity/app/dist/app.html";

const QUICKSTARTS: &[&str] = &["docs/quickstart.txt", "docs/quickstart-macos.txt"];

/// Returns the version after printing each place that holds another one.
pub fn check(root: &Path) -> Result<String> {
    let (version, wrong) = compare(root)?;
    for line in &wrong {
        eprintln!("{line}");
    }
    ensure!(
        wrong.is_empty(),
        "{} place(s) differ from version {version} in Cargo.toml.",
        wrong.len()
    );
    Ok(version)
}

fn compare(root: &Path) -> Result<(String, Vec<String>)> {
    let read = |name: &str| {
        fs::read_to_string(root.join(name)).with_context(|| format!("Cannot read {name}"))
    };
    let version = package(&read("Cargo.toml")?, CRATES[0].1)
        .context("Cargo.toml has no version")?
        .to_owned();
    let mut wrong = Vec::new();
    let mut expect = |place: String, found: Option<&str>| {
        if found != Some(version.as_str()) {
            wrong.push(format!("{place}: {}", found.unwrap_or("no version")));
        }
    };
    for (folder, name) in CRATES {
        for file in ["Cargo.toml", "Cargo.lock"] {
            let place = format!("{folder}{file}");
            let text = read(&place)?;
            expect(place, package(&text, name));
        }
    }
    for (file, field) in JSON {
        let value: Value =
            serde_json::from_str(&read(file)?).with_context(|| format!("Invalid {file}"))?;
        expect(
            format!("{file} {field}"),
            value.pointer(field).and_then(Value::as_str),
        );
    }
    for file in LITERALS {
        for found in literals(&read(file)?) {
            expect((*file).into(), Some(found));
        }
    }
    let page = read(PAGE)?;
    let found = page
        .split_once("name:\"light-qwen-cloud\",version:\"")
        .and_then(|(_, rest)| rest.split('"').next());
    expect(format!("{PAGE} (npm run build)"), found);
    for file in QUICKSTARTS {
        if !read(file)?
            .lines()
            .next()
            .is_some_and(|line| line.contains(PLACEHOLDER))
        {
            wrong.push(format!("{file}: no {PLACEHOLDER} in the first line"));
        }
    }
    Ok((version, wrong))
}

/// The version of one package in the text of a Cargo.toml or Cargo.lock.
fn package<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let header = format!("name = \"{name}\"");
    text.lines()
        .skip_while(|line| *line != header)
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
}

/// Every quoted text of the form 1.2.3.
fn literals(source: &str) -> impl Iterator<Item = &str> {
    source.split(['\'', '"', '`']).filter(|text| {
        text.split('.').count() == 3
            && text
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A quickstart text with the version filled in.
pub fn quickstart(root: &Path, file: &str, version: &str) -> Result<String> {
    let text = fs::read_to_string(root.join(file)).with_context(|| format!("Missing {file}"))?;
    ensure!(text.contains(PLACEHOLDER), "{file} has no {PLACEHOLDER}");
    let text = text.replace(PLACEHOLDER, version);
    ensure!(!text.contains("{{"), "{file} has an unknown placeholder");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
    }

    #[test]
    fn this_repository_has_one_version() -> Result<()> {
        let (version, wrong) = compare(repository())?;
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert!(wrong.is_empty(), "{wrong:#?}");
        Ok(())
    }

    #[test]
    fn every_place_is_compared() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let crates = CRATES
            .iter()
            .flat_map(|(folder, _)| ["Cargo.toml", "Cargo.lock"].map(|f| format!("{folder}{f}")));
        let files: Vec<String> = crates
            .chain(JSON.iter().map(|(file, _)| file.to_string()))
            .chain(LITERALS.iter().map(|file| file.to_string()))
            .chain(QUICKSTARTS.iter().map(|file| file.to_string()))
            .chain([PAGE.to_owned()])
            .collect();
        for file in &files {
            let dest = temp.path().join(file);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(repository().join(file), dest)?;
        }
        let root = temp.path().join("Cargo.toml");
        let old = format!("version = \"{}\"", env!("CARGO_PKG_VERSION"));
        let text = fs::read_to_string(&root)?.replacen(&old, "version = \"99.0.0\"", 1);
        fs::write(&root, text)?;
        for file in QUICKSTARTS {
            fs::write(temp.path().join(file), "Light QwenCloud v0.3.0\n")?;
        }
        let (version, wrong) = compare(temp.path())?;
        assert_eq!(version, "99.0.0");
        for file in files.iter().filter(|file| *file != "Cargo.toml") {
            // A source that takes the version from elsewhere has no literal.
            let derived = LITERALS.contains(&file.as_str())
                && literals(&fs::read_to_string(temp.path().join(file))?)
                    .next()
                    .is_none();
            assert!(
                derived || wrong.iter().any(|line| line.starts_with(file.as_str())),
                "{file} is not compared: {wrong:#?}"
            );
        }
        Ok(())
    }

    #[test]
    fn literals_are_whole_versions() {
        let source = "a('1.2.3'); b(\"2025-11-25\"); c(`0.10.0`); d('1.2'); e('1.2.x')";
        assert_eq!(literals(source).collect::<Vec<_>>(), ["1.2.3", "0.10.0"]);
    }

    #[test]
    fn quickstarts_name_the_packed_version() -> Result<()> {
        for file in QUICKSTARTS {
            let text = quickstart(repository(), file, "99.0.0")?;
            assert!(text.lines().next().unwrap().contains("v99.0.0"), "{file}");
        }
        Ok(())
    }
}
