===============================================================
Check validation of manifest path by verify and server.validate
===============================================================

Manifest paths must be legal, normalized, relative file paths.

A server with server.validate=1 should  reject such a push, using
the same path rules as the working-copy path auditor. and hg verify should detect the problem


Setup
-----

get a repo with some invalida manifest

(read the tarball from stdin: on Windows, `tar` takes the `C:` prefix of an
absolute path for a remote host)

  $ tar -xf - < "$TESTDIR"/bundles/invalid-paths.tar
  tar: invalid-paths/.hg/00changelog.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/requires: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/00changelog.d: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/00changelog.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/00manifest.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/pom.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2e: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2e..i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2e/pom.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2ei: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2e~2e/pom.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste/~2e~2e: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/celeste: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/pom.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/~2e/pom.i: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/~2e: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data/~2ei: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/data: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store/fncache: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg/store: implausibly old time stamp * (glob) (?)
  tar: invalid-paths/.hg: implausibly old time stamp * (glob) (?)
  tar: invalid-paths: implausibly old time stamp * (glob) (?)

  $ cd invalid-paths

  $ hg log -r 'all()' -T '{desc}\n'
  invalid-path: 01 celeste/./pom ("." directory component)
  invalid-path: 02 celeste//pom (empty "//" component)
  invalid-path: 03 celeste/../pom (".." directory component)
  invalid-path: 04 ./pom (leading "./" component)
  invalid-path: 05 /pom (absolute path)
  invalid-path: 06 celeste/ (trailing directory separator)
  invalid-path: 07 celeste/.. (trailing ".." component)
  invalid-path: 08  (empty path)

The manifests indeed carries the illegal paths:

  $ hg debugdata -m 0
  celeste/./pom\x0025ebdbf00dcb324c708eb33e1252d23be2c0180b (esc)
  $ hg debugdata -m 1
  celeste//pom\x0061c8760f804abb0da7ca63dc5d35587d5a3ea567 (esc)
  $ hg debugdata -m 2
  celeste/../pom\x0007652cc2fd253d3e87c650b654727eb0634b9767 (esc)
  $ hg debugdata -m 3
  ./pom\x00d0c91faa4f6f95aea633233b9072ce9157f9e5ae (esc)
  $ hg debugdata -m 4
  /pom\x0060090b43f935dffc0e424a9db8181f2b7f27a716 (esc)
  $ hg debugdata -m 5
  celeste/\x00700a48ba4e3f9be69c95e8d1d8ddf8f7e6ba1f56 (esc)
  $ hg debugdata -m 6
  celeste/..\x00822e842d584282f06d25d592072a28fa89c9a052 (esc)
  $ hg debugdata -m 7
  \x00ecd9e982c09b29790039f53d70c66a796b79e874 (esc)

verify
======

(the path auditor reports paths with the platform separator, hence the globs)

(the C manifest parser rejects the empty path, the pure Python one accepts it)

  $ hg verify
  checking changesets
  checking manifests
   manifest@7: reading delta 63ff5ec3f32c: Manifest had an entry with a zero-length filename. (no-pure !)
   7: entry without name in manifest (pure !)
  crosschecking files in changesets and manifests
   ?: in manifest but not in changeset (pure !)
  checking files
  abort: path contains illegal component: ./pom (glob) (no-pure !)
  abort: path contains illegal component:\x20 (esc) (pure !)
  [10]



server.validate
===============

Pushing it to a server with server.validate=1 is rejected: the illegal path is
caught even though the changeset, manifest and file nodes are all internally
consistent.

  $ hg init $TESTTMP/dest
  $ cat >> $TESTTMP/dest/.hg/hgrc <<EOF
  > [server]
  > validate = True
  > EOF



  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 01")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path contains illegal component: celeste/./pom (glob)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 02")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path contains illegal component: celeste//pom (glob)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 03")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path contains illegal component: celeste/../pom (glob)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 04")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path contains illegal component: ./pom (glob)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 05")'
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: adding changesets
  remote: adding manifests
  remote: transaction abort!
  remote: rollback completed
  remote: path contains illegal component: /pom
  abort: push failed on remote
  [100]

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 06")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path ends in directory separator: celeste/ (glob)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 07")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues
  remote: ** Python * (glob)
  remote: ** Mercurial Distributed SCM (*) (glob)
  remote: ** Extensions loaded:\x20 (esc)
  remote: Traceback (most recent call last):
  remote: ValueError: invalid literal for int() with base 10: b''
  abort: path contains illegal component: celeste/.. (glob)

(the C manifest parser rejects the empty path, the pure Python one accepts it)

  $ hg push -f ssh://user@dummy/dest --rev 'desc("invalid-path: 08")' \
  >   2>&1 | "$PYTHON" "$TESTDIR/filtertraceback.py"
  pushing to ssh://user@dummy/dest
  searching for changes
  remote: ** unknown exception encountered, please report by visiting (no-pure !)
  remote: ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues (no-pure !)
  remote: ** Python * (glob) (no-pure !)
  remote: ** Mercurial Distributed SCM (*) (glob) (no-pure !)
  remote: ** Extensions loaded:\x20 (esc) (no-pure !)
  remote: Traceback (most recent call last): (no-pure !)
  remote: ValueError: invalid literal for int() with base 10: b'' (no-pure !)
  ** unknown exception encountered, please report by visiting (no-pure !)
  ** https://foss.heptapod.net/mercurial/mercurial-devel/-/issues (no-pure !)
  ** Python * (glob) (no-pure !)
  ** Mercurial Distributed SCM (*) (glob) (no-pure !)
  ** Extensions loaded:\x20 (esc) (no-pure !)
  Traceback (most recent call last): (no-pure !)
  ValueError: Manifest had an entry with a zero-length filename. (no-pure !)
  remote: adding changesets (pure !)
  remote: adding manifests (pure !)
  remote: transaction abort! (pure !)
  remote: rollback completed (pure !)
  remote: path contains illegal component:\x20 (esc) (pure !)
  abort: push failed on remote (pure !)


The corrupted commits should not be added to the server:

  $ hg -R $TESTTMP/dest log -T '{rev} {desc}\n'

  $ hg verify -R $TESTTMP/dest
  checking changesets
  checking manifests
  crosschecking files in changesets and manifests
  checking files
  checking dirstate
  checked 0 changesets with 0 changes to 0 files
