# Contributing to Ferrite

Thank you for your interest in Ferrite. The [overview](docs/overview.md)
says how it is built. Reports of a program or a system that does not run as
on the real machine, and knowledge about the historical machines we model,
help as much as code.

## Ground rules

### Clean room

Ferrite is a clean-room implementation.

- Implement behaviour from the architecture and hardware manuals
  (Principles of Operation, IOCP, control unit and device references).
- Cite the manual and section you implemented in a comment, for example
  `// PoP S/370 (GA22-7000), "Compare and Swap"`.
- Do **not** copy, translate or closely paraphrase code from Hercules or other
  emulators. Hercules may be used as a black-box reference (the oracle), and
  its *observable* behaviour may be compared against, but its source is not a
  template.
- There is one exception, the instruction X'75', by which programs under MVS
  use the host's TCP/IP. It is Hercules' own, and no manual describes it.
  Its interface was taken from Hercules' `tcpip.c` and `x75.c` with their
  headers, which are under a BSD license, read as the specification
  ([docs/sources.md](docs/sources.md) lists them). The exception extends to
  nothing else.
- If you have studied another emulator's source in depth for the area you are
  working on, say so in the pull request so reviewers can take extra care.

### Language

Code, comments, commit messages and documentation are written in English.
Discussions in issues may be in English or German.

### Developer Certificate of Origin (DCO)

All commits must be signed off, certifying the
[Developer Certificate of Origin 1.1](https://developercertificate.org/):

```
git commit -s
```

This adds a `Signed-off-by: Your Name <you@example.org>` line. Everyone
whom a commit names as `Co-authored-by` must have signed it off as well, with
a `Signed-off-by` line of their own with the same mail address. Pull requests
with unsigned commits cannot be merged.

### License

By contributing you agree that your contribution is licensed under the
[MIT License](LICENSE). Dependencies must use permissive licenses (MIT,
Apache-2.0, BSD, 0BSD, ISC, Zlib, bzip2-1.0.6, Unicode/ICU); copyleft
dependencies are not accepted.

## Workflow

1. Open an issue for anything larger than a small fix, so the design can be
   discussed first.
2. Work on a topic branch; keep pull requests focused.
3. Every behavioural change needs a test: a unit test, a bare-metal test
   program, or an oracle comparison (see
   ["How it is tested"](docs/overview.md#how-it-is-tested) in the overview).
4. Run `tools/check.sh` before you open the pull request: CI runs the same.
   A step that lacks a tool on your host is skipped and says what it needs.
   CI also starts MVS/CE and works in it. To do that on your host, build with
   `cargo build --release -p ferrite -p ferritectl` and run
   `python3 tools/acceptance/accept.py mvsce-A --programs target/release --out DIR`,
   with a directory outside the repository for its log and its files. It
   needs `s3270` on the `PATH`, without which it leaves out the displays, and
   downloads the release of MVS/CE, 229 MiB. A change of the network or
   console devices is compared with recordings of Hercules as well, by
   `python3 tools/devrec/devrec.py check all target/release/ferrite`.
5. A pull request goes to `main` when CI is green and its newest commit has
   the status `review`. One OK is enough for it: the approval of someone who
   may write to the repository, or an automatic review that found nothing to
   repair. The automatic review does not count for a pull request from a fork
   or one that changes the review itself (the files are listed in
   `tools/review-status.sh`): there a maintainer reviews. What a review looks
   for is in [REVIEW.md](REVIEW.md).
