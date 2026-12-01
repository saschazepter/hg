from __future__ import annotations

import os
import time


# work around check-code complains
#
# This is a simple log level module doing simple test related work, we can't
# import more things, and we do not need it.
environ = getattr(os, 'environ')


def wait_on_cfg(ui, cfg, timeout=10):
    """synchronize on the `cfg` config path

    Use this to synchronize commands during race tests.
    """
    full_config = b'sync.' + cfg
    wait_config = full_config + b'-timeout'
    sync_path = ui.config(b'devel', full_config)
    if sync_path is not None:
        timeout = ui.config(b'devel', wait_config)
        ready_path = sync_path + b'.waiting'
        write_file(ready_path)
        wait_file(sync_path, timeout=timeout)


def _timeout_factor():
    """return the current modification to timeout"""
    return int(environ.get('HGTEST_TIMEOUT_PERCENTAGE', 100)) / 100


def wait_file(path, timeout=10, non_fatal=False):
    """wait until ``path`` exists, or the timeout elapses

    By default a timeout raises. When ``non_fatal`` is true, the timeout is
    expected (e.g. a synchronisation point that a fix made unreachable): it is
    reported on stderr and ``False`` is returned so the caller can carry on.
    Returns ``True`` when the file appeared.
    """
    timeout *= _timeout_factor()
    start = time.time()
    while not os.path.exists(path):
        if timeout and time.time() - start > timeout:
            if non_fatal:
                _report_non_fatal_timeout(path)
                return False
            raise RuntimeError(b"timed out waiting for file: %s" % path)
        time.sleep(0.01)
    return True


def _report_non_fatal_timeout(path):
    # Use a raw write to the stderr file descriptor: this often runs inside a
    # forked worker, where that is the most reliable way to emit a line.
    msg = (
        b"devel.sync: timed out waiting for %s (non-fatal, continuing)\n" % path
    )
    os.write(2, msg)


def write_file(path, content=b''):
    if content:
        write_path = b'%s.tmp' % path
    else:
        write_path = path
    with open(write_path, 'wb') as f:
        f.write(content)
    if path != write_path:
        os.rename(write_path, path)
