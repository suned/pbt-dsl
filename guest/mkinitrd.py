"""Writes a gzipped newc cpio archive for use as an initrd.

Usage: mkinitrd.py STAGING_DIR OUTPUT

Every file, directory and symlink under STAGING_DIR is added with root ownership. Device nodes cannot be
created without root on macOS, so the few the kernel needs before /dev is mounted are added here directly.
"""

import gzip
import os
import stat
import sys

DEVICES = [("dev/console", stat.S_IFCHR | 0o600, 5, 1)]


def entry(out, ino, name, mode, data=b"", rdev=(0, 0), nlink=1):
    name_bytes = name.encode() + b"\0"
    fields = [ino, mode, 0, 0, nlink, 0, len(data), 0, 0, rdev[0], rdev[1], len(name_bytes), 0]
    out.write(b"070701" + b"".join(b"%08X" % f for f in fields))
    out.write(name_bytes)
    out.write(b"\0" * (-(110 + len(name_bytes)) % 4))
    out.write(data)
    out.write(b"\0" * (-len(data) % 4))


def main(staging, output):
    with open(output, "wb") as raw, gzip.GzipFile(fileobj=raw, mode="wb", mtime=0) as out:
        ino = 1
        for root, dirs, files in os.walk(staging):
            dirs.sort()
            for name in sorted(dirs) + sorted(files):
                path = os.path.join(root, name)
                rel = os.path.relpath(path, staging)
                st = os.lstat(path)
                if stat.S_ISLNK(st.st_mode):
                    entry(out, ino, rel, st.st_mode, os.readlink(path).encode())
                elif stat.S_ISDIR(st.st_mode):
                    entry(out, ino, rel, stat.S_IFDIR | 0o755, nlink=2)
                else:
                    with open(path, "rb") as f:
                        entry(out, ino, rel, stat.S_IFREG | (st.st_mode & 0o777), f.read())
                ino += 1
        for name, mode, major, minor in DEVICES:
            entry(out, ino, name, mode, rdev=(major, minor))
            ino += 1
        entry(out, 0, "TRAILER!!!", 0)


if __name__ == "__main__":
    main(*sys.argv[1:])
