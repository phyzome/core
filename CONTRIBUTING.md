# Contributing to PHYZOME

## Issues

Issues are welcome: a bug, documentation that is unclear or wrong, or a refusal whose message did not tell you what to change. Please include:

- the output of `phyzome --version`;
- your platform: the operating system and its version, and x86_64 or Apple silicon;
- the exact command you ran, with its JSON arguments;
- the JSON object PHYZOME printed on stderr;
- what you expected instead.

If the problem needs a project file to show, attach the smallest one that does.

Security problems do not belong in issues: see [SECURITY.md](SECURITY.md).

## Pull requests

Pull requests are read. PHYZOME's source is kept elsewhere, and this repository is published from it. So an accepted change is applied there and appears here with a later update of this repository; the pull request is then closed with a note, not merged. Small, focused changes that come with a test are the easiest to take.

There is no promise of how soon an issue or a pull request gets an answer.

## Checking a change

With the current stable Rust, run what the `ci` workflow runs (1.100 is the oldest Rust the source builds with):

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --release
```

The workflow runs the full suite above on Linux and macOS with the current stable Rust, and a compile-only check (`cargo check --locked --all-targets`, no formatting, lint or tests) with the minimum Rust, 1.100.0. It also checks the dependencies' licences:

```sh
cargo fetch --locked
python3 -I scripts/licences.py rule
python3 -I scripts/licences.py check
```

The first downloads the package sources the check reads. `rule` tests the licence rule itself on sample licence expressions. `check` confirms that every package in `Cargo.lock` has a licence the rule accepts, and that `THIRD-PARTY-LICENSES` is current; after a change to the dependencies, `python3 -I scripts/licences.py write` rewrites it.

## What a change must not do

[docs/contract.md](docs/contract.md) is a promise from 0.5.1 through every later 0.6.x release. Within that range, a change must not change how an existing project file sounds, and must not remove, rename or retype a command, an argument, an output field or an accepted input that the contract covers. `tests/contract.rs` pins the commands and outputs.

## Licence

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed under MIT or Apache-2.0, as the [README](README.md#licence) says, without any additional terms or conditions.
