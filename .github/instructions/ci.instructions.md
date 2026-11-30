---
title: CI, Taskfile and hooks
applyTo: ".github/workflows/**,Taskfile.dist.yaml,.pre-commit-config.yaml,scripts/**"
summary: Keep task ci, ci.yml and the hooks in sync. Pin each action and use least privilege.
---

# CI, Taskfile and hooks stay in sync

- The `ci` task in `Taskfile.dist.yaml` mirrors the jobs in `.github/workflows/ci.yml`. If
  a change adds, removes or renames a CI job, or changes its flags, make the same change to
  `task ci` and to the task that it calls. Apply this rule in the other direction too. Flag
  each difference in review.
- The jobs and their tasks are: `branch name` (`lint:branch`), `rustfmt` (`fmt:check`),
  `clippy` (`lint:clippy`), `style` (`lint:separators`, `lint:readme`, `lint:typos`,
  `lint:mermaid`), `rustdoc` (`doc`), `test` (`test`), `cargo-deny` (`deny`), `MSRV`
  (`msrv`), `feature matrix` (`features`), `fuzz targets` (`fuzz:build`, `fuzz:lint`) and
  `coverage` (`coverage`).
- These jobs are not part of `task ci`: `coverage` (it is only useful for the upload) and
  `live tests (OpenOCD)` (it needs an OpenOCD process). `task test:live` runs the same cargo
  command as the live job, but it does not start OpenOCD.
- The `fuzz targets` job builds and lints the package in `fuzz/` on nightly Rust, as
  `task ci` does. Then it runs each target for 30 seconds. This smoke run is not part of
  `task ci`. `task fuzz:smoke MAX_TIME=30` does the same. The job does not run on pushes
  to `main`. `fuzz/` is a workspace of its own: the other jobs do not build it.
- The live job starts OpenOCD with the dummy adapter. Its wait for the Tcl port has a time
  limit. The step that stops OpenOCD has `if: always()`. The job also installs
  `gdb-multiarch` for the version check of `ocdctl dap`. Keep the port in `TCL_PORT` and in
  `OPENOCD_TCL_ADDR` equal. The live tests of `openocd::process` start their own OpenOCD,
  so the cargo command has `--all-features`. The command skips the tests whose names start
  with `hardware_`, because they need a board.
- `hardware.yml` has no task and is not a required check. It runs on a self-hosted runner
  with a board. Its only triggers are `workflow_dispatch` and `schedule`. Reject
  `pull_request`, `pull_request_target` and each other trigger that runs code from a fork.
  The schedule does nothing until the repository variable `HARDWARE_RUNNER_ENABLED` is
  `true`. Keep the runner labels equal in the workflow, in `.github/actionlint.yaml` and in
  `docs/hardware-runner.md`, which tells how to set up the runner.
- `security.yml` has no task and is not a required check. Its jobs `CodeQL (rust)`,
  `CodeQL (actions)`, `clippy (SARIF)` and `zizmor (SARIF)` upload to code scanning on pushes
  to `main`, on PRs and once a week. They skip fork PRs, which get no upload token. Each
  `upload-sarif` call has its own `category`. Keep the clippy command equal to the `clippy`
  job of `ci.yml`, without `-D warnings`. CodeQL default setup must stay off, because it
  blocks these uploads. The job `SBOM and dependency submission` runs on pushes to `main`
  only.
- `release-plz.yml` and `publish-crates-io.yml` have no task (CONTRIBUTING.md, Releases).
  `release-plz.yml` uses the token of the release GitHub App, because PRs and tags that
  `GITHUB_TOKEN` creates start no other workflows. The `verify` job of
  `publish-crates-io.yml` runs the commands of the `clippy` and `test` jobs, plus
  `--locked`. crates.io trusted publishing names `publish-crates-io.yml` and the
  environment `crates-io`: do not rename either.
- Local hooks in `.pre-commit-config.yaml` call Taskfile tasks. The hooks must not contain
  copies of the commands.
- Pin each `uses:` to a full 40-character commit SHA, with a `# vX.Y.Z` comment. Reject tag
  refs and branch refs. `dtolnay/rust-toolchain` uses `# master` and a `toolchain:` input.
- The workflow sets `permissions: {}` at the top. Each job sets the least privilege that it
  needs. Each `actions/checkout` sets `persist-credentials: false`.
- Do not use `pull_request_target`. Do not put `${{ github.event.* }}` or other untrusted
  expressions directly in `run:`. Pass them through `env:`.
- `scripts/check-branch.sh` is the single definition of the allowed branch names. The
  Taskfile, the hook and the CI `branch name` job use it.
- If a new job must pass before a merge, also add it to the required status checks. Say
  this in the PR.
