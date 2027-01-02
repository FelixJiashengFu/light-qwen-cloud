//! Lists the DLLs a Windows program loads. A runtime that only developer
//! machines have would pass every other check here and fail for the user.
use anyhow::{Context, Result, bail, ensure};
use std::{fs, path::Path};

/// C and compiler runtimes that Windows itself does not promise to provide.
const RUNTIMES: &[&str] = &[
    "vcruntime",
    "msvcp",
    "api-ms-win-crt-",
    "libgcc",
    "libunwind",
];

pub fn standalone(program: &Path) -> Result<()> {
    let names = imports(&fs::read(program)?)
        .with_context(|| format!("Cannot read the imports of {}", program.display()))?;
    let needed = runtimes(&names);
    ensure!(
        needed.is_empty(),
        "{} needs {}. Build inside the repository without RUSTFLAGS, so .cargo/config.toml links the C runtime.",
        program.display(),
        needed.join(", ")
    );
    Ok(())
}

fn runtimes(names: &[String]) -> Vec<&str> {
    names
        .iter()
        .filter(|name| {
            let name = name.to_ascii_lowercase();
            RUNTIMES.iter().any(|runtime| name.starts_with(runtime))
        })
        .map(String::as_str)
        .collect()
}

fn imports(file: &[u8]) -> Result<Vec<String>> {
    let bytes = |at: usize, len: usize| {
        at.checked_add(len)
            .and_then(|end| file.get(at..end))
            .context("The file ends too early")
    };
    let word = |at| Ok::<_, anyhow::Error>(u16::from_le_bytes(bytes(at, 2)?.try_into()?) as usize);
    let long = |at| Ok::<_, anyhow::Error>(u32::from_le_bytes(bytes(at, 4)?.try_into()?) as usize);

    ensure!(bytes(0, 2)? == b"MZ", "Not a Windows program");
    let header = long(0x3c)?;
    ensure!(bytes(header, 4)? == b"PE\0\0", "No PE header");
    let sections = word(header + 6)?;
    let optional = header + 24;
    let section_table = optional + word(header + 20)?;
    let directories = optional
        + match word(optional)? {
            0x10b => 96,
            0x20b => 112,
            other => bail!("Unknown PE format {other:#x}"),
        };
    let directory_count = long(directories - 4)?;

    // Tables hold addresses in memory. Sections map them back to the file.
    let offset = |address: usize| -> Result<usize> {
        for index in 0..sections {
            let section = section_table + index * 40;
            let start = long(section + 12)?;
            if (start..start + long(section + 16)?).contains(&address) {
                return Ok(address - start + long(section + 20)?);
            }
        }
        bail!("Address {address:#x} is outside every section")
    };

    let mut names = Vec::new();
    // Directory 1 lists normal imports and 13 the ones loaded on first use.
    for (directory, entry_size, name_field) in [(1, 20, 12), (13, 32, 4)] {
        if directory >= directory_count {
            continue;
        }
        let table = long(directories + directory * 8)?;
        if table == 0 {
            continue;
        }
        let mut entry = offset(table)?;
        loop {
            let name = long(entry + name_field)?;
            if name == 0 {
                break;
            }
            let text = file.get(offset(name)?..).context("No DLL name")?;
            let end = text.iter().position(|b| *b == 0).context("No DLL name")?;
            names.push(String::from_utf8_lossy(&text[..end]).into_owned());
            entry += entry_size;
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal PE32+ file with one section at address 0x1000.
    fn program(normal: &[&str], delayed: &[&str]) -> Vec<u8> {
        let (header, raw, address) = (0x80, 0x200, 0x1000);
        let mut file = vec![0; raw + 0x400];
        let mut put = |at: usize, value: &[u8]| file[at..at + value.len()].copy_from_slice(value);
        put(0, b"MZ");
        put(0x3c, &(header as u32).to_le_bytes());
        put(header, b"PE\0\0");
        put(header + 6, &1u16.to_le_bytes());
        put(header + 20, &240u16.to_le_bytes());
        let optional = header + 24;
        put(optional, &0x20bu16.to_le_bytes());
        put(optional + 108, &16u32.to_le_bytes());
        let section = optional + 240;
        for (field, value) in [(8, 0x400), (12, address), (16, 0x400), (20, raw)] {
            put(section + field, &(value as u32).to_le_bytes());
        }
        let mut text = 0x200;
        for (directory, table, size, field, names) in
            [(1, 0, 20, 12, normal), (13, 0x100, 32, 4, delayed)]
        {
            let entry = optional + 112 + directory * 8;
            put(entry, &((address + table) as u32).to_le_bytes());
            for (index, name) in names.iter().enumerate() {
                let at = raw + table + index * size + field;
                put(at, &((address + text) as u32).to_le_bytes());
                put(raw + text, name.as_bytes());
                text += name.len() + 1;
            }
        }
        file
    }

    #[test]
    fn finds_normal_and_delayed_imports() -> Result<()> {
        let file = program(&["KERNEL32.dll", "VCRUNTIME140.dll"], &["MSVCP140_1.dll"]);
        let names = imports(&file)?;
        assert_eq!(
            names,
            ["KERNEL32.dll", "VCRUNTIME140.dll", "MSVCP140_1.dll"]
        );
        assert_eq!(runtimes(&names), ["VCRUNTIME140.dll", "MSVCP140_1.dll"]);
        assert!(imports(&program(&[], &[]))?.is_empty());
        Ok(())
    }

    #[test]
    fn refuses_programs_that_need_a_runtime() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("app.exe");
        for name in [
            "vcruntime140_1.dll",
            "MSVCP140.dll",
            "api-ms-win-crt-heap-l1-1-0.dll",
            "libgcc_s_seh-1.dll",
            "libunwind.dll",
        ] {
            fs::write(&path, program(&["KERNEL32.dll", name], &[]))?;
            let error = standalone(&path).unwrap_err().to_string();
            assert!(error.contains(name), "{error}");
        }
        fs::write(
            &path,
            program(&["KERNEL32.dll", "api-ms-win-core-synch-l1-2-0.dll"], &[]),
        )?;
        standalone(&path)
    }

    #[test]
    fn damaged_files_are_errors() {
        let file = program(&["KERNEL32.dll"], &["USER32.dll"]);
        for end in 0..0x200 {
            assert!(imports(&file[..end]).is_err(), "{end}");
        }
        assert!(imports(b"#!/bin/sh\n").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn reads_a_real_program() -> Result<()> {
        let names = imports(&fs::read(std::env::current_exe()?)?)?;
        assert!(
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case("kernel32.dll")),
            "{names:?}"
        );
        Ok(())
    }
}
