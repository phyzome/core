# Releasing PHYZOME

A release is one commit of `main`, built and checked by the release workflow, then served from the site. From the tag to the install line serving the new version takes about half an hour, most of it waiting for builds; the tag itself waits for the checks of the merged commit.

## Before the merge

1. Every change reaches `main` through a pull request whose checks pass: formatting, lint and tests on Linux and macOS with the current Rust, a compile-only check with the minimum Rust, the dependency licences, and the scan for private text.
2. `Cargo.toml` and `Cargo.lock` name the new version, and `CHANGELOG.md` has a `## <version>` section whose first line is the release date, as in `21 December 2026.`

**Merging that version bump releases it**: no further step stands between the merge and a public pre-release. To merge a version that should not go out yet, let the first line of its changelog section say `Unreleased` instead of a date.

## The merge makes the tag

When all checks of the merged commit have passed on `main`, `.github/workflows/tag.yml` runs `scripts/release/tag.sh`. If the version in `Cargo.toml` has a dated changelog section and no tag yet, it tags that commit `v<version>` and starts the release workflow. Otherwise it changes nothing and says why. A second merge before those checks finish cancels them, and the tag then goes to the later commit: let a version bump finish before merging anything else.

If that workflow is unavailable, a maintainer makes the tag by hand, **after the checks on `main` have finished**: the release refuses a commit whose checks are still running. If that happens, run the failed release again once they pass.

```sh
git tag -a v0.7.1 -m 'PHYZOME 0.7.1' <commit of main>
git push origin v0.7.1
```

## The tag builds the release

The workflow `.github/workflows/release.yml` then:

1. refuses a tag that is not the version in `Cargo.toml`, is not on `main`, has no dated changelog entry, or whose commit's checks did not all pass;
2. builds the Linux binary in Ubuntu 22.04 and the Mac binary on Apple silicon with the pinned Rust, each with `scripts/release/build.sh`: the release build, the release tests, the platform checks (glibc 2.34 or lower; arm64, macOS 11.0, system libraries only), a scan of the binary for the build machine's paths, and the test scores' self-check;
3. installs each binary on a fresh system with the real installer from a local server, and runs the README's first piece;
4. assembles the release folder with `scripts/release/assemble.sh` (both binaries, the source archive of the commit, the licence texts, `REQUIRES`, `SHA256SUMS`) and publishes a GitHub **pre-release** holding those files and the two build reports.

The files are public at this point, but the install line still serves the previous version.

## A maintainer serves it

1. Run the site's deploy for that version. It downloads the pre-release's files, checks them against `SHA256SUMS`, deploys to the test stage and checks it, then waits for approval before production and checks the live address with real installs.
2. Mark the pre-release as the latest release.

If a step fails after the tag, fix it on `main` and tag the next patch version. A tag is not moved.

## Private text

`scripts/private-scan.py` refuses home-directory paths, e-mail addresses, account numbers, key ids and private host names in tracked files. CI runs it on every change. Maintainers also run it before every push, with their own list of terms that must never be published:

```sh
git config core.hooksPath scripts/hooks
```

The hook reads `~/.config/phyzome/private-terms` (one term per line) if it exists. That file stays outside every repository, and the scan never prints a term.

## By hand

`sh scripts/release/build.sh out` builds and checks the binary for the machine it runs on, from the checked-out commit, and publishes nothing.
