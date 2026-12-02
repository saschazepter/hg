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

#if rust

(The Rust code ends with a traceback, we only look at its last line.)

  $ hg update 'desc("invalid-path: 01")' 2>&1 | grep -E '^(abort|[A-Za-z]+Error)'
  OSError: abort: when writing $TESTTMP/case-01/celeste/.: $ENOENT$

#else

  $ hg update 'desc("invalid-path: 01")'
  abort: $ENOENT$: '$TESTTMP/case-01/celeste/.'
  [255]

#endif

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

#if rust

  $ hg update 'desc("invalid-path: 02")'
  abort: Invalid HgPath '[99, 101, 108, 101, 115, 116, 101, 47, 47, 112, 111, 109]': consecutive slashes at pos 8.
  [10]

#else

  $ hg update 'desc("invalid-path: 02")'
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved

#endif

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  1 (no-rust !)
  -1 (rust !)
  $ ls -A
  .hg
  celeste

  $ cd ..

A ".." component
----------------

  $ cp -R invalid-paths case-03
  $ cd case-03

  $ hg update 'desc("invalid-path: 03")'
  abort: path contains illegal component: celeste/../pom (no-rust !)
  abort: path 'celeste/../pom' is inside the '.hg' folder (rust !)
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg
  celeste (rust !)

  $ cd ..


Invalid start of the path
=========================

A leading "./"
--------------

  $ cp -R invalid-paths case-04
  $ cd case-04

(The message is the same, but Rust uses a different exit code.)

#if rust

  $ hg update 'desc("invalid-path: 04")'
  abort: path './pom' is inside nested repo '.'
  [10]

#else

  $ hg update 'desc("invalid-path: 04")'
  abort: path './pom' is inside nested repo '.'
  [255]

#endif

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
  abort: path contains illegal component: /pom (no-rust !)
  abort: path '/pom' is inside the '.hg' folder (rust !)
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
  abort: path ends in directory separator: celeste/ (no-rust !)
  abort: path 'celeste/': ends with a slash (rust !)
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg
  celeste (rust !)

  $ cd ..

A trailing ".." component
-------------------------

  $ cp -R invalid-paths case-07
  $ cd case-07

  $ hg update 'desc("invalid-path: 07")'
  abort: path contains illegal component: celeste/.. (no-rust !)
  abort: path 'celeste/..' is inside the '.hg' folder (rust !)
  [10]

Nothing was written and the working copy did not move:

  $ hg log -r . -T '{rev}\n'
  -1
  $ ls -A
  .hg
  celeste (rust !)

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

#endif

#if rust

  $ hg update 'desc("invalid-path: 08")'
  abort: conflicting unknown directory '$TESTTMP/case-08/' is not empty
  [255]

#endif

#if pure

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
