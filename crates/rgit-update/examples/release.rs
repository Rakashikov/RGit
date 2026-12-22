//! For whoever makes a release.
//!
//! `release key <file>` makes a new secret key and prints its public half for `release.pub`.
//! `release sign <version> <program> <note>` writes the signed note. The secret key is in the
//! variable `RGIT_RELEASE_KEY`, never on the command line.
#![allow(clippy::print_stdout, reason = "it is a command line tool")]

use std::{error::Error, fs::OpenOptions, io::Write as _, path::Path};

use rgit_update::{Note, Version, public_key, secret_key, sign};

const KEY: &str = include_str!("../release.pub");

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["key", file] => {
            let secret = secret_key().ok_or("no key could be made")?;
            // Never over an old key: without it nobody gets an update any more.
            let mut file = OpenOptions::new().write(true).create_new(true).open(file)?;
            file.write_all(secret.as_bytes())?;
            println!("{}", public_key(&secret).ok_or("the key is damaged")?);
        }
        ["sign", version, program, note] => {
            let secret = std::env::var("RGIT_RELEASE_KEY")?;
            if public_key(&secret).as_deref() != Some(KEY.trim()) {
                return Err("the secret key does not belong to release.pub".into());
            }
            let name = Path::new(program)
                .file_name()
                .and_then(|name| name.to_str());
            let name = name.ok_or("the program has no name")?;
            let about = Note::new(Version::parse(version)?, name, &std::fs::read(program)?);
            std::fs::write(note, sign(&about, &secret).ok_or("the key is damaged")?)?;
            println!("signed {name} {version}");
        }
        _ => return Err("release key <file> | release sign <version> <program> <note>".into()),
    }
    Ok(())
}
