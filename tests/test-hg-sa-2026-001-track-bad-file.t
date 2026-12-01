======================================
Check attack vector for HG-SA-2026-001
======================================

This test check various attack vector to exploit a repository with malicious
changesets storing content for `.hg/hgrc`.

While the data-schema cannot prevent the crafting of such malicious changesets,
Mercurial should prevent their exploitation.

The `hg archive` code provides an attack vector for this (HG-SA-2026-001)

We run this test case with various format variant as their tend to use
different code path. This list should be extended whenever new significant
variant are added.

#testcases storeless prev-delta general-delta sparse-delta compzstd dirstate-v2 fileindex

  $ FORMAT=$TESTCASE

  $ cat << EOF >> $HGRCPATH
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


Try attack within the working copy with update
----------------------------------------------

attack through update while another hgrc exist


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

