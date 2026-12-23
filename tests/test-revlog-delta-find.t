==========================================================
Test various things around delta computation within revlog
==========================================================

#testcases delta-info-flags flagless

basic setup
-----------

  $ cat << EOF >> $HGRCPATH
  > [debug]
  > revlog.debug-delta=yes
  > [storage]
  > revlog.reuse-external-delta-compression = no
  > EOF

#if delta-info-flags

  $ cat << EOF >> $HGRCPATH
  > [format]
  > use-delta-info-flags=yes
  > EOF

#else

  $ cat << EOF >> $HGRCPATH
  > [format]
  > use-delta-info-flags=no
  > EOF

#endif

  $ hg init base-repo
  $ cd base-repo

create a "large" file

  $ $TESTDIR/seq.py 1000 | $TESTDIR/sha256line.py > my-file.txt
  $ hg add my-file.txt
  $ hg commit -m initial-commit
  DBG-DELTAS: FILELOG:my-file.txt: rev=0: delta-base=0 * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)

Add more change at the end of the file

  $ $TESTDIR/seq.py 1001 1200 | $TESTDIR/sha256line.py >> my-file.txt
  $ hg commit -m "large-change"
  DBG-DELTAS: FILELOG:my-file.txt: rev=1: delta-base=0 * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)

Add small change at the start

  $ hg up 'desc("initial-commit")' --quiet
  $ mv my-file.txt foo
  $ echo "small change at the start" > my-file.txt
  $ cat foo >> my-file.txt
  $ rm foo
  $ hg commit -m "small-change"
  DBG-DELTAS: FILELOG:my-file.txt: rev=2: delta-base=0 * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  created new head


  $ hg log -r 'head()' -T '{node}\n' >> ../base-heads.nodes
  $ hg log -r 'desc("initial-commit")' -T '{node}\n' >> ../initial.node
  $ hg log -r 'desc("small-change")' -T '{node}\n' >> ../small.node
  $ hg log -r 'desc("large-change")' -T '{node}\n' >> ../large.node
  $ cd ..

Check delta find policy and result for merge on commit
======================================================

Check that delta of merge pick best of the two parents
------------------------------------------------------

As we check against both parents, the one with the largest change should
produce the smallest delta and be picked.

  $ hg clone base-repo test-parents --quiet
  $ hg -R test-parents update 'nodefromfile("small.node")' --quiet
  $ hg -R test-parents merge 'nodefromfile("large.node")' --quiet

The delta base is the "large" revision as it produce a smaller delta.

  $ hg -R test-parents commit -m "merge from small change"
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=1 * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)

Check that the behavior tested above can we disabled
----------------------------------------------------

We disable the checking of both parent at the same time. The `small` change,
that produce a less optimal delta, should be picked first as it is "closer" to
the new commit.

  $ hg clone base-repo test-no-parents --quiet
  $ hg -R test-no-parents update 'nodefromfile("small.node")' --quiet
  $ hg -R test-no-parents merge 'nodefromfile("large.node")' --quiet

The delta base is the "large" revision as it produce a smaller delta.

  $ hg -R test-no-parents commit -m "merge from small change" \
  > --config storage.revlog.optimize-delta-parent-choice=no
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 is-cached=0 - search-rounds=1 try-count=1 - delta-type=delta  snap-depth=-1 - p1-chain-length=1 p2-chain-length=1 - duration=*.?????? (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 is-cached=0 - search-rounds=1 try-count=1 - delta-type=delta  snap-depth=-1 - p1-chain-length=1 p2-chain-length=1 - duration=*.?????? (glob) (delta-info-flags !)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)


Check delta-find policy and result when unbundling
==================================================

Build a bundle with all delta built against p1

  $ hg bundle -R test-parents --all --config devel.bundle.delta=p1 all-p1.hg
  4 changesets found

Default policy of trusting delta from the bundle
------------------------------------------------

Keeping the `p1` delta used in the bundle is sub-optimal for storage, but
strusting in-bundle delta is faster to apply.

  $ hg init bundle-default
  $ hg -R bundle-default unbundle all-p1.hg --quiet
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=0: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=1: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=2: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)

(confirm the file revision are in the same order, 2 should be smaller than 1)

  $ hg -R bundle-default debugdata my-file.txt 2 | wc -l
  \s*1001 (re)
  $ hg -R bundle-default debugdata my-file.txt 1 | wc -l
  \s*1200 (re)

explicitly enabled
------------------

Keeping the `p1` delta used in the bundle is sub-optimal for storage, but
strusting in-bundle delta is faster to apply.

  $ hg init bundle-reuse-enabled
  $ hg -R bundle-reuse-enabled unbundle all-p1.hg --quiet \
  > --config storage.revlog.reuse-external-delta-parent=yes
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=0: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=1: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=2: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)

(confirm the file revision are in the same order, 2 should be smaller than 1)

  $ hg -R bundle-reuse-enabled debugdata my-file.txt 2 | wc -l
  \s*1001 (re)
  $ hg -R bundle-reuse-enabled debugdata my-file.txt 1 | wc -l
  \s*1200 (re)

explicitly disabled
-------------------

Not reusing the delta-base from the parent means we the delta will be made
against the "best" parent. (so not the same as the previous two)

  $ hg init bundle-reuse-disabled
  $ hg -R bundle-reuse-disabled unbundle all-p1.hg --quiet \
  > --config storage.revlog.reuse-external-delta-parent=no
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=0: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=1: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=2: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=1 * (glob)

(confirm the file revision are in the same order, 2 should be smaller than 1)

  $ hg -R bundle-reuse-disabled debugdata my-file.txt 2 | wc -l
  \s*1001 (re)
  $ hg -R bundle-reuse-disabled debugdata my-file.txt 1 | wc -l
  \s*1200 (re)


Check the path.*:pulled-delta-reuse-policy option
==========================================

Get a repository with the bad parent picked and a clone ready to pull the merge

  $ cp -aR bundle-reuse-enabled peer-bad-delta
  $ hg clone peer-bad-delta local-pre-pull --rev `cat large.node` --rev `cat small.node` --quiet
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=0: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=1: delta-base=0 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=2: delta-base=0 * (glob)

Check the parent order for the file

  $ hg -R local-pre-pull debugdata my-file.txt 2 | wc -l
  \s*1001 (re)
  $ hg -R local-pre-pull debugdata my-file.txt 1 | wc -l
  \s*1200 (re)

Pull with no value (so the default)
-----------------------------------

default is to reuse the (bad) delta

  $ cp -aR local-pre-pull local-no-value
  $ hg -R local-no-value pull --quiet
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)

Pull with explicitly the default
--------------------------------

default is to reuse the (bad) delta

  $ cp -aR local-pre-pull local-default
  $ hg -R local-default pull --quiet --config 'paths.default:pulled-delta-reuse-policy=default'
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)

Pull with no-reuse
------------------

We don't reuse the base, so we get a better delta

  $ cp -aR local-pre-pull local-no-reuse
  $ hg -R local-no-reuse pull --quiet --config 'paths.default:pulled-delta-reuse-policy=no-reuse'
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=1 * (glob)

Pull with try-base
------------------

We requested to use the (bad) delta

  $ cp -aR local-pre-pull local-try-base
  $ hg -R local-try-base pull --quiet --config 'paths.default:pulled-delta-reuse-policy=try-base'
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)

Case where we force a "bad" delta to be applied
===============================================

We build a very different file content to force a full snapshot

  $ cp -aR peer-bad-delta peer-bad-delta-with-full
  $ cp -aR local-pre-pull local-pre-pull-full
  $ echo '[paths]' >> local-pre-pull-full/.hg/hgrc
  $ echo 'default=../peer-bad-delta-with-full' >> local-pre-pull-full/.hg/hgrc

  $ hg -R peer-bad-delta-with-full update 'desc("merge")' --quiet
  $ ($TESTDIR/seq.py 2000 2100; $TESTDIR/seq.py 500 510; $TESTDIR/seq.py 3000 3050) \
  > | $TESTDIR/sha256line.py > peer-bad-delta-with-full/my-file.txt
  $ hg -R peer-bad-delta-with-full commit -m 'trigger-full'
  DBG-DELTAS: FILELOG:my-file.txt: rev=4: delta-base=4 * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)

Check that "try-base" behavior challenge the delta
--------------------------------------------------

The bundling process creates a delta against the previous revision, however this
is an invalid chain for the client, so it is not considered and we do a full
snapshot again.

  $ cp -aR local-pre-pull-full local-try-base-full
  $ hg -R local-try-base-full pull --quiet \
  > --config 'paths.default:pulled-delta-reuse-policy=try-base'
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=4: delta-base=4 * (glob)

Check that "forced" behavior do not challenge the delta, even if it is full.
---------------------------------------------------------------------------

A full bundle should be accepted as full bundle without recomputation

  $ cp -aR local-pre-pull-full local-forced-full
  $ hg -R local-forced-full pull --quiet \
  > --config 'paths.default:pulled-delta-reuse-policy=forced'
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 * (glob) (flagless !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * (glob) (delta-info-flags !)
  DBG-DELTAS: FILELOG:my-file.txt: rev=4: delta-base=4 is-cached=1 - search-rounds=0 try-count=0 - delta-type=full   snap-depth=0 - * (glob)

Check that "forced" behavior do not challenge the delta, even if it is bad.
---------------------------------------------------------------------------

The client does not challenge anything and applies the bizarre delta directly.

Note: If the bundling process becomes smarter, this test might no longer work
(as the server won't be sending "bad" deltas anymore) and might need something
more subtle to test this behavior.

  $ hg bundle -R peer-bad-delta-with-full --all --config devel.bundle.delta=p1 all-p1.hg
  5 changesets found
  $ cp -aR local-pre-pull-full local-forced-full-p1
  $ hg -R local-forced-full-p1 pull --quiet \
  > --config 'paths.*:pulled-delta-reuse-policy=forced' all-p1.hg
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=2 is-cached=1 *search-rounds=0 try-count=0* (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=4: delta-base=3 is-cached=1 *search-rounds=0 try-count=0* (glob)

Check that running "forced" on a non-general delta repository does not corrupt it
---------------------------------------------------------------------------------

Even if requested to be used, some of the delta in the revlog cannot be stored on a non-general delta repository. We check that the bundle application was correct.

  $ hg init \
  >    --config format.usegeneraldelta=no \
  >    --config format.sparse-revlog=no \
  >    --config format.use-delta-info-flags=no \
  >    local-forced-full-p1-no-gd
  $ hg debugformat -R local-forced-full-p1-no-gd generaldelta
  format-variant                 repo
  generaldelta:                    no
  $ hg -R local-forced-full-p1-no-gd pull --quiet local-pre-pull-full \
  >    --config debug.revlog.debug-delta=no
  $ hg -R local-forced-full-p1-no-gd pull --quiet \
  > --config 'paths.*:pulled-delta-reuse-policy=forced' all-p1.hg
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: CHANGELOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: MANIFESTLOG: * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=3: delta-base=0 * - search-rounds=1 try-count=1 * (glob)
  DBG-DELTAS: FILELOG:my-file.txt: rev=4: delta-base=4 * - search-rounds=1 try-count=1 * (glob)
  $ hg -R local-forced-full-p1-no-gd verify
  checking changesets
  checking manifests
  crosschecking files in changesets and manifests
  checking files
  checking dirstate
  checked 5 changesets with 5 changes to 1 files

#if delta-info-flags

Folding a delta over an empty delta
===================================

A revision identical to its delta base is stored as an empty delta.

When folding a new delta down its delta chain, such an empty delta never
increase the size of the resulting delta and should always "folded" over. The
base of the empty delta is as good is always a better pick that its identical
"delta child".

(We make sure the file is large enough for the revlog not to be inlined as
`debug-delta-find` is not working on inline revlog where this test is written.
This could be relaxed in the 7.3 branch)

Initial setup
-------------

  $ hg init --config format.revlog-compression=none fold-empty
  $ cd fold-empty
  $ cat << EOF >> .hg/hgrc
  > [format]
  > revlog-compression=none
  > [debug]
  > revlog.debug-delta=no
  > EOF

Create a large base
(10K lines of "base")

  $ "$PYTHON" -c "open('f', 'wb').write(b''.join(b'line %d base\n' % i for i in range(10000)))"
  $ hg add f
  $ hg commit -qm base


Add a child with some change content

(1K lines of "one"; 9K lines of "base")

  $ "$PYTHON" -c "open('f', 'wb').write(b''.join(b'line %d %s\n' % (i, b'one' if i < 1000 else b'base') for i in range(10000)))"
  $ hg commit -qm one

Add a child with some other change content

(9.5K lines of "base"; 500 lines of "two")

  $ hg update -q 'desc(base)'
  $ "$PYTHON" -c "open('f', 'wb').write(b''.join(b'line %d %s\n' % (i, b'base' if i < 9500 else b'two') for i in range(10000)))"
  $ hg commit -qm two

(9.5K lines of "base"; 400 lines of "two"; 100 lines of "three")

  $ "$PYTHON" -c "open('f', 'wb').write(b''.join(b'line %d %s\n' % (i, b'base' if i < 9500 else (b'two' if i < 9900 else b'three')) for i in range(10000)))"
  $ hg commit -qm three

Add a merge keeping the content of the first parent, so we have a new revision
(different parents), but the same content as p1 ("two"), leading to an empty delta.

(9.5K lines of "base"; 400 lines of "two"; 100 lines of "three")

  $ hg merge -q --tool :local 'desc(one)'
  $ hg commit -qm merge

Create a file with different content again
That would fold well through the merge parent.

(9.5K lines of "base"; 300 lines of "two"; 200 lines of "four")

  $ "$PYTHON" -c "open('f', 'wb').write(b''.join(b'line %d %s\n' % (i, b'base' if i < 9500 else (b'two' if i < 9800 else b'four')) for i in range(10000)))"
  $ hg commit -qm four

  $ hg log -G -T '{rev} {desc}\n'
  @  5 four
  |
  o    4 merge
  |\
  | o  3 three
  | |
  | o  2 two
  | |
  o |  1 one
  |/
  o  0 base
  
  $ hg diff --from 'desc("one")' --to 'desc("merge")' --stat
   f |  3000 ++++++++++++++++++++++++++++++++++----------------------------------
   1 files changed, 1500 insertions(+), 1500 deletions(-)
  $ hg diff --from 'desc("two")' --to 'desc("merge")' --stat
   f |  200 +++++++++++++++++++++++++++++++++++-----------------------------------
   1 files changed, 100 insertions(+), 100 deletions(-)
  $ hg diff --from 'desc("three")' --to 'desc("merge")' --stat

  $ hg diff --from 'desc("merge")' --to 'desc("four")' --stat
   f |  400 +++++++++++++++++++++++++++++++++++-----------------------------------
   1 files changed, 200 insertions(+), 200 deletions(-)
  $ hg diff --from 'desc("three")' --to 'desc("four")' --stat
   f |  400 +++++++++++++++++++++++++++++++++++-----------------------------------
   1 files changed, 200 insertions(+), 200 deletions(-)
  $ hg diff --from 'desc("two")' --to 'desc("four")' --stat
   f |  400 +++++++++++++++++++++++++++++++++++-----------------------------------
   1 files changed, 200 insertions(+), 200 deletions(-)


Look a the resulting delta chain

BROKEN: debugdeltachain get handed a chain with empty delta stripped so it display bad data)

  $ hg debugdeltachain --size-info f -T 'rev: {rev} p1: {ifeq(p1, "-1", " ", p1)} p2: {ifeq(p2, "-1", " ", p2)} base:{ifeq(prevrev, "-1", " ", prevrev)}  chain-length: {chainlen} type: {pad(deltatype, 8)} size: {uncompsize}\n'
  rev: 0 p1:   p2:   base:   chain-length: 1 type: base     size: 148890
  rev: 1 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 147890
  rev: 2 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 148390
  rev: 3 p1: 2 p2:   base:2  chain-length: 3 type: p1       size: 148590
  rev: 4 p1: 3 p2: 1 base:2  chain-length: 3 type: p1       size: 148590 (known-bad-output !)
  rev: 4 p1: 3 p2: 1 base:3  chain-length: 3 type: skip1    size: 0 (missing-correct-output !)
  rev: 5 p1: 4 p2:   base:2  chain-length: 3 type: other    size: 148590

NOTE: raw index print doesn't have the problem

  $ hg debug-revlog-index f --debug -T 'rev: {rev} p1: {ifeq(p1_rev, "-1", " ", p1_rev)} p2: {ifeq(p2_rev, "-1", " ", p2_rev)} base:{ifeq(delta_base, "-1", " ", delta_base)}  size: {chunk_size}\n'
  rev: 0 p1:   p2:   base:0  size: 148891
  rev: 1 p1: 0 p2:   base:0  size: 12902
  rev: 2 p1: 0 p2:   base:0  size: 7012
  rev: 3 p1: 2 p2:   base:2  size: 1612
  rev: 4 p1: 3 p2: 1 base:3  size: 0
  rev: 5 p1: 4 p2:   base:2  size: 3012


Let's inspect how the search unfold for the merge child.

  $ hg debug-delta-find f 4 --source p1
  DBG-DELTAS-SEARCH: SEARCH rev=4 (cached=3)
  DBG-DELTAS-SEARCH: ROUND #1 - 1 candidates - cached-delta
  DBG-DELTAS-SEARCH:   CANDIDATE: rev=3
  DBG-DELTAS-SEARCH:     type=p1
  DBG-DELTAS-SEARCH:     size=1612
  DBG-DELTAS-SEARCH:     base=2
  DBG-DELTAS-SEARCH:     uncompressed-delta-size=0
  DBG-DELTAS-SEARCH:     delta-search-time=* (glob)
  DBG-DELTAS-SEARCH:     DELTA: length=0 (GOOD)
  DBG-DELTAS: FILELOG:f:   rev=4: delta-base=3 is-cached=1 - search-rounds=1 try-count=1 - delta-type=delta  snap-depth=-1 - p1-chain-length=2 p2-chain-length=1 - duration=*.?????? (glob)
  $ hg debug-delta-find f 5 --source p1
  DBG-DELTAS-SEARCH: SEARCH rev=5 (cached=4)
  DBG-DELTAS-SEARCH: ROUND #1 - 1 candidates - cached-delta
  DBG-DELTAS-SEARCH:   CANDIDATE: rev=4
  DBG-DELTAS-SEARCH:     type=p1
  DBG-DELTAS-SEARCH:     size=0
  DBG-DELTAS-SEARCH:     base=3
  DBG-DELTAS-SEARCH:     uncompressed-delta-size=3012
  DBG-DELTAS-SEARCH:     optimized-delta-base=2
  DBG-DELTAS-SEARCH:       delta-size=3012
  DBG-DELTAS-SEARCH:     delta-search-time=* (glob)
  DBG-DELTAS-SEARCH:     DELTA: length=3012 (GOOD)
  DBG-DELTAS: FILELOG:f:   rev=5: delta-base=2 is-cached=0 - search-rounds=1 try-count=1 - delta-type=delta  snap-depth=-1 - p1-chain-length=3 p2-chain-length=-1 - duration=*.?????? (glob)

recompute all delta
-------------------

  $ hg debugupgraderepo -o re-delta-all --quiet --run --no-backup
  upgrade will perform the following actions:
  
  requirements
     preserved: delta-info-revlog, * (glob)
  
  optimisations: re-delta-all
  
  processed revlogs:
    - all-filelogs
    - changelog
    - manifest
  


Look a the post-update delta tree

BROKEN: debugdeltachain get handed a chain with empty delta stripped so it display bad data)

  $ hg debugdeltachain --size-info f -T 'rev: {rev} p1: {ifeq(p1, "-1", " ", p1)} p2: {ifeq(p2, "-1", " ", p2)} base:{ifeq(prevrev, "-1", " ", prevrev)}  chain-length: {chainlen} type: {pad(deltatype, 8)} size: {uncompsize}\n'
  rev: 0 p1:   p2:   base:   chain-length: 1 type: base     size: 148890
  rev: 1 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 147890
  rev: 2 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 148390
  rev: 3 p1: 2 p2:   base:2  chain-length: 3 type: p1       size: 148590
  rev: 4 p1: 3 p2: 1 base:2  chain-length: 3 type: p1       size: 148590 (known-bad-output !)
  rev: 4 p1: 3 p2: 1 base:3  chain-length: 3 type: skip1    size: 0 (missing-correct-output !)
  rev: 5 p1: 4 p2:   base:2  chain-length: 3 type: other    size: 148590

NOTE: raw index print doesn't have the problem

  $ hg debug-revlog-index f --debug -T 'rev: {rev} p1: {ifeq(p1_rev, "-1", " ", p1_rev)} p2: {ifeq(p2_rev, "-1", " ", p2_rev)} base:{ifeq(delta_base, "-1", " ", delta_base)}  size: {chunk_size}\n'
  rev: 0 p1:   p2:   base:0  size: 148891
  rev: 1 p1: 0 p2:   base:0  size: 12902
  rev: 2 p1: 0 p2:   base:0  size: 7012
  rev: 3 p1: 2 p2:   base:2  size: 1612
  rev: 4 p1: 3 p2: 1 base:3  size: 0
  rev: 5 p1: 4 p2:   base:2  size: 3012


From ubundle
------------

We should skip over the empty delta too.

  $ hg log -T '{node}' --rev 'desc("three")' > ../three-node.txt
  $ hg log -T '{node}' --rev 'desc("one")' > ../one-node.txt
  $ hg bundle --type v1 --exact --rev 'desc("merge")::' ../fold-empty.hg
  2 changesets found

  $ cd ..
  $ hg clone --config format.revlog-compression=none  --config debug.revlog.debug-delta=no \
  >     fold-empty other-empty --rev `cat one-node.txt` --rev `cat three-node.txt` \
  >     --quiet


  $ cd other-empty
  $ cat << EOF >> .hg/hgrc
  > [format]
  > revlog-compression=none
  > [debug]
  > revlog.debug-delta=no
  > EOF
  $ hg unbundle ../fold-empty.hg --quiet

Look a the post-unbundle delta tree

BROKEN: debugdeltachain get handed a chain with empty delta stripped so it display bad data)

  $ hg debugdeltachain --size-info f -T 'rev: {rev} p1: {ifeq(p1, "-1", " ", p1)} p2: {ifeq(p2, "-1", " ", p2)} base:{ifeq(prevrev, "-1", " ", prevrev)}  chain-length: {chainlen} type: {pad(deltatype, 8)} size: {uncompsize}\n'
  rev: 0 p1:   p2:   base:   chain-length: 1 type: base     size: 148890
  rev: 1 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 147890
  rev: 2 p1: 0 p2:   base:0  chain-length: 2 type: p1       size: 148390
  rev: 3 p1: 2 p2:   base:2  chain-length: 3 type: p1       size: 148590
  rev: 4 p1: 3 p2: 1 base:2  chain-length: 3 type: p1       size: 148590 (known-bad-output !)
  rev: 4 p1: 3 p2: 1 base:3  chain-length: 3 type: skip1    size: 0 (missing-correct-output !)
  rev: 5 p1: 4 p2:   base:2  chain-length: 3 type: other    size: 148590

NOTE: raw index print doesn't have the problem

  $ hg debug-revlog-index f --debug -T 'rev: {rev} p1: {ifeq(p1_rev, "-1", " ", p1_rev)} p2: {ifeq(p2_rev, "-1", " ", p2_rev)} base:{ifeq(delta_base, "-1", " ", delta_base)}  size: {chunk_size}\n'
  rev: 0 p1:   p2:   base:0  size: 148891
  rev: 1 p1: 0 p2:   base:0  size: 12902
  rev: 2 p1: 0 p2:   base:0  size: 7012
  rev: 3 p1: 2 p2:   base:2  size: 1612
  rev: 4 p1: 3 p2: 1 base:3  size: 0
  rev: 5 p1: 4 p2:   base:2  size: 3012

  $ cd ..


#endif
