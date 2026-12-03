=============================================
Test updating to a manifest with invalid path
=============================================

A manifest should only hold canonical paths: relative, using `/` as separator,
and without empty, `.` or `..` component. Mercurial never creates anything
else, but a crafted repository can contain some.

The file system would resolve such a path to something else than what it looks
like. So an update must refuse it, before anything is written.

The test uses a pre-built repository. It contains eight unrelated changesets,
each of them tracking a single file with an invalid path.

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

  $ hg -R invalid-paths log -r 'all()' -T '{desc}\n'
  invalid-path: 01 celeste/./pom ("." directory component)
  invalid-path: 02 celeste//pom (empty "//" component)
  invalid-path: 03 celeste/../pom (".." directory component)
  invalid-path: 04 ./pom (leading "./" component)
  invalid-path: 05 /pom (absolute path)
  invalid-path: 06 celeste/ (trailing directory separator)
  invalid-path: 07 celeste/.. (trailing ".." component)
  invalid-path: 08  (empty path)

Each case below runs in its own copy of that repository.


Invalid component in the middle of the path
===========================================

A "." component
---------------

  $ cp -R invalid-paths case-01
  $ cd case-01

  $ hg update 'desc("invalid-path: 01")'
  abort: path contains illegal component: celeste/./pom
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..

An empty component
------------------

  $ cp -R invalid-paths case-02
  $ cd case-02

  $ hg update 'desc("invalid-path: 02")'
  abort: path contains illegal component: celeste//pom
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..

A ".." component
----------------

  $ cp -R invalid-paths case-03
  $ cd case-03

  $ hg update 'desc("invalid-path: 03")'
  abort: path contains illegal component: celeste/../pom
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..


Invalid start of the path
=========================

A leading "./"
--------------

  $ cp -R invalid-paths case-04
  $ cd case-04

  $ hg update 'desc("invalid-path: 04")'
  abort: path contains illegal component: ./pom
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..

An absolute path
----------------

  $ cp -R invalid-paths case-05
  $ cd case-05

  $ hg update 'desc("invalid-path: 05")'
  abort: path contains illegal component: /pom
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..


Invalid end of the path
=======================

A trailing directory separator
------------------------------

  $ cp -R invalid-paths case-06
  $ cd case-06

  $ hg update 'desc("invalid-path: 06")'
  abort: path contains illegal component: celeste/
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..

A trailing ".." component
-------------------------

  $ cp -R invalid-paths case-07
  $ cd case-07

  $ hg update 'desc("invalid-path: 07")'
  abort: path contains illegal component: celeste/..
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..


Empty path
==========

A file with no name at all
--------------------------

  $ cp -R invalid-paths case-08
  $ cd case-08

#if no-pure no-rust

The C manifest parser refuses such a manifest, but nothing turns its error into
a regular abort yet. The command ends with a traceback, we only look at its
last line.

  $ hg update 'desc("invalid-path: 08")' 2>&1 | grep -E '^(abort|[A-Za-z]+Error)'
  ValueError: Manifest had an entry with a zero-length filename. (known-bad-output !)

#else

  $ hg update 'desc("invalid-path: 08")'
  abort: path contains illegal component:\x20 (esc)
  [10]

#endif

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg

  $ cd ..
