# Review changes

The review rules are in
[`.github/instructions/`](https://github.com/sunsided/openocd-rs/tree/main/.github/instructions).
Each file is one topic. The `applyTo` line at the top of a file lists the paths that the
topic applies to. Read the topics that match the files in the change. Skip the other topics.

| Topic | Applies to |
|---|---|
| [Rust code](https://github.com/sunsided/openocd-rs/blob/main/.github/instructions/rust.instructions.md) | `**/*.rs` |
| [Documentation](https://github.com/sunsided/openocd-rs/blob/main/.github/instructions/docs.instructions.md) | `**/*.md`, `docs/**` |
| [CI, Taskfile and hooks](https://github.com/sunsided/openocd-rs/blob/main/.github/instructions/ci.instructions.md) | `.github/workflows/**`, `Taskfile.dist.yaml`, `.pre-commit-config.yaml`, `scripts/**` |

Before you start the review, check that CI is green. CI already enforces the code format,
the clippy lints, docs, tests, cargo-deny, MSRV, the feature matrix, the build and a short
run of the fuzz targets, typos, mermaid and the workflow lints. Do not repeat these checks in the review. The review looks at the items that
tools cannot check: design, names, documentation quality, test coverage of edge cases, and
the topic rules.
