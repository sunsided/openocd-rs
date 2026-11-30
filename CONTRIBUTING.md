# Contributing to openocd-rs

Thank you for your help. This file describes the setup of the repository. It also describes
what a change needs before a merge.

## Setup

1. Install Rust with [rustup](https://rustup.rs/). `Cargo.toml` declares the edition and the
   MSRV (`rust-version`).
2. Install [Task](https://taskfile.dev/installation/). All commands below use Task. Run
   `task` to list them.
3. Optional tools: if a task needs a tool that is missing, the task tells you.
   - [cargo-nextest](https://nexte.st/) for faster tests;
   - [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) and
     [cargo-hack](https://github.com/taiki-e/cargo-hack);
   - [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) for coverage;
   - [typos](https://github.com/crate-ci/typos);
   - [mermaid-cli](https://github.com/mermaid-js/mermaid-cli) if you change diagrams;
   - [uv](https://docs.astral.sh/uv/) for the workflow lints. `uvx` runs
     [actionlint](https://github.com/rhysd/actionlint) and [zizmor](https://docs.zizmor.sh/);
   - [OpenOCD](https://openocd.org/) and GDB 9 or later (`gdb-multiarch`) for the live
     tests;
   - nightly Rust and [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) for the fuzz
     targets. `task ci` and `task build` need them too.
4. Install the git hooks with [prek](https://prek.j178.dev/) (`prek install`). Fast checks
   run on commit. On push, clippy and the tests run.

## Everyday commands

| Command | What it does |
|---|---|
| `task test` | Runs the tests (with nextest, if it is installed) and the doctests |
| `task test:live` | Runs the live tests. They need an OpenOCD process (see below) |
| `task lint` | Runs clippy, the separator ban, the README link check, typos, the mermaid check and the workflow lints |
| `task fmt` | Formats the code |
| `task doc` | Builds the docs with private items. It treats warnings as errors |
| `task features` | Checks each Cargo feature alone, then builds with the default and with all features |
| `task ci` | Runs the CI steps. Run it before you open a PR |
| `task test:prop` | Runs the tests with 10000 cases for each property test |
| `task fuzz:list` | Lists the fuzz targets |
| `task fuzz:run TARGET=<name>` | Runs one fuzz target for `MAX_TIME` seconds (default 60) |
| `task fuzz:smoke` | Runs each fuzz target for `MAX_TIME` seconds (default 10) |
| `task coverage` | Writes the coverage report to `lcov.info` |
| `task clean` | Removes the build output. It keeps fuzz corpora and crash artifacts |

## Live tests

The live tests are marked `#[ignore]`. They talk to a real OpenOCD through its Tcl port.
`task test:live` does not start OpenOCD. Start it first. The dummy adapter is sufficient,
so you need no hardware:

```sh
openocd -c "adapter driver dummy" -c "tcl_port 6666" -c "gdb_port disabled" -c "telnet_port disabled"
task test:live
```

The Tcl-RPC tests connect to `127.0.0.1:6666`. Set `OPENOCD_TCL_ADDR` to use another
address. The `live tests (OpenOCD)` CI job does the same steps.

The live test of `ocdctl dap` starts GDB from `PATH` (`gdb-multiarch`, `arm-none-eabi-gdb`
or `gdb`) and checks its version. It connects GDB to no target, because the dummy adapter
opens no GDB port.

The live tests of `openocd::process` start their own OpenOCD on free ports. They use the
binary in the environment variable `OPENOCD`, or `openocd` on `PATH`.

The tests whose names start with `hardware_` need a board. `task test:live` and the CI
job skip them. The module docs of each such test tell how to run it.

The `Hardware` workflow (`.github/workflows/hardware.yml`) runs the tests of a board on
a self-hosted runner. It has only manual and scheduled triggers. The setup of the runner
and the board profiles are in [docs/hardware-runner.md](docs/hardware-runner.md).

## Property tests and fuzz targets

Bytes from OpenOCD are untrusted input. Two types of tests give evidence for the code that
reads them:

- Property tests with [proptest](https://proptest-rs.github.io/proptest/) are in the
  `proptests` modules next to the code. `task test` runs them. If a property fails,
  proptest writes the failed case to a file in `proptest-regressions/`. Commit that file
  together with the correction.
- Fuzz targets are in `fuzz/fuzz_targets/`. The package in `fuzz/` is a workspace of its
  own, because it needs nightly Rust. The targets use only the public API of `openocd`.
  One exception: `gdbmi_parse` includes the GDB/MI parser of `ocdctl dap`
  (`crates/openocd-cli/src/dap/mi.rs`) with `#[path]`, because `openocd-cli` has no
  library target. That file must use only `std`.
  The files `fuzz/corpus/<target>/seed-*` are the seeds, and Git ignores all other corpus
  files. If a target finds a crash, add a unit test that reproduces the crash to the
  crate, then correct the code.

## The stand-in for OpenOCD

`task test` needs no OpenOCD. The package `fake-openocd` in `crates/fake-openocd` has a
small program that does what a session sees of OpenOCD: the version line, the port lines
in the log and Tcl-RPC frames. Its integration tests are the lifecycle tests of
`openocd::process` on Linux, macOS and Windows. The package is not published. It exists
because Cargo gives the path of a binary only to the integration tests of the package that
owns the binary.

The end-to-end tests of `ocdctl` are in `crates/openocd-cli/tests/it`. Each test runs the
built binary. For an attached instance, a test starts a scripted Tcl-RPC server
(`server.rs`). For a session, the tests use `fake-openocd`. They look for it next to the
`ocdctl` binary, so run them with `--workspace`, as `task test` does. The tests of
`ocdctl dap` use `fake-gdb`, the second binary of `fake-openocd`: it answers the GDB/MI
commands of the debug adapter. Never send `halt`,
`resume`, `step` or `reset` to a real OpenOCD in a test. The ignored tests in `live.rs`
use a real OpenOCD with the dummy adapter: they start `openocd` themselves, and they
attach to the instance at `OPENOCD_TCL_ADDR`.

## Code style

- Every item has a doc comment. This includes private items.
- Do not use `mod.rs`. Use `foo.rs` plus `foo/`.
- Do not use `// ----` separator comments. Split the file into modules instead.
- Keep functions small. Extract helpers and give them descriptive names.
- The clippy lints in `Cargo.toml` must pass. They include `clippy::pedantic` and a
  high-assurance set. If a lint is wrong in one place, put
  `#[expect(lint, reason = "...")]` on that item. The reason gives the invariant that makes
  the code safe. Never use `#[allow]`.
- Do not use unsafe code. The workspace forbids it.
- Do not use `as` casts. Use `From` or `TryFrom`. Do not leave overflow to the build
  profile. Select `checked_`, `saturating_` or `wrapping_` operations.
- Bytes from OpenOCD are untrusted input. On paths that this input can reach, do not panic
  and do not index without a check. Return errors instead.
- Test code may unwrap, expect, panic and index. A helper function at the top level of an
  integration test file is not test code for clippy. Put it in a `#[cfg(test)]` module.
- README and doc links use absolute URLs, because crates.io renders READMEs outside GitHub.
  Mermaid diagrams are welcome.
- Write docs and comments in [ASD-STE100 Simplified Technical English](https://www.asd-ste100.org)
  (STE): short sentences, active voice, no -ing forms, one idea per sentence.

The review rules for each area are in
[REVIEW.md](https://github.com/sunsided/openocd-rs/blob/main/REVIEW.md).

## Branches

This repository uses **GitHub Flow**:

- `main` is always ready for a release.
- Do the work on `feature/<topic>` branches. Use feature branches for bug fixes too.
- Open a PR into `main`.

Do not use other prefixes (`fix/`, `chore/`, `deps/`, ...). `task lint:branch`, the pre-push
hook and CI check the branch name. The check also accepts `release/*`, `hotfix/*` and
`dependabot/*` branches. Rename Copilot's `copilot/*` branches to `feature/*` before anyone
works on them.

## Commits and pull requests

- Write commit subjects in the **imperative mood**, as Git itself does: "Add parser for
  notifications", "Fix overflow in frame length". Do not write "Added ...", "Adds ..." or
  `feat: ...`.
- Keep the subject to 72 characters or fewer. Start it with a capital letter. Do not end it
  with a period. Then add a blank line and a body that explains *why*. The `commit-msg` hook
  checks the subject.
- A PR merges with a merge commit, or as a squash. A squash uses the PR title and
  description. Write both with care.
- Keep PRs focused. CI must be green.
- Do not change `version` in `Cargo.toml` in a PR that is not a release.

## Releases

[release-plz](https://release-plz.dev) prepares the releases. Each crate (`openocd`,
`openocd-cli`) has its own version and its own tag, `<crate>-vX.Y.Z`. `fake-openocd` is not
released.

1. Each push to `main` runs `.github/workflows/release-plz.yml`. It opens or updates a PR on
   a `release/*` branch. The PR sets the new versions and adds the entries to each
   `CHANGELOG.md`. The commit subjects set the entries and the bump: in `0.x`, a subject that
   starts with "Change", "Remove", "Rename" (and similar verbs) or a break that
   cargo-semver-checks finds gives a minor bump. All other changes give a patch bump.
2. The maintainer reviews the PR, edits the changelog where necessary and merges it.
3. The merge makes release-plz create the tags and the GitHub Releases.
4. Each tag starts `.github/workflows/publish-crates-io.yml`. It runs clippy and the tests on
   the tagged commit again. Then it publishes the crate in the `crates-io` environment with
   crates.io trusted publishing. There is no stored token.

Notes that the commit subjects cannot give go under `### Highlights` in the `[Unreleased]`
section of the changelog. release-plz moves them into the next release.

## License

If you contribute, you agree that your contributions are licensed under
`EUPL-1.2 OR MIT OR Apache-2.0`, the same terms as the project. See the Licence section of
the [README](https://github.com/sunsided/openocd-rs/blob/main/README.md#licence).
