===========================================================
Test merge and graft that rename a subdirectory to the root
===========================================================

This should not result in invalid path.


Test grafting a change that moves an entire directory to the repository root.
Directory-rename inference concludes that the directory moved to become
the root. If there's an extra added file along with the rename,
this produces an invalid manifest path with a leading slash such as "/b".

  $ cat >> $HGRCPATH <<EOF
  > [experimental]
  > copytrace = on
  > EOF

Set up a repo where "dir/" is moved to the repository root on one branch, and a
new file is added inside "dir/" on another branch.  Grafting the move onto the
branch with the new file makes directory-rename inference try to move the new
file to the root.

  $ hg init renametoroot
  $ cd renametoroot
  $ mkdir dir
  $ echo a > dir/a
  $ hg ci -qAm base
  $ hg mv -q dir/a a
  $ hg ci -qm 'move dir to repo root'
  $ hg up -q 0
  $ echo b > dir/b
  $ hg ci -qAm 'add dir/b'

Grafting this commit fails in various ways.

An in-memory graft succeeds, creating a corrupted commit:

  $ hg graft -r 1 --to 2
  grafting 1:* "move dir to repo root" (glob)
  abort: path contains illegal component: /b
  [10]
