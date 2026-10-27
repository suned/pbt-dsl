# Virtualization probe

The probe program from [ADR 0004](../../docs/adr/0004-verify-framework-with-planted-bug-corpus.md). It
performs a script of actions given as arguments, and prints one observation per line, so a test can
compare what the virtualization layer observed with what the probe actually did.

The same behaviour is implemented twice, so that the probe exercises different runtimes:

| Build | Source | Runtime |
|---|---|---|
| `probe-musl` | `probe.c` | static, musl |
| `probe-glibc` | `probe.c` | dynamic, glibc |
| `probe-go` | `probe.go` | static, Go runtime |

Actions:

| Action | Effect | Output |
|---|---|---|
| `clock` | reads `CLOCK_REALTIME` | `clock <seconds>.<nanoseconds>` |
| `write PATH TEXT` | writes `TEXT` to `PATH`, replacing it | `wrote PATH` |
| `rm PATH` | removes `PATH` | `removed PATH` |
| `connect IP PORT MSG` | connects over TCP, sends `MSG`, reads until the peer closes | `reply IP PORT TEXT` or `error connect IP PORT REASON` |
| `alloc MB` | allocates and touches `MB` megabytes | `allocated MB` |
| `serve PORT` | listens on `PORT` and echoes every connection; never returns | `listening on PORT` |

Built by `guest/build.sh` for the guest image.
