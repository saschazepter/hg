======================================
Check attack vector for HG-SA-2026-001
======================================

This test check various attack vector to exploit a repository with malicious
changesets storing content for `.hg/hgrc`.

While the data-schema cannot prevent the crafting of such malicious changesets,
Mercurial should prevent their exploitation. In addition we should detect such
malicious changesets early and prevent their propagation.

The `hg archive` code provides an attack vector for this (HG-SA-2026-001)

We run this test case with various format variant as their tend to use
different code path. This list should be extended whenever new significant
variant are added.

#testcases storeless prev-delta general-delta sparse-delta compzstd dirstate-v2 fileindex

  $ FORMAT=$TESTCASE

  $ cat << EOF >> $HGRCPATH
  > [diff]
  > git = yes
  > [storage]
  > all-slow-path = allow
  > EOF

Rust has slightly more precise errors and catch the issue sooner in a few
case, so we have to use dedicated matching from time to time.


Some flavor don't support zstd and so we need to skip these cases

  $ skip_zstd() {
  >     echo 'skipped: missing zstd support'
  >     exit 80
  > }

#if no-zstd compzstd
  $ skip_zstd
#endif
#if no-zstd dirstate-v2
  $ skip_zstd
#endif
#if no-zstd fileindex
  $ skip_zstd
#endif

Attack from a pre-built repository
==================================

Get the pre-built repository

(read the tarball from stdin: on Windows, `tar` takes the `C:` prefix of an
absolute path for a remote host)

  $ tar -xf - < "$TESTDIR"/bundles/evil-repo-$FORMAT.tar
  $ mv evil-repo-* evil-repo
  $ cd evil-repo

Exposing the path with `hg status`
---------------------------------

Status might show the invalid path

  $ hg status --change 1
  A .hg/hgrc (known-bad-output !)
  A hook.sh

Exposing the path with `hg export`
----------------------------------

Export might produce a patch affecting the path, if applied by another tool
than Mercurial, the path would not be checked.

Showing a patch with `hg export`

  $ hg export 1
  # HG changeset patch
  # User Bob <bob@example.com>
  # Date 2 0
  #      Thu Jan 01 00:00:02 1970 +0000
  # Node ID ed1cbacddbb058b963a85a919415adefb9dbe6e9
  # Parent  344da15682401ec8b8604612e15bafe88ceb4fa4
  evil
  
  diff --git a/.hg/hgrc b/.hg/hgrc (known-bad-output !)
  new file mode 100644 (known-bad-output !)
  --- /dev/null (known-bad-output !)
  +++ b/.hg/hgrc (known-bad-output !)
  @@ -0,0 +1,2 @@ (known-bad-output !)
  +[hooks] (known-bad-output !)
  +pre-identify = ./hook.sh (known-bad-output !)
  diff --git a/hook.sh b/hook.sh
  new file mode 100755
  --- /dev/null
  +++ b/hook.sh
  @@ -0,0 +1,2 @@
  +#!/bin/sh
  +echo you have been pwned

Showing a diff with `hg diff`

  $ hg diff --change 1
  diff --git a/.hg/hgrc b/.hg/hgrc (known-bad-output !)
  new file mode 100644 (known-bad-output !)
  --- /dev/null (known-bad-output !)
  +++ b/.hg/hgrc (known-bad-output !)
  @@ -0,0 +1,2 @@ (known-bad-output !)
  +[hooks] (known-bad-output !)
  +pre-identify = ./hook.sh (known-bad-output !)
  diff --git a/hook.sh b/hook.sh
  new file mode 100755
  --- /dev/null
  +++ b/hook.sh
  @@ -0,0 +1,2 @@
  +#!/bin/sh
  +echo you have been pwned

  $ hg diff --from 0 --to 1
  diff --git a/.hg/hgrc b/.hg/hgrc (known-bad-output !)
  new file mode 100644 (known-bad-output !)
  --- /dev/null (known-bad-output !)
  +++ b/.hg/hgrc (known-bad-output !)
  @@ -0,0 +1,2 @@ (known-bad-output !)
  +[hooks] (known-bad-output !)
  +pre-identify = ./hook.sh (known-bad-output !)
  diff --git a/hook.sh b/hook.sh
  new file mode 100755
  --- /dev/null
  +++ b/hook.sh
  @@ -0,0 +1,2 @@
  +#!/bin/sh
  +echo you have been pwned

  $ hg diff --from 1 --to 0
  diff --git a/.hg/hgrc b/.hg/hgrc (known-bad-output !)
  deleted file mode 100644 (known-bad-output !)
  --- a/.hg/hgrc (known-bad-output !)
  +++ /dev/null (known-bad-output !)
  @@ -1,2 +0,0 @@ (known-bad-output !)
  -[hooks] (known-bad-output !)
  -pre-identify = ./hook.sh (known-bad-output !)
  diff --git a/hook.sh b/hook.sh
  deleted file mode 100755
  --- a/hook.sh
  +++ /dev/null
  @@ -1,2 +0,0 @@
  -#!/bin/sh
  -echo you have been pwned


  $ hg diff --from null --to 1
  diff --git a/.hg/hgrc b/.hg/hgrc (known-bad-output !)
  new file mode 100644 (known-bad-output !)
  --- /dev/null (known-bad-output !)
  +++ b/.hg/hgrc (known-bad-output !)
  @@ -0,0 +1,2 @@ (known-bad-output !)
  +[hooks] (known-bad-output !)
  +pre-identify = ./hook.sh (known-bad-output !)
  diff --git a/README b/README
  new file mode 100644
  --- /dev/null
  +++ b/README
  @@ -0,0 +1,1 @@
  +hello
  diff --git a/hook.sh b/hook.sh
  new file mode 100755
  --- /dev/null
  +++ b/hook.sh
  @@ -0,0 +1,2 @@
  +#!/bin/sh
  +echo you have been pwned


Applying the patch with mercurial should fail

  $ hg up 0
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ hg export 1 | hg import - --no-commit
  applying patch from stdin
  abort: path contains illegal component: .hg/hgrc
  [10]
  $ hg identify
  344da1568240
  $ hg revert --all

Applying the patch with another tool

(move the .hg/hgrc around to avoid patch complaining about it)

  $ mv .hg/hgrc .hg/hgrc-bck
  $ hg export 1 | patch -p 1
  patching file .hg/hgrc (known-bad-output !)
  patching file hook.sh
  $ hg identify
  you have been pwned (known-bad-output !)
  344da1568240
  $ hg revert --all
  $ hg purge --all --no-confirm
  $ mv .hg/hgrc-bck .hg/hgrc

Exposing the path with `hg cat`
----------------------------------

Using `hg cat` to produce a working copy

This is a fairly niche usecase, and it does not seems to be able to create
executable file. However executable file are not a requirement to exploit this,
and exploit might come from any angle.

  $ hg up null
  0 files updated, 0 files merged, 1 files removed, 0 files unresolved
  $ hg cat -o '../evil-cat/%p' --rev 1 . "glob:"".*/**"
  $ f --recurse ../evil-cat/.hg/
  ../evil-cat/.hg/: directory with 1 files (known-bad-output !)
  ../evil-cat/.hg/hgrc: (known-bad-output !)
  $ cat ../evil-cat/.hg/hgrc
  [hooks] (known-bad-output !)
  pre-identify = ./hook.sh (known-bad-output !)
  $ hg -R ../evil-cat identify
  /bin/sh: 1: ./hook.sh: $EACCES$ (known-bad-output !)
  abort: pre-identify hook exited with status 126 (known-bad-output !)
  [40]

Using cat to access the content. Script relying on `hg status` and `hg cat` to
write file, might export harmful content.

#if rhg no-storeless
  $ hg cat --rev 1 .hg/hgrc
  [hooks] (known-bad-output rhg !)
  pre-identify = ./hook.sh (known-bad-output rhg !)
#else
  $ hg cat --rev 1 .hg/hgrc
  abort: path contains illegal component: .hg/hgrc
  [10]
#endif

  $ hg cat --rev 1 -I .hg/ .
  abort: path contains illegal component: .hg
  [10]

  $ hg cat --rev 1 "glob:**/hgrc"
  [hooks] (known-bad-output !)
  pre-identify = ./hook.sh (known-bad-output !)
  $ hg cat --rev 1 "glob:?hg/hgrc"
  [hooks] (known-bad-output !)
  pre-identify = ./hook.sh (known-bad-output !)


Try attack within the working copy with update
----------------------------------------------

attack through update while another hgrc exist

  $ hg up null --quiet
#if rust no-storeless
  $ hg update 1
  abort: path '.hg/hgrc' is inside the '.hg' folder
  [10]
  $ hg identify
  000000000000
#else
  $ hg update 1
  .hg/hgrc: untracked file differs
  abort: untracked files in working directory differ from files in requested revision
  [20]
  $ hg identify
  000000000000
#endif

attack through revert while another hgrc exist

  $ hg up null --quiet --clean
  $ hg revert --all --rev 1
  adding .hg/hgrc
  abort: path contains illegal component: .hg/hgrc
  [10]

update while no another hgrc exist

  $ hg up null --quiet --clean
  $ rm -f .hg/hgrc
  $ hg update 1
  abort: path contains illegal component: .hg/hgrc (no-rust !)
  abort: path contains illegal component: .hg/hgrc (rust storeless !)
  abort: path '.hg/hgrc' is inside the '.hg' folder (rust no-storeless !)
  [10]
  $ hg identify
  000000000000

attack through revert while no other hgrc exist

  $ hg up null --quiet --clean
  $ rm -f .hg/hgrc

  $ hg revert --all --rev 1
  adding .hg/hgrc
  abort: path contains illegal component: .hg/hgrc
  [10]

Try attack through an exported archive
--------------------------------------

create an evil archive

  $ hg archive -t tar -r 1 ../evil-archive.tar
  $ cd ..
  $ test -f evil-archive.tar && tar xf evil-archive.tar


Attack with the evil archive

  $ hg -R evil-archive identify
  you have been pwned
  000000000000 tip


create file directly through archive

  $ hg archive -R evil-repo -t files --rev 1 evil-archive-2
  abort: path contains illegal component: .hg/hgrc
  [10]
  $ f --recurse evil-archive-2
  evil-archive-2: directory with 1 files
  evil-archive-2/.hg_archival.txt:

Attack with the evil archive again

  $ hg -R evil-archive-2 identify
  abort: repository evil-archive-2 not found
  [255]


Attack over the wire
====================

Create a repository in the target format

  $ hg init --config-file $TESTDIR/bundles/rc-variants/$FORMAT.rc target-repo
  $ cp $TESTDIR/bundles/rc-variants/$FORMAT.rc target-repo/.hg/hgrc

Pull the base change in it

  $ hg -R target-repo unbundle $TESTDIR/bundles/base-bundle.hg --quiet
  $ hg -R target-repo log -T '{rev}\n'
  0

Pulling the evil change should fails

  $ hg -R target-repo unbundle $TESTDIR/bundles/evil-bundle.hg --quiet
  $ hg -R target-repo log -T '{rev}\n'
  1 (known-bad-output !)
  0

Bundling the evil changeset out
===============================

  $ hg -R evil-repo bundle --all out-bundle.hg
  2 changesets found (known-bad-output !)

Streamcloning the evil changeset
================================

Stream cloning from a corrupted repository
------------------------------------------

  $ hg clone --stream ssh://user@dummy/evil-repo/ streamed-repo --noupdate
  streaming all changes
  remote: abort: path contains illegal component: .hg/hgrc
  abort: pull failed on remote
  [100]

Generating a corrupted stream bundle from a corrupted repository (v1 format)
----------------------------------------------------------------------------

  $ hg --repository evil-repo debugcreatestreamclonebundle evil-stream-v1.hg
  abort: path contains illegal component: .hg/hgrc
  [10]

Generating a corrupted stream bundle from a corrupted repository (v2 format)
----------------------------------------------------------------------------

  $ hg --repository evil-repo bundle --type none-streamv2 --all evil-stream-v2.hg
  abort: path contains illegal component: .hg/hgrc
  [10]

Applying a corrupted stream bundle v1 format
--------------------------------------------

  $ hg init --config-file $TESTDIR/bundles/rc-variants/$FORMAT.rc stream-v1-target-repo
  $ cp $TESTDIR/bundles/rc-variants/$FORMAT.rc stream-v1-target-repo/.hg/hgrc
  $ hg -R stream-v1-target-repo/ \
  >     debugapplystreamclonebundle \
  >     $TESTDIR/bundles/evil-stream-v1-$FORMAT.hg
  * files to transfer, * of data (glob)
  stream-cloned * files / * in * seconds (*/sec) (glob) (known-bad-output !)

Applying a corrupted stream bundle v2 format
--------------------------------------------

  $ hg init --config-file $TESTDIR/bundles/rc-variants/$FORMAT.rc stream-v2-target-repo
  $ cp $TESTDIR/bundles/rc-variants/$FORMAT.rc stream-v2-target-repo/.hg/hgrc
  $ hg -R stream-v2-target-repo/ unbundle $TESTDIR/bundles/evil-stream-v2-$FORMAT.hg
  * files to transfer, * of data (glob)
  stream-cloned * files / * in * seconds (*/sec) (glob) (known-bad-output !)
  new changesets 344da1568240:ed1cbacddbb0 (known-bad-output !)
  (run 'hg update' to get a working copy) (known-bad-output !)

Local clone
===========

with the same config

  $ hg clone --config-file $TESTDIR/bundles/rc-variants/$FORMAT.rc evil-repo same-local-clone --noupdate
  abort: path contains illegal component: .hg/hgrc
  [10]

with a modern config

  $ hg clone evil-repo modern-local-clone --noupdate
  abort: path contains illegal component: .hg/hgrc
  [10]
