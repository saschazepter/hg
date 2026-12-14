The simple store doesn't escape paths robustly and can't store paths
with periods, etc. So much of this test fails with it.

  $ hg init repo
  $ cd repo

audit of .hg

  $ hg add .hg/00changelog.i
  abort: path contains illegal component: .hg/00changelog.i
  [10]

#if symlink

Symlinks

  $ mkdir a
  $ echo a > a/a
  $ hg ci -Ama
  adding a/a
  $ ln -s a b
  $ echo b > a/b
  $ hg add b/b
  abort: path 'b/b' traverses symbolic link 'b'
  [255]
  $ hg add b

should still fail - maybe

  $ hg add b/b
  abort: path 'b/b' traverses symbolic link 'b'
  [255]

  $ hg commit -m 'add symlink b'


Test symlink traversing when accessing history:
-----------------------------------------------

(build a changeset where the path exists as a directory)

  $ hg up 0
  0 files updated, 0 files merged, 1 files removed, 0 files unresolved
  $ mkdir b
  $ echo c > b/a
  $ hg add b/a
  $ hg ci -m 'add directory b'
  created new head

Test that hg cat does not do anything wrong the working copy has 'b' as directory

  $ hg cat b/a
  c
  $ hg cat -r "desc(directory)" b/a
  c
  $ hg cat -r "desc(symlink)" b/a
  b/a: no such file in rev bc151a1f53bd
  [1]

Test that hg cat does not do anything wrong the working copy has 'b' as a symlink (issue4749)

  $ hg up 'desc(symlink)'
  1 files updated, 0 files merged, 1 files removed, 0 files unresolved
  $ hg cat b/a
  b/a: no such file in rev bc151a1f53bd
  [1]
  $ hg cat -r "desc(directory)" b/a
  c
  $ hg cat -r "desc(symlink)" b/a
  b/a: no such file in rev bc151a1f53bd
  [1]

#endif


unbundle tampered bundle


We used to allow such unbundling, but we will no longer do so. We will use a
tarball for the rest of the test.

  $ hg init target
  $ hg -R target unbundle "$TESTDIR/bundles/tampered.hg"
  adding changesets
  adding manifests
  adding file changes
  transaction abort!
  rollback completed
  abort: path contains illegal component: ../test
  [10]
  $ rm -rf target

(the foretold tarball usage)

(read the tarball from stdin: on Windows, `tar` takes the `C:` prefix of an
absolute path for a remote host)

  $ tar -xf - < "$TESTDIR"/bundles/tampered.tar
  $ cd target

attack .hg/test

  $ hg manifest -r0
  .hg/test
  $ hg update -Cr0
  abort: path contains illegal component: .hg/test (no-rust !)
  abort: path '.hg/test' is inside the '.hg' folder (rust !)
  [10]

attack foo/.hg/test

  $ hg manifest -r1
  foo/.hg/test
  $ hg update -Cr1
  abort: path 'foo/.hg/test' is inside nested repo 'foo'
  [10]

nothing should be created in the working copy

  $ ls -A
  .hg

attack back/test where back symlinks to ..

  $ hg manifest -r2
  back
  back/test

#if symlink rust
  $ hg update -Cr2
  abort: path 'back/test' traverses symbolic link 'back'
  [10]
#endif
#if symlink no-rust
  $ hg update -Cr2
  abort: path 'back/test' traverses symbolic link 'back'
  [255]
#endif
#if no-symlink
('back' will be a file and cause some other system specific error)
  $ hg update -Cr2
  abort: $TESTTMP/repo/target/back/test: $ENOTDIR$
  [255]
#endif

attack ../test

  $ hg manifest -r3
  ../test
  $ mkdir ../test
  $ echo data > ../test/file
  $ hg update -Cr3
  abort: path contains illegal component: ../test
  [10]
  $ cat ../test/file
  data

attack /tmp/test

  $ hg manifest -r4
  /tmp/test
  $ hg update -Cr4
  abort: path contains illegal component: /tmp/test
  [10]

  $ cd ..

Test symlink traversal on merge:
--------------------------------

#if symlink

set up symlink hell

  $ mkdir merge-symlink-out
  $ hg init merge-symlink
  $ cd merge-symlink
  $ touch base
  $ hg commit -qAm base
  $ ln -s ../merge-symlink-out a
  $ hg commit -qAm 'symlink a -> ../merge-symlink-out'
  $ hg up -q 0
  $ mkdir a
  $ touch a/poisoned
  $ hg commit -qAm 'file a/poisoned'
  $ hg log -G -T '{rev}: {desc}\n'
  @  2: file a/poisoned
  |
  | o  1: symlink a -> ../merge-symlink-out
  |/
  o  0: base
  

try trivial merge

  $ hg up -qC 1
  $ hg merge 2
  abort: path 'a/poisoned' traverses symbolic link 'a'
  [255]

try rebase onto other revision: cache of audited paths should be discarded,
and the rebase should fail (issue5628)

  $ hg up -qC 2
  $ hg rebase -s 2 -d 1 --config extensions.rebase=
  rebasing 2:e73c21d6b244 tip "file a/poisoned"
  abort: path 'a/poisoned' traverses symbolic link 'a'
  [255]
  $ ls ../merge-symlink-out

  $ cd ..

Test symlink traversal on update:
---------------------------------

  $ mkdir update-symlink-out
  $ hg init update-symlink
  $ cd update-symlink
  $ ln -s ../update-symlink-out a
  $ hg commit -qAm 'symlink a -> ../update-symlink-out'
  $ hg rm a
  $ mkdir a && touch a/b
  $ hg ci -qAm 'file a/b' a/b
  $ hg up -qC 0
  $ hg rm a
  $ mkdir a && touch a/c
  $ hg ci -qAm 'rm a, file a/c'
  $ hg log -G -T '{rev}: {desc}\n'
  @  2: rm a, file a/c
  |
  | o  1: file a/b
  |/
  o  0: symlink a -> ../update-symlink-out
  

try linear update where symlink already exists:

  $ hg up -qC 0
#if rust
  $ hg up 1
  abort: path 'a/b' traverses symbolic link 'a'
  [10]
#else
  $ hg up 1
  abort: path 'a/b' traverses symbolic link 'a'
  [255]
#endif

try linear update including symlinked directory and its content: paths are
audited first by calculateupdates(), where no symlink is created so both
'a' and 'a/b' are taken as good paths. still applyupdates() should fail.

  $ hg up -qC null
#if rust
  $ hg up 1
  abort: path 'a/?' traverses symbolic link 'a' (glob)
  [10]
#else
  $ hg up 1
  abort: path 'a/b' traverses symbolic link 'a'
  [255]
#endif
  $ ls ../update-symlink-out

try branch update replacing directory with symlink, and its content: the
path 'a' is audited as a directory first, which should be audited again as
a symlink.

  $ rm -rf a
  $ hg up -qC 2

#if rust
  $ hg up 1
  abort: path 'a/?' traverses symbolic link 'a' (glob)
  [10]
#else
  $ hg up 1
  abort: path 'a/?' traverses symbolic link 'a' (glob)
  [255]
#endif
  $ ls ../update-symlink-out

Test symlink traversal on update, with a sub directory below the symlink:
--------------------------------------------------------------------------

Writing a file in a sub directory of the symlink requires to create that sub
directory first. It must not be created through the symlink, outside of the
repository.

The `zephir` file keeps `a/pom` from being the last directory to update, which
the Rust code handles on its own.

  $ hg up -qC 0
  $ hg rm a
  $ mkdir -p a/celeste && touch a/celeste/babar
  $ hg ci -qAm 'file a/celeste/babar' a/celeste/babar
  $ hg up -qC 0
  $ hg rm a
  $ mkdir -p a/pom && touch a/pom/flore zephir
  $ hg ci -qAm 'files a/pom/flore and zephir' a/pom/flore zephir
  $ hg log -T '{rev}: {desc}\n' -r '3:'
  3: file a/celeste/babar
  4: files a/pom/flore and zephir

try linear update where symlink already exists:

  $ hg up -qC 0
#if rust
  $ hg up 3
  abort: path 'a/celeste/babar' traverses symbolic link 'a'
  [10]
#else
  $ hg up 3
  abort: path 'a/celeste/babar' traverses symbolic link 'a'
  [255]
#endif
  $ ls ../update-symlink-out

try update from null:

  $ hg up -qC null
#if rust
  $ hg up 4
  abort: path 'a/pom/flore' traverses symbolic link 'a'
  [10]
#else
  $ hg up 4
  abort: path 'a/pom/flore' traverses symbolic link 'a'
  [255]
#endif
  $ ls ../update-symlink-out

  $ cd ..

Tracked names should not be audited against the file system
-----------------------------------------------------------

The store lock is a symlink named `lock` in `.hg/store`.
A tracked directory with the same name is unrelated to it and should not be a
problem.

  $ hg init store-lock-name
  $ cd store-lock-name
  $ mkdir lock
  $ echo babar > lock/elephant
  $ hg add lock/elephant

  $ hg commit -m 'add lock/elephant'

  $ hg files -r tip
  lock/elephant

The same goes for commands that run while the store is locked. A stream clone
locks the store of its source.

  $ hg clone --quiet --stream --noupdate . ../store-lock-name-stream
  abort: path 'lock/elephant' traverses symbolic link 'lock' (known-bad-output !)
  [255]
  $ hg bundle --quiet --all --type none-streamv2 ../store-lock-name.hg
  abort: path 'lock/elephant' traverses symbolic link 'lock' (known-bad-output !)
  [255]

A hook of a commit runs while the store is locked.

  $ echo celeste > lock/elephant
  $ hg commit -m 'cat lock/elephant' \
  >     --config hooks.pretxncommit.cat='hg cat -r 0 lock/elephant'
  babar (missing-correct-output !)
  abort: path 'lock/elephant' traverses symbolic link 'lock' (known-bad-output !)
  transaction abort! (known-bad-output !)
  rollback completed (known-bad-output !)
  abort: pretxncommit.cat hook exited with status 255 (known-bad-output !)
  [40]

  $ echo arthur > lock/elephant
  $ hg commit -m 'archive lock/elephant' \
  >     --config hooks.pretxncommit.archive='hg archive -r 0 ../archive'
  abort: path 'lock/elephant' traverses symbolic link 'lock' (known-bad-output !)
  transaction abort! (known-bad-output !)
  rollback completed (known-bad-output !)
  abort: pretxncommit.archive hook exited with status 255 (known-bad-output !)
  [40]
  $ cat ../archive/lock/elephant
  babar (missing-correct-output !)
  cat: ../archive/lock/elephant: $ENOENT$ (known-bad-output !)
  [1]

  $ cd ..

#endif

  $ hg init utf8-hfs-ignore-clean
  $ cd utf8-hfs-ignore-clean

The UTF-8 encoding of unicode character '（' contains a special byte
(0xef) that changes behavior of `hfs_ignore_clean`, so we end up
exercising a code path that's otherwise not exercised.

  $ f='（'
  $ echo "$f"
  \xef\xbc\x88 (esc)
  $ touch "$f"
  $ hg add "$f"
  $ hg commit -m "add"
  $ echo change > "$f"
  $ hg commit -m "change"
  $ hg update ".^"
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved
