===========================================================
Test merge and graft that rename a subdirectory to the root
===========================================================

This should not result in invalid path.


Test grafting a change that moves an entire directory to the repository root.
Directory-rename inference concludes that the directory moved to become
the root. If there was an extra added file along with the rename,
this used to produce an invalid manifest path with a leading slash such as "/b".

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

Grafting this commit succeeds now.
It used to fail because it detects a rename into root, which caused an
invalid path to be constructed.

An in-memory graft:

  $ hg graft -r 1 --to 2
  grafting 1:* "move dir to repo root" (glob)
  $ node=$(hg log -r tip -T '{node}')
  $ output=$(hg debugdata -c "$node")
  $ echo "$output"
  509b18bc67293bbb42640faba34d3bb77e108c35
  test
  0 0 source:806ba3e535390b959d5ae44049d3ce15c5a96354
  a
  b
  dir/a
  dir/b
  
  move dir to repo root
  $ manifest=$(printf "%s" "$output" | head -n 1)
  $ hg debugdata -m "$manifest"
  a\x0013646ce7810e88ee066393649a6843f76d408cf7 (esc)
  b\x001e88685f5ddec574a34c70af492f95b6debc8741 (esc)

^Well-formed manifest^ (used to be corrupted due to rename into root)

  $ hg update "$node"
  2 files updated, 0 files merged, 2 files removed, 0 files unresolved

"hg graft" also works:

  $ hg up -C 2
  2 files updated, 0 files merged, 2 files removed, 0 files unresolved
  $ hg graft -r 1
  grafting 1:* "move dir to repo root" (glob)


hg verify should not complains
------------------------------

  $ hg verify
  checking changesets
  checking manifests
  crosschecking files in changesets and manifests
  checking files
  checking dirstate
  checked 5 changesets with 5 changes to 4 files

  $ cd ..

Reproduce the same scenario with "hg merge" instead of graft.
Merge works too.

  $ hg init renametoroot-merge
  $ cd renametoroot-merge
  $ mkdir dir
  $ echo a > dir/a
  $ hg ci -qAm base
  $ hg mv -q dir/a a
  $ hg ci -qm 'move dir to repo root'
  $ hg up -q 0
  $ echo b > dir/b
  $ hg ci -qAm 'add dir/b'
  $ hg merge 1
  2 files updated, 0 files merged, 1 files removed, 0 files unresolved
  (branch merge, don't forget to commit)

  $ cd ..
