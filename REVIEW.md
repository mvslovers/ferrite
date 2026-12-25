# What a review looks for

Ferrite models real machines, and real operating systems run on it. A fault
that lets a program see something else than on the machine is the worst one,
as nothing reports it. CI has the format, the lints, the tests and the
comparison with Hercules: a review does not repeat them.

## To repair before the merge

Serious faults alone: what someone meets in normal use, what damages data,
or a real security hole. A rare corner is worth a line and does not hold a
change up.

- Behaviour that differs from the manual the code cites, or from what the
  change says it does.
- A program that ran before and no longer runs: a check that became
  stricter, a status or sense byte that changed, an order of events that
  systems wait for.
- A panic, an endless loop or memory without a limit that input can cause:
  a guest, a network client, a file, a configuration.
- A lock held across a wait, a missing wake-up, a value left behind when a
  thread or a connection ends.
- Written data lost or damaged: volumes, shadow files, tapes.
- An open port, a token or a file that others may read or use and should not.
- Code that is copied or closely paraphrased from another emulator
  ([CONTRIBUTING.md](CONTRIBUTING.md#clean-room)).

## Worth a line

- A change of behaviour without a test, or a test that would pass without
  the change.
- A new rule of the hardware without the manual and page it comes from.
- A deviation from the manual without a comment at the code that says so and
  why.
- A message, a command or a file format that changed and is not in the
  documents or the changelog.

## Not findings

- What someone who may write to the repository could do on purpose to its
  checks: they can do that anyway.
- Style, names, and how else one could have written it.
- A deviation from the manual that a comment at the code or
  [docs/known-limits.md](docs/known-limits.md) gives as chosen. The numbers
  with a D, N or H in comments stand for such decisions. One that the change
  itself brings is worth a line.
