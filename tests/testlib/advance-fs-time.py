"""Wait until the filesystem time moves past the mtime of a new file.

With --whole-second, wait until it reaches a later second, for readers that
ignore the sub-second part of an mtime.
"""

import argparse
import os
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--whole-second', action='store_true')
    parser.add_argument('file')
    args = parser.parse_args()

    path = args.file

    def mtime():
        ns = os.stat(path).st_mtime_ns
        if args.whole_second:
            return ns // 10**9
        return ns

    try:
        fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY)
        os.close(fd)
        created = True
    except FileExistsError:
        created = False

    try:
        os.utime(path)
        t0 = mtime()
        while True:
            os.utime(path)
            if mtime() != t0:
                break
            if args.whole_second:
                time.sleep(0.001)
    finally:
        if created:
            os.unlink(path)


if __name__ == "__main__":
    main()
