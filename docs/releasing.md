# Making a release

1. Set `version` in `Cargo.toml` and run `cargo check`, so that `Cargo.lock` follows.
2. Commit, then `git tag v1.0.1` and push the commit and the tag.

The workflow `release.yml` tests, builds and signs, and publishes four files: the installer, the
program, `update.signed`, and `rgit-x64-symbols.zip` with the names of the functions, for reports about crashes. Every installed RGit finds them within six hours, or at its next start.

A broken release is replaced by one with a higher number. Deleting it does not bring anybody back:
RGit never goes to an older version.

## Reading a crash

A report has the message, the place, and addresses. With the program and the unpacked symbols of the
release it names, the addresses become functions, files and lines:

```powershell
tools\where.ps1 -Program rgit-x64.exe -Symbols rgit.pdb -Report crash.txt
```

## The key

An update is installed only with a signature that fits `crates/rgit-update/release.pub`. The secret
half is the repository secret `RGIT_RELEASE_KEY` on GitHub. Keep a copy in a safe place:

- **Lost:** installed programs accept no update any more. Their users have to install by hand once.
- **Stolen:** whoever can also publish releases can send any program to all users. Make a new key,
  release with it, and tell the users to install by hand.

`cargo run -p rgit-update --example release -- key <file>` makes a new pair.

## A rehearsal

A program built with `RGIT_RELEASE=1` and `RGIT_UPDATE_BASE=http://127.0.0.1:8000` asks that address
instead of GitHub. Put `latest/download/update.signed` and `download/v<version>/rgit-x64.exe` there.
