//! Whole updates, from a small server on this computer to a file that stands in for the program.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead as _, BufReader, Write as _},
    net::TcpListener,
    path::PathBuf,
};

use rgit_update::{Error, NOTE, Note, Updater, Version, public_key, secret_key, sign};

const OLD: &[u8] = b"the old program";
const NEW: &[u8] = b"the new program, which is longer";

/// Serves these files until the test ends. Everything else is a 404.
fn serve(files: HashMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let path = first.split(' ').nth(1).unwrap();
            let (status, body) = match files.get(path) {
                Some(body) => ("200 OK", body.as_slice()),
                None => ("404 Not Found", b"".as_slice()),
            };
            let stream = reader.get_mut();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        }
    });
    base
}

struct Fixture {
    dir: tempfile::TempDir,
    updater: Updater,
}

impl Fixture {
    /// Version 1.0.0 is installed. `note` is what the server says, `program` what it sends.
    fn new(note: Option<Vec<u8>>, program: &[u8], secret: &str) -> Self {
        let mut files = HashMap::new();
        if let Some(note) = note {
            files.insert(format!("/latest/download/{NOTE}"), note);
        }
        files.insert("/download/v1.10.0/rgit-x64.exe".into(), program.to_vec());
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("rgit.exe"), OLD).unwrap();
        let updater = Updater::at(
            serve(files),
            hex(&public_key(secret).unwrap()),
            dir.path().join("rgit.exe"),
            Version::new(1, 0, 0),
        );
        Self { dir, updater }
    }

    fn exe(&self) -> PathBuf {
        self.dir.path().join("rgit.exe")
    }

    fn files(&self) -> usize {
        fs::read_dir(self.dir.path()).unwrap().count()
    }
}

fn hex(text: &str) -> Vec<u8> {
    let pairs = (0..text.len()).step_by(2);
    pairs
        .map(|ix| u8::from_str_radix(&text[ix..ix + 2], 16).unwrap())
        .collect()
}

fn note(version: Version) -> Note {
    Note::new(version, "rgit-x64.exe", NEW)
}

#[test]
fn a_new_version_takes_the_place_of_the_old_one() {
    let secret = secret_key().unwrap();
    // 1.10 is newer than 1.0, although it is smaller as text than 1.9.
    let signed = sign(&note(Version::new(1, 10, 0)), &secret);
    let f = Fixture::new(signed, NEW, &secret);
    let found = f.updater.check().unwrap().unwrap();
    assert_eq!(found.version, Version::new(1, 10, 0));
    let mut heard = Vec::new();
    let ready = f.updater.download(&found, |part| heard.push(part)).unwrap();
    assert_eq!(heard.last(), Some(&1.));
    // Until it is installed nothing has happened.
    assert_eq!(fs::read(f.exe()).unwrap(), OLD);
    assert_eq!(ready.install().unwrap(), f.exe());
    assert_eq!(fs::read(f.exe()).unwrap(), NEW);
    assert_eq!(f.files(), 2);
    // Something else of the user in the same folder stays.
    fs::write(f.dir.path().join("rgit.notes.old"), "mine").unwrap();
    f.updater.clean();
    assert_eq!(f.files(), 2);
    assert!(f.dir.path().join("rgit.notes.old").exists());
}

#[test]
fn there_is_nothing_to_do_without_a_newer_version() {
    let secret = secret_key().unwrap();
    for version in [Version::new(1, 0, 0), Version::new(0, 9, 0)] {
        let f = Fixture::new(sign(&note(version), &secret), NEW, &secret);
        assert_eq!(f.updater.check().unwrap(), None);
    }
    let f = Fixture::new(None, NEW, &secret);
    assert_eq!(f.updater.check().unwrap(), None);
}

#[test]
fn a_note_of_somebody_else_is_not_believed() {
    let secret = secret_key().unwrap();
    let stranger = secret_key().unwrap();
    let note = note(Version::new(1, 10, 0));
    let mut changed = sign(&note, &secret).unwrap();
    let last = changed.len() - 3;
    changed[last] ^= 1;
    let unsigned = serde_json_of(&note);
    for signed in [sign(&note, &stranger).unwrap(), changed, unsigned, vec![]] {
        let f = Fixture::new(Some(signed), NEW, &secret);
        assert!(matches!(f.updater.check(), Err(Error::NotSigned)));
    }
}

/// The text of a note, without its signature.
fn serde_json_of(note: &Note) -> Vec<u8> {
    let signed = sign(note, &secret_key().unwrap()).unwrap();
    let start = signed.iter().position(|byte| *byte == b'\n').unwrap();
    signed[start..].to_vec()
}

#[test]
fn another_program_than_announced_is_not_installed() {
    let secret = secret_key().unwrap();
    let signed = sign(&note(Version::new(1, 10, 0)), &secret);
    let same_length = vec![b'x'; NEW.len()];
    let longer = [NEW, b"and more"].concat();
    for program in [same_length.as_slice(), &longer, b"short"] {
        let f = Fixture::new(signed.clone(), program, &secret);
        let found = f.updater.check().unwrap().unwrap();
        let got = f.updater.download(&found, |_| ());
        assert!(matches!(got, Err(Error::Damaged)));
        assert_eq!(fs::read(f.exe()).unwrap(), OLD);
        assert_eq!(f.files(), 1);
    }
}

#[test]
fn a_download_that_was_changed_later_is_not_installed() {
    let secret = secret_key().unwrap();
    let f = Fixture::new(sign(&note(Version::new(1, 10, 0)), &secret), NEW, &secret);
    let found = f.updater.check().unwrap().unwrap();
    let ready = f.updater.download(&found, |_| ()).unwrap();
    let new = fs::read_dir(f.dir.path()).unwrap().flatten();
    let new = new.map(|entry| entry.path()).find(|path| *path != f.exe());
    fs::write(new.unwrap(), "something else").unwrap();
    assert!(matches!(ready.install(), Err(Error::Damaged)));
    assert_eq!(fs::read(f.exe()).unwrap(), OLD);
}
