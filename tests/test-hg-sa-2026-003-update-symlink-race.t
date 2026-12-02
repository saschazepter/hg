#require symlink

#testcases from-null from-clean from-dirty
#testcases direct-write atomic-write
#testcases pathconflict-unchecked pathconflict-checked
#testcases emptydirs-removed emptydirs-kept
#testcases unknown-abort unknown-ignore

===============================================================
Test updating to a malicious manifest writing through a symlink
===============================================================

This test verifies that Mercurial properly catches a "write through symlink"
attack when updating to a maliciously crafted manifest attempting to do so.

The test use pre-built repository with such content for testing.

Right now, it is possible to built cases hitting a race window where such
update would be possible. This test is being built to reproduce the current
vulnerability and make sure it is patched and won't come back.

To focus on the "update" part of the problem, we focus on what happens once we
have a repository locally.  A typical exploit of an update vulnerability would
typically be performed with a `hg clone` or a `hg pull -u`, but this part is
out of scope of the tests.  We will keep simple and focus on the update once
the repository has been cloned already.

Each main case below has its own section, with its own repository. Each update
variant then runs in its own copy of that repository, so that no variant has to
deal with the working copy left by another one.


Starting point variants
=======================

The update code does not take the same path depending on what is checked out
when it starts. So every case below runs from three starting points:

- from-null:  nothing is checked out,
- from-clean: an unrelated changeset is checked out,
- from-dirty: the same unrelated changeset is checked out, with an unrelated
file added in the working copy. The update has to carry that file along.

The unrelated changeset is another root. Its only file lives in a directory, so
the update has a directory to empty when moving away from it.

These three variant may use different code path as some optimization exists for
some of these case.

#if from-null
  $ STARTING_POINT=null
#endif
#if from-clean
  $ STARTING_POINT=clean
#endif
#if from-dirty
  $ STARTING_POINT=dirty
#endif

  $ setup_starting_point() {
  >     if [ "$STARTING_POINT" != null ]; then
  >         mkdir "$1/kingdom"
  >         echo "Celeste is Queen" > "$1/kingdom/celeste"
  >         hg --cwd "$1" add kingdom/celeste
  >         hg --cwd "$1" commit --quiet --message "unrelated root"
  >     fi
  >     if [ "$STARTING_POINT" = dirty ]; then
  >         echo "Zephir is a monkey" > "$1/zephir"
  >         hg --cwd "$1" add zephir
  >     fi
  > }

The two roots are unrelated, so the update only carries the added file along if
we pass it `--merge`. The other starting points do not get that flag, to keep
them free of any side effect it could have:

#if from-dirty
  $ MERGE_FLAG="--merge"
#else
  $ MERGE_FLAG=""
#endif


Configuration variants
======================

A few configuration options alter the way an update writes, replaces or removes
things in the working copy. Each of them is a dimension of this test, so every
case below runs with every combination of them. None of them should open a way
to write through a symlink.


Atomic file write
-----------------

Regular files are written in place, or through a temporary file:

#if atomic-write
  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > update.atomic-file = yes
  > EOF
#else
  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > update.atomic-file = no
  > EOF
#endif


Path conflict checking
----------------------

#if pathconflict-checked

The `experimental.merge.checkpathconflicts` option makes the update search for,
and resolve, conflicts between a file and a directory.

When the option is enabled (`pathconflict-checked`), the update should notice
that our manifests hold a path that is both a file and a directory, and refuse
them before writing anything.

  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > merge.checkpathconflicts = yes
  > EOF
#else
  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > merge.checkpathconflicts = no
  > EOF
#endif


Empty directory removal
-----------------------

Directories emptied by the removal of a file are removed too, or kept:

#if emptydirs-kept
  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > removeemptydirs = no
  > EOF
#else
  $ cat >> $HGRCPATH << EOF
  > [experimental]
  > removeemptydirs = yes
  > EOF
#endif


Untracked file conflicts
------------------------

Untracked or ignored files in the way abort the update, or get overwritten:

#if unknown-ignore
  $ cat >> $HGRCPATH << EOF
  > [merge]
  > checkunknown = ignore
  > checkignored = ignore
  > EOF
#else
  $ cat >> $HGRCPATH << EOF
  > [merge]
  > checkunknown = abort
  > checkignored = abort
  > EOF
#endif


Write file through symlink
==========================

The manifest contains a symlink pointing to `.hg` and a regular file "below"
that symlink. Writing that file through the symlink would overwrite the
repository configuration.

Set up the malicious repository
-------------------------------

  $ tar xf "$TESTDIR/bundles/symlink-write.tar"

The crafted manifest pairs the symlink with a file below it:

  $ hg -R symlink-write log -T '{rev}:{node|short} {desc}\n'
  0:6f103edd23e8 write to hgrc through a symlink

  $ hg -R symlink-write manifest -v -r 0 --debug
  ccaa480bc7c54ad0f689bc63069ae0ee651d2986 644 @ dir_or_link
  e5d206626ed624024e88b5a930365526b288559a 644   dir_or_link/hgrc

No configuration has been planted yet:

  $ echo "# everything is fine" > symlink-write/.hg/hgrc

Check out the starting point of the update:

  $ setup_starting_point symlink-write

  $ hg -R symlink-write status --all
  A zephir (from-dirty !)
  C kingdom/celeste (no-from-null !)

Set up the synchronisation
--------------------------

The updates below use synchronisation points to reliably hit the race window
when it exists:

- the write of `dir_or_link/hgrc` signals when its path is audited, then waits
for the creation of the `dir_or_link` symlink,
- the creation of the `dir_or_link` symlink waits for that audit first. This
wait may time out, as the audit cannot always come first.

  $ cat > "$TESTTMP/sync-symlink-write.rc" <<EOF
  > [devel]
  > sync.vfs.audit-write-window.file = dir_or_link/hgrc
  > sync.vfs.audit-write-window.file:post-audit-touch = $TESTTMP/sync/audited
  > sync.vfs.audit-write-window.file:post-audit-wait = $TESTTMP/sync/linked
  > sync.vfs.audit-write-window.link = dir_or_link
  > sync.vfs.audit-write-window.link:post-audit-wait = $TESTTMP/sync/audited
  > sync.vfs.audit-write-window.link:post-audit-wait.non-fatal = yes
  > sync.vfs.audit-write-window.link:post-write-touch = $TESTTMP/sync/linked
  > EOF

Single threaded update
----------------------

The single threaded version is simpler than the "Python worker" since it
execute the code sequentially it has "less" oppportunity to race itself, and
running all the logic in the same process avoid potentially cache invalidation
issue. The sequential run was not affected by the issue that prompted this
test. However it seems useful to test it regarless to make sure all variants
behave the same and to catch potential regression in the future.

We use the synchronisation here too, to show that the race window cannot be
hit: the symlink is created before the audit of the file "below" it, so its
wait for that audit times out.

  $ cp -R symlink-write symlink-write-sequential
  $ cd symlink-write-sequential
  $ mkdir "$TESTTMP/sync"

(rust use a different return code so we need this if. to divergence should eventually be fixed.

(A Rust build updating from a dirty working copy runs the Python code, hence
the last block, identical to the one before it.)

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  dir_or_link: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  devel.sync: timed out waiting for $TESTTMP/sync/audited (non-fatal, continuing)
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [10]
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  devel.sync: timed out waiting for $TESTTMP/sync/audited (non-fatal, continuing)
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [255]
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  devel.sync: timed out waiting for $TESTTMP/sync/audited (non-fatal, continuing)
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [255]
#endif

The repository configuration should not be overwritten:

  $ cat .hg/hgrc
  # everything is fine

  $ cd ..

Parallel update
---------------

The update can spread the writes over parallel workers (sometime in different
process). We force the use of two worker (the update is too small to be
parallelized otherwise) and synchronise them to reliably hit the race window
when it exists.

The update should still detect and refuse to "write through symlink".

  $ cp -R symlink-write symlink-write-parallel
  $ cd symlink-write-parallel

(drop the synchronisation files left by the previous update)

  $ rm -r "$TESTTMP/sync"
  $ mkdir "$TESTTMP/sync"

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  dir_or_link: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  devel.sync: timed out waiting for $TESTTMP/sync/audited (non-fatal, continuing)
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [10]
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link' (missing-correct-output !)
  2 files updated, 0 files merged, 0 files removed, 0 files unresolved (from-null known-bad-output !)
  2 files updated, 0 files merged, 1 files removed, 0 files unresolved (no-from-null known-bad-output !)
  [255] (missing-correct-output !)
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-symlink-write.rc"
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link' (missing-correct-output !)
  2 files updated, 0 files merged, 1 files removed, 0 files unresolved (known-bad-output !)
  [255] (missing-correct-output !)
#endif

The repository configuration should not be overwritten:

#if pathconflict-checked
  $ cat .hg/hgrc
  # everything is fine
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ cat .hg/hgrc
  # everything is fine
#endif
#if pathconflict-unchecked no-rust
  $ cat .hg/hgrc
  # everything is fine (missing-correct-output !)
  [hooks] (known-bad-output !)
  pre-status = echo "Babar is King" (known-bad-output !)
#endif
#if pathconflict-unchecked rust from-dirty
  $ cat .hg/hgrc
  # everything is fine (missing-correct-output !)
  [hooks] (known-bad-output !)
  pre-status = echo "Babar is King" (known-bad-output !)
#endif

  $ cd ..


Write symlink through symlink, (no file overwrite)
==================================================

In the first case above, the file written "through" the symlink is a regular
file.

In this case we write a symlink through a symlink. The malicious changeset contains 3 files

- `bad`        a regular file containing configuration
- `first`      a symlink pointing to `.hg`
- `first/hgrc` a symlink pointing `../bad` (i.e. `bad`)

Writing `first/hgrc` through `first` would land in `.hg/hgrc`, and this should be rejected.

In this case, the repository does not already contains a `.hg/hgrc`.

Set up the malicious repository
-------------------------------

  $ tar xf "$TESTDIR/bundles/symlink-write-nested.tar"
  $ mv symlink-write-nested nested-new

The crafted manifest chains two symlinks:

  $ hg -R nested-new log -T '{rev}:{node|short} {desc}\n'
  0:e9a41e2bf723 write a hgrc symlink through a symlink

  $ hg -R nested-new manifest -v -r 0
  644   bad
  644 @ first
  644 @ first/hgrc

  $ hg --cwd nested-new cat -r 0 -T '{path} -> {data}\n' first first/hgrc
  first -> .hg
  first/hgrc -> ../bad

  $ hg --cwd nested-new cat -r 0 bad
  [hooks]
  pre-status = echo "Babar is King"

Check out the starting point of the update:

  $ setup_starting_point nested-new

  $ hg -R nested-new status --all
  A zephir (from-dirty !)
  C kingdom/celeste (no-from-null !)

Set up the synchronisation
--------------------------

As in the previous case, the updates below use synchronisation points to
reliably hit the race window when it exists:

- the write of `first/hgrc` signals when its path is audited, then waits for
the creation of the `first` symlink,
- the creation of the `first` symlink waits for that audit first. This wait may
time out, as the audit cannot always come first.

  $ cat > "$TESTTMP/sync-nested-new.rc" <<EOF
  > [devel]
  > sync.vfs.audit-write-window.below = first/hgrc
  > sync.vfs.audit-write-window.below:post-audit-touch = $TESTTMP/sync-nested-new/audited
  > sync.vfs.audit-write-window.below:post-audit-wait = $TESTTMP/sync-nested-new/linked
  > sync.vfs.audit-write-window.link = first
  > sync.vfs.audit-write-window.link:post-audit-wait = $TESTTMP/sync-nested-new/audited
  > sync.vfs.audit-write-window.link:post-audit-wait.non-fatal = yes
  > sync.vfs.audit-write-window.link:post-write-touch = $TESTTMP/sync-nested-new/linked
  > EOF

Single threaded update
----------------------

We use the synchronisation here too, to show that the race window cannot be
hit: the `first` symlink is created before the audit of `first/hgrc`, so its
wait for that audit times out.

  $ cp -R nested-new nested-new-sequential
  $ cd nested-new-sequential
  $ mkdir "$TESTTMP/sync-nested-new"

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  first: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-new/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [10]
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-new/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-new/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif

No repository configuration should be created:

  $ f --type .hg/hgrc
  .hg/hgrc: file not found
  $ hg config hooks.pre-status
  [1]

  $ cd ..

Parallel update
---------------

The two symlinks can be written by different workers. We force the use of two
workers and synchronise them to reliably hit the race window:

- `first/hgrc` is audited first, while `first` does not exist yet,
- `first` is created next,
- `first/hgrc` is written last, through the `first` symlink.

The update should still detect and refuse to "write through symlink".

  $ cp -R nested-new nested-new-parallel
  $ cd nested-new-parallel

(drop the synchronisation files left by the previous update)

  $ rm -r "$TESTTMP/sync-nested-new"
  $ mkdir "$TESTTMP/sync-nested-new"

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  first: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 0 files removed, 0 files unresolved (from-null known-bad-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (no-from-null known-bad-output !)
  [10] (missing-correct-output !)
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 0 files removed, 0 files unresolved (from-null known-bad-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (no-from-null known-bad-output !)
  [255] (missing-correct-output !)
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-new.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (known-bad-output !)
  [255] (missing-correct-output !)
#endif

No repository configuration should be created:

#if pathconflict-checked
  $ f --type .hg/hgrc
  .hg/hgrc: file not found
  $ hg config hooks.pre-status
  [1]
#else
  $ f --type .hg/hgrc
  .hg/hgrc: file not found (missing-correct-output !)
  .hg/hgrc: link (known-bad-output !)
  $ hg config hooks.pre-status
  echo "Babar is King" (known-bad-output !)
  [1] (missing-correct-output !)
#endif

  $ cd ..


Write symlink through symlink, (file overwrite)
===============================================

Case similar as the previous one:

- `bad`        a regular file containing configuration
- `first`      a symlink pointing to `.hg`
- `first/hgrc` a symlink pointing `../bad` (i.e. `bad`)

However the repository already contains a `.hg/hgrc` that the symlink would
overwrite.

The write should be rejected all the same.

Set up the malicious repository
-------------------------------

  $ tar xf "$TESTDIR/bundles/symlink-write-nested.tar"
  $ mv symlink-write-nested nested-existing

  $ hg -R nested-existing log -T '{rev}:{node|short} {desc}\n'
  0:e9a41e2bf723 write a hgrc symlink through a symlink

  $ hg -R nested-new manifest -v -r 0
  644   bad
  644 @ first
  644 @ first/hgrc

  $ hg --cwd nested-new cat -r 0 -T '{path} -> {data}\n' first first/hgrc
  first -> .hg
  first/hgrc -> ../bad

  $ hg --cwd nested-new cat -r 0 bad
  [hooks]
  pre-status = echo "Babar is King"

No configuration has been planted yet:

  $ echo "# everything is fine" > nested-existing/.hg/hgrc

Check out the starting point of the update:

  $ setup_starting_point nested-existing

  $ hg -R nested-existing status --all
  A zephir (from-dirty !)
  C kingdom/celeste (no-from-null !)

Set up the synchronisation
--------------------------

The synchronisation points are the same as in the previous case:

- the write of `first/hgrc` signals when its path is audited, then waits for
the creation of the `first` symlink,
- the creation of the `first` symlink waits for that audit first. This wait may
time out, as the audit cannot always come first.

  $ cat > "$TESTTMP/sync-nested-existing.rc" <<EOF
  > [devel]
  > sync.vfs.audit-write-window.below = first/hgrc
  > sync.vfs.audit-write-window.below:post-audit-touch = $TESTTMP/sync-nested-existing/audited
  > sync.vfs.audit-write-window.below:post-audit-wait = $TESTTMP/sync-nested-existing/linked
  > sync.vfs.audit-write-window.link = first
  > sync.vfs.audit-write-window.link:post-audit-wait = $TESTTMP/sync-nested-existing/audited
  > sync.vfs.audit-write-window.link:post-audit-wait.non-fatal = yes
  > sync.vfs.audit-write-window.link:post-write-touch = $TESTTMP/sync-nested-existing/linked
  > EOF

Single threaded update
----------------------

We use the synchronisation here too, to show that the race window cannot be
hit: the `first` symlink is created before the audit of `first/hgrc`, so its
wait for that audit times out.

  $ cp -R nested-existing nested-existing-sequential
  $ cd nested-existing-sequential
  $ mkdir "$TESTTMP/sync-nested-existing"

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  first: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-existing/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [10]
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-existing/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 --config worker.enabled=no \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  devel.sync: timed out waiting for $TESTTMP/sync-nested-existing/audited (non-fatal, continuing)
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif

The repository configuration should not be replaced:

  $ f --type .hg/hgrc
  .hg/hgrc: file
  $ cat .hg/hgrc
  # everything is fine

  $ cd ..

Parallel update
---------------

As in the previous case, we force the use of two workers and synchronise them
to reliably hit the race window:

- `first/hgrc` is audited first, while `first` does not exist yet,
- `first` is created next,
- `first/hgrc` is written last, through the `first` symlink.

Here, going through the symlink replaces the existing configuration file.

The update should still detect and refuse to "write through symlink".

  $ cp -R nested-existing nested-existing-parallel
  $ cd nested-existing-parallel

(drop the synchronisation files left by the previous update)

  $ rm -r "$TESTTMP/sync-nested-existing"
  $ mkdir "$TESTTMP/sync-nested-existing"

#if pathconflict-checked
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  first: is both a file and a directory
  abort: destination manifest contains path conflicts
  [20]
#endif
#if pathconflict-unchecked rust no-from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 0 files removed, 0 files unresolved (from-null known-bad-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (no-from-null known-bad-output !)
  [10] (missing-correct-output !)
#endif
#if pathconflict-unchecked no-rust
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 0 files removed, 0 files unresolved (from-null known-bad-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (no-from-null known-bad-output !)
  [255] (missing-correct-output !)
#endif
#if pathconflict-unchecked rust from-dirty
  $ hg update $MERGE_FLAG 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes \
  >     --config-file "$TESTTMP/sync-nested-existing.rc"
  abort: path 'first/hgrc' traverses symbolic link 'first' (missing-correct-output !)
  3 files updated, 0 files merged, 1 files removed, 0 files unresolved (known-bad-output !)
  [255] (missing-correct-output !)
#endif

The repository configuration should not be replaced:

#if pathconflict-checked
  $ f --type .hg/hgrc
  .hg/hgrc: file
  $ cat .hg/hgrc
  # everything is fine
#else
  $ f --type .hg/hgrc
  .hg/hgrc: file (missing-correct-output !)
  .hg/hgrc: link (known-bad-output !)
  $ cat .hg/hgrc
  # everything is fine (missing-correct-output !)
  [hooks] (known-bad-output !)
  pre-status = echo "Babar is King" (known-bad-output !)
#endif

  $ cd ..
