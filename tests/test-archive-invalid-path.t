===========================================
Test archiving a manifest with invalid path
===========================================

A manifest should only hold canonical paths: relative, using `/` as separator,
and without empty, `.` or `..` component. Mercurial never creates anything
else, but a crafted repository can contain some.

Whatever extracts the archive would resolve such a path to something else than
what it looks like. So an archive must refuse it, before anything is written.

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

Each case below runs in its own empty directory. It tries the three kinds of
archive: a tarball, a zip file and a plain directory.

(the path auditor reports paths with the platform separator, hence the globs)


Invalid component in the middle of the path
===========================================

A "." component
---------------

  $ mkdir case-01
  $ cd case-01

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 01")' -t tar archive.tar
  abort: path contains illegal component: celeste/./pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 01")' -t zip archive.zip
  abort: path contains illegal component: celeste/./pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 01")' -t files directory
  abort: path contains illegal component: celeste/./pom (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..

An empty component
------------------

  $ mkdir case-02
  $ cd case-02

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 02")' -t tar archive.tar
  abort: path contains illegal component: celeste//pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 02")' -t zip archive.zip
  abort: path contains illegal component: celeste//pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 02")' -t files directory
  abort: path contains illegal component: celeste//pom (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..

A ".." component
----------------

  $ mkdir case-03
  $ cd case-03

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 03")' -t tar archive.tar
  abort: path contains illegal component: celeste/../pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 03")' -t zip archive.zip
  abort: path contains illegal component: celeste/../pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 03")' -t files directory
  abort: path contains illegal component: celeste/../pom (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..


Invalid start of the path
=========================

A leading "./"
--------------

  $ mkdir case-04
  $ cd case-04

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 04")' -t tar archive.tar
  abort: path contains illegal component: ./pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 04")' -t zip archive.zip
  abort: path contains illegal component: ./pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 04")' -t files directory
  abort: path contains illegal component: ./pom (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..

An absolute path
----------------

  $ mkdir case-05
  $ cd case-05

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 05")' -t tar archive.tar
  abort: path contains illegal component: /pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 05")' -t zip archive.zip
  abort: path contains illegal component: /pom (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 05")' -t files directory
  abort: path contains illegal component: /pom (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..


Invalid end of the path
=======================

A trailing directory separator
------------------------------

  $ mkdir case-06
  $ cd case-06

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 06")' -t tar archive.tar
  abort: path ends in directory separator: celeste/ (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 06")' -t zip archive.zip
  abort: path ends in directory separator: celeste/ (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 06")' -t files directory
  abort: path ends in directory separator: celeste/ (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..

A trailing ".." component
-------------------------

  $ mkdir case-07
  $ cd case-07

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 07")' -t tar archive.tar
  abort: path contains illegal component: celeste/.. (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 07")' -t zip archive.zip
  abort: path contains illegal component: celeste/.. (glob)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 07")' -t files directory
  abort: path contains illegal component: celeste/.. (glob)
  [10]

Nothing should have been written:

  $ ls -A

  $ cd ..


Empty path
==========

A file with no name at all
--------------------------

  $ mkdir case-08
  $ cd case-08

#if no-pure

The C manifest parser refuses such a manifest, but nothing turns its error into
a regular abort yet. The commands end with a traceback, we only look at its
last line.

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t tar archive.tar 2>&1 \
  > | grep -E '^(abort|[A-Za-z]+Error)'
  ValueError: Manifest had an entry with a zero-length filename. (known-bad-output !)
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t zip archive.zip 2>&1 \
  > | grep -E '^(abort|[A-Za-z]+Error)'
  ValueError: Manifest had an entry with a zero-length filename. (known-bad-output !)
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t files directory 2>&1 \
  > | grep -E '^(abort|[A-Za-z]+Error)'
  ValueError: Manifest had an entry with a zero-length filename. (known-bad-output !)

#else

  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t tar archive.tar
  abort: path contains illegal component:\x20 (esc)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t zip archive.zip
  abort: path contains illegal component:\x20 (esc)
  [10]
  $ hg -R ../invalid-paths archive -r 'desc("invalid-path: 08")' -t files directory
  abort: path contains illegal component:\x20 (esc)
  [10]

#endif

Nothing should have been written:

  $ ls -A

  $ cd ..
