#require symlink

===============================================================
Test updating to a malicious manifest writing through a symlink
===============================================================

This test verifies that Mercurial properly catches a "write through symlink"
attack when updating to a maliciously crafted manifest attempting to do so.

The test use pre-built repository with such content for testing.

Right now, it is possible to built cases hitting a race window where such
update would be possible. This test is being built to reproduce the current
vulnerability and make sure it is patched and won't come back.

The actual repro is not part of the test yet.

To focus on the "update" part of the problem, we focus on what happens once we
have a repository locally.  A typical exploit of an update vulnerability would
typically be performed with a `hg clone` or a `hg pull -u`, but this part is
out of scope of the tests.  We will keep simple and focus on the update once
the repository has been cloned already.

Each main case below has its own section, with its own repository. Each update
variant then runs in its own copy of that repository, so that no variant has to
deal with the working copy left by another one.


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

Single threaded update
----------------------

The single threaded version is simpler than the "Python worker" since it
execute the code sequentially it has "less" oppportunity to race itself, and
running all the logic in the same process avoid potentially cache invalidation
issue. The sequential run was not affected by the issue that prompted this
test. However it seems useful to test it regarless to make sure all variants
behave the same and to catch potential regression in the future.

  $ cp -R symlink-write symlink-write-sequential
  $ cd symlink-write-sequential

(rust use a different return code so we need this if. to divergence should eventually be fixed.
#if rust
  $ hg update 0 --config worker.enabled=no
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [10]
#else
  $ hg update 0 --config worker.enabled=no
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
parallelized otherwise).

The update should still detect and refuse to "write through symlink".

  $ cp -R symlink-write symlink-write-parallel
  $ cd symlink-write-parallel

#if rust
  $ hg update 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [10]
#else
  $ hg update 0 \
  >     --config worker.numcpus=2 \
  >     --config devel.update.force-worker=yes
  abort: path 'dir_or_link/hgrc' traverses symbolic link 'dir_or_link'
  [255]
#endif

The repository configuration should not be overwritten:

  $ cat .hg/hgrc
  # everything is fine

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

Single threaded update
----------------------

  $ cp -R nested-new nested-new-sequential
  $ cd nested-new-sequential

#if rust
  $ hg update 0 --config worker.enabled=no
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [10]
#else
  $ hg update 0 --config worker.enabled=no
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif

No repository configuration should be created:

  $ f --type .hg/hgrc
  .hg/hgrc: file not found
  $ hg config hooks.pre-status
  [1]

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

Single threaded update
----------------------

  $ cp -R nested-existing nested-existing-sequential
  $ cd nested-existing-sequential

#if rust
  $ hg update 0 --config worker.enabled=no
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [10]
#else
  $ hg update 0 --config worker.enabled=no
  abort: path 'first/hgrc' traverses symbolic link 'first'
  [255]
#endif

The repository configuration should not be replaced:

  $ f --type .hg/hgrc
  .hg/hgrc: file
  $ cat .hg/hgrc
  # everything is fine

  $ cd ..
