=============================================================
Check scenario that could poison cache with corrupted content
=============================================================

This test file is covering HG-SA-2026-002

Incoming content is not validated by default: a changegroup may store a
revision whose content does not match its node. Reading such a revision later
must catch the mismatch.

As incoming content might be cached in memory, the validation status of such
cached content must be correct. Cached non-validated content must be validated
when read with validation later.

Since `e5f96573f1ed`, a rawtext computed without validation (as happens for a
delta base during `addgroup`) is cached as validated. A later read that asks
for validation then trusts the cache and skips the hash check, so the corrupt
content is returned -- and checked out -- as if it were genuine.

This test covers known scenario that exploits this faulty state in the revlog
cache to bypass Mercurial validation at checkout.

Overall exploit principle:
==========================

Installing a Poisoned the cache
-------------------------------

It is possible to craft a bundle containing a changeset BAD with a faulty
manifest whose content will be cached in memory as is during unbundling and
later accessed in the same process (e.g. hooks, update, …) without proper
validation.

To do so, the BAD manifest need another changeset, TRIGGER, later in the
bundle, with a manifest whose processing triggers non-validated access to the
faulty manifest storing it in the cache.

The two main ways to trigger such non-validated access are:

A) The manifest of BAD is used at the delta-base of TRIGGER's manifest. And it
will be retrieved to compute the full text of TRIGGER's manifest.

B) The manifest of BAD is the last candidate base fully read when computing a
valid delta-encoding for TRIGGER's manifest.


This test file use an `hg unbundle` to exercice this code-path as it is
simpler. More complexe opration that lead to applying a bundle from the outside
are the most obvious vector (hg clone, etc)


Putting the poisoned cache to use
---------------------------------

Here a couple of example of operation that could reuse this poisoned cache.

If the BAD manifest is wrongly cached as "validated, any later read requesting
"validated" content will return the tampered content as is. Breaking integrity
validation for various class of operation.

Checkout: updating the working copy (unbundle -u, pull -u, clone) would use the
tampered manifest and write the wrong files from disk.

Hooks: hooks checking the content of a revision could operate on the tampered
manifest, affecting the revision they see.

Setup
=====

We build one bad bundle per known poisoning code path:

- A.  used as delta base
- B1. Delta search triggered by a full text
- B2. Delta search triggered by a delta

In each case, we have the BAD changeset that should change content of file `a`
from `a0` to `world`, but actually keep it pinned to `a0` in its bundle
content.

The TRIGGER changeset come later in the bundle but on another branch so an
`unbundle -u` updates to BAD.

  $ cat > replace.py <<EOF
  > # replace.py OLD NEW
  > #
  > # Splice one node id into a bundle: replace the single occurrence of the
  > # 40-char hex node OLD with NEW
  > # The changegroup then stores a manifest whose content no longer matches
  > # the node it is filed under.
  > 
  > import sys
  > 
  > src, dst, old, new = sys.argv[1:]
  > with open(src, 'rb') as f:
  >     data = f.read()
  > assert data.count(old.encode()) == 1, data.count(old.encode())
  > 
  > open(dst, 'wb').write(data.replace(old.encode(), new.encode()))
  > EOF
  $ cat > display_a.py <<EOF
  > # A pretxnchangegroup hook that inspect content:
  > #
  > # For each incoming changeset it prints the content of file "a".
  > #
  > # If the manifest cache get poisoned, it would read and trusts the forged
  > # content. It should detect the invalid content instead.
  > 
  > def hook(ui, repo, node=None, **kwargs):
  >     for rev in repo.revs(b'%s:', node):
  >         ctx = repo[rev]
  >         if b'a' in ctx:
  >             ui.write(b'%s: a = %s' % (ctx.description(), ctx[b'a'].data()))
  > EOF


Case A
------

Restoring delta:

TRIGGER drops all of BAD but one file, so it is tiny (the delta search skips
the large candidate bases) yet its delta against BAD is not a full replacement,
so rebuilding TRIGGER decodes BAD's full text.

  $ hg init src-a
  $ cd src-a

Write a large amount of file to get a large manifest
  $ "$PYTHON" -c "[open('f%d' % i, 'w').write('%d\\n' % i) for i in range(60)]"
  $ echo a0 > a
  $ hg commit -qAm X

update just one file in "BAD"

  $ echo world > a
  $ hg commit -qm BAD

Remove almost everything but still touch something in TRIGGER

  $ hg branch -q other
  $ "$PYTHON" -c "import os; [os.remove('f%d' % i) for i in range(1, 60)]"
  $ rm a
  $ hg commit -qAm TRIGGER
  $ cd ..


Create a bundle, forcing delta against previous revision.
(use non compression to simplify our tampering)

  $ hg -R src-a bundle -q --all -t 'none-v2;cg.version=03' a.hg \
  >   --config devel.bundle.delta=prev

Tamper the bundle to change BAD manifest content.

  $ AY=`hg -R src-a manifest --debug -r 1 | grep ' a$' | cut -c1-40`
  $ AX=`hg -R src-a manifest --debug -r 0 | grep ' a$' | cut -c1-40`
  $ "$PYTHON" replace.py a.hg bad-a.hg $AY $AX

Case B1
-------

Full-text bundle:

TRIGGER is sent as full text, so the receiver re-deltas it and reads BAD (its
p1) as a candidate base.

Write a large amount of file to get a large manifest

  $ hg init src-b1
  $ cd src-b1
  $ "$PYTHON" -c "[open('f%d' % i, 'w').write('%d\\n' % i) for i in range(10, 60)]"
  $ echo a0 > a

Modify things in BAD, with enough modification to prevent any delta folding

  $ hg commit -qAm X
  $ "$PYTHON" -c "[open('f%d' % i, 'w').write('y%d\\n' % i) for i in range(10, 60)]"
  $ echo world > a
  $ hg commit -qm BAD

Introduce small change for TRIGGER so that it delta well against BAD

  $ hg branch -q other
  $ echo a2 > a
  $ echo z > f10
  $ hg commit -qm TRIGGER
  $ cd ..

Create a bundle, forcing storage of full snapshot.
(use non compression to simplify our tampering)


  $ hg -R src-b1 bundle -q -a -t 'none-v2;cg.version=03' b1.hg \
  >   --config devel.bundle.delta=full

Tamper the bundle to change BAD manifest content.

  $ AY=`hg -R src-b1 manifest --debug -r 1 | grep ' a$' | cut -c1-40`
  $ AX=`hg -R src-b1 manifest --debug -r 0 | grep ' a$' | cut -c1-40`
  $ "$PYTHON" replace.py b1.hg bad-b1.hg $AY $AX

Case B2
-------

Delta bundle:

another changeset V lets TRIGGER's manifest be a delta against V.

But that delta is not great, so is still read as a candidate base here.

  $ hg init src-b2

First changeset with a lot of file

  $ cd src-b2
  $ "$PYTHON" -c "[open('f%d' % i, 'w').write('%d\\n' % i) for i in range(10, 60)]"
  $ echo a0 > a
  $ hg commit -qAm X

BAD changeset with all file different, is does a full snapshot

  $ "$PYTHON" -c "[open('f%d' % i, 'w').write('y%d\\n' % i) for i in range(10, 60)]"
  $ echo world > a
  $ hg commit -qm BAD

V changeset with few change

  $ hg update -q 'desc("X")'
  $ hg branch -q unrelated
  $ echo vvv > a
  $ echo v > f10
  $ hg commit -qm V

TRIGGER changeset that would delta well against BAD

  $ hg update -q 'desc("BAD")'
  $ hg branch -q other
  $ echo a2 > a
  $ echo z > f10
  $ hg commit -qm TRIGGER
  $ cd ..

Create a bundle, forcing delta against previous revision.
(use non compression to simplify our tampering)

  $ hg -R src-b2 bundle -q -a -t 'none-v2;cg.version=03' b2.hg \
  >   --config devel.bundle.delta=prev

  $ AY=`hg -R src-b2 manifest --debug -r 1 | grep ' a$' | cut -c1-40`
  $ AX=`hg -R src-b2 manifest --debug -r 0 | grep ' a$' | cut -c1-40`
  $ "$PYTHON" replace.py b2.hg bad-b2.hg $AY $AX

Exploit-vector: checkout
========================

`unbundle -u` updates to BAD.

Reading BAD's manifest for the checkout requests a validated text.

Trigger let that manifest to be cached. using it for actual purpose should
check its hash.


CURRENTLY: That re-check does not happen on the pure-Python and C stores: the
cached text is flagged as already validated, so the forged `a0` is written to
the working copy.

The Rust store drops the cache at the transaction boundary, so the cache
poisoning does not survive long enough to be used by an update operation in the
common case.

Case A
------

  $ hg init dst-co-a
  $ hg -R dst-co-a unbundle -q -u bad-a.hg 2>&1 || true
  abort: abort: corrupted revlog, hash check failed for revision 1 (rust !)
  abort: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  $ hg -R dst-co-a log -r . -T '{rev}:{desc}\n'
  1:BAD (no-rust known-bad-output !)
  -1: (rust !)
  -1: (no-rust missing-correct-output !)
  $ test -f dst-co-a/a && cat dst-co-a/a || echo 'not written'
  a0 (no-rust known-bad-output !)
  not written (rust !)
  not written (no-rust missing-correct-output !)

Case B1
-------

  $ hg init dst-co-b1
  $ hg -R dst-co-b1 unbundle -q -u bad-b1.hg 2>&1 || true
  abort: abort: corrupted revlog, hash check failed for revision 1 (rust !)
  abort: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  $ hg -R dst-co-b1 log -r . -T '{rev}:{desc}\n'
  1:BAD (no-rust known-bad-output !)
  -1: (rust !)
  -1: (no-rust missing-correct-output !)
  $ test -f dst-co-b1/a && cat dst-co-b1/a || echo 'not written'
  a0 (no-rust known-bad-output !)
  not written (rust !)
  not written (no-rust missing-correct-output !)

Case B2
-------

  $ hg init dst-co-b2
  $ hg -R dst-co-b2 unbundle -q -u bad-b2.hg 2>&1 || true
  abort: abort: corrupted revlog, hash check failed for revision 1 (rust !)
  abort: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  $ hg -R dst-co-b2 log -r . -T '{rev}:{desc}\n'
  1:BAD (no-rust known-bad-output !)
  -1: (rust !)
  -1: (no-rust missing-correct-output !)
  $ test -f dst-co-b2/a && cat dst-co-b2/a || echo 'not written'
  a0 (no-rust known-bad-output !)
  not written (rust !)
  not written (no-rust missing-correct-output !)

Exploit-vector: hooks
=====================

A `pretxnchangegroup` hook that inspects the incoming content reads BAD's
manifest while TRIGGER's cached text is still live.

The tampered content should be validated and rejected.

CURRENTLY: That re-check does not happen, so the hook is handed the forged `a0`
as genuine and the transaction commits. A and B1 fill the cache on every
backend;

In the B2 case, the Rust variant compute the new delta without going the full
content so cache poisoning is happening.

Case A
------

  $ hg clone -q -r 0 src-a dst-hook-a
  $ hg -R dst-hook-a unbundle -q bad-a.hg \
  >   --config hooks.pretxnchangegroup.display_a=python:$TESTTMP/display_a.py:hook 2>&1 || true
  BAD: a = a0 (known-bad-output !)
  error: pretxnchangegroup.display_a hook raised an exception: integrity check failed on 00manifest:1 (missing-correct-output !)
  transaction abort! (missing-correct-output !)
  rollback completed (missing-correct-output !)
  abort: integrity check failed on 00manifest:1 (missing-correct-output !)
  $ hg -R dst-hook-a log -T '{rev}:{desc}\n'
  2:TRIGGER (known-bad-output !)
  1:BAD (known-bad-output !)
  0:X

Case B1
-------

  $ hg clone -q -r 0 src-b1 dst-hook-b1
  $ hg -R dst-hook-b1 unbundle -q bad-b1.hg \
  >   --config hooks.pretxnchangegroup.display_a=python:$TESTTMP/display_a.py:hook 2>&1 || true
  BAD: a = a0 (known-bad-output !)
  TRIGGER: a = a2 (known-bad-output !)
  error: pretxnchangegroup.display_a hook raised an exception: integrity check failed on 00manifest:1 (missing-correct-output !)
  transaction abort! (missing-correct-output !)
  rollback completed (missing-correct-output !)
  abort: integrity check failed on 00manifest:1 (missing-correct-output !)
  $ hg -R dst-hook-b1 log -T '{rev}:{desc}\n'
  2:TRIGGER (known-bad-output !)
  1:BAD (known-bad-output !)
  0:X

Case B2
-------

  $ hg clone -q -r 0 src-b2 dst-hook-b2
  $ hg -R dst-hook-b2 unbundle -q bad-b2.hg \
  >   --config hooks.pretxnchangegroup.display_a=python:$TESTTMP/display_a.py:hook 2>&1 || true
  BAD: a = a0 (no-rust known-bad-output !)
  V: a = vvv (no-rust known-bad-output !)
  TRIGGER: a = a2 (no-rust known-bad-output !)
  error: pretxnchangegroup.display_a hook raised an exception: integrity check failed on 00manifest:1 (rust !)
  transaction abort! (rust !)
  rollback completed (rust !)
  abort: integrity check failed on 00manifest:1 (rust !)
  error: pretxnchangegroup.display_a hook raised an exception: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  transaction abort! (no-rust missing-correct-output !)
  rollback completed (no-rust missing-correct-output !)
  abort: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  $ hg -R dst-hook-b2 log -T '{rev}:{desc}\n'
  3:TRIGGER (no-rust known-bad-output !)
  2:V (no-rust known-bad-output !)
  1:BAD (no-rust known-bad-output !)
  0:X


#if serve

Exploit-vector: clone bundle
============================

A clone bundle is fetched from a server-advertised URL, often plain HTTP from a
mirror, so a tampered bundle can be delivered even when the server is honest.

This is testing a scenario where `hg clone` applies a tampered bundle and then
updates to BAD automatically.

The tampered manifest should be detected and rejected at update time.


CURRENTLY this is not the case unless Rust is used.


Setup clone bundle
------------------

For simplicity we test only one of variant covered above. The Case B1 source
and bundle: `src-b1` is served honestly, and its tampered full-text bundle
`bad-b1.hg` is advertised as the clone bundle over plain HTTP.

  $ cat >> src-b1/.hg/hgrc <<EOF
  > [extensions]
  > clonebundles =
  > EOF
  $ cat > src-b1/.hg/clonebundles.manifest <<EOF
  > http://localhost:$HGPORT1/bad-b1.hg
  > EOF
  $ hg serve -R src-b1 -d -p $HGPORT --pid-file hg.pid
  $ cat hg.pid >> $DAEMON_PIDS
  $ "$PYTHON" "$TESTDIR/dumbhttp.py" -p $HGPORT1 --pid http.pid
  $ cat http.pid >> $DAEMON_PIDS


The pristine server is pointing use toward a tampered bundle unknownly.

  $ hg clone http://localhost:$HGPORT client 2>&1 || true
  applying clone bundle from http://localhost:$HGPORT1/bad-b1.hg
  adding changesets
  adding manifests
  adding file changes
  added 3 changesets with 104 changes to 51 files
  finished applying clone bundle
  searching for changes
  no changes found
  3 local changesets published
  updating to branch default
  51 files updated, 0 files merged, 0 files removed, 0 files unresolved (no-rust known-bad-output !)
  abort: abort: corrupted revlog, hash check failed for revision 1 (rust !)
  abort: integrity check failed on 00manifest:1 (no-rust missing-correct-output !)
  $ hg -R client log -r . -T '{rev}:{desc}\n' 2>&1 || true
  1:BAD (no-rust known-bad-output !)
  -1: (rust !)
  -1: (no-rust missing-correct-output !)
  $ test -f client/a && cat client/a || echo 'not written'
  a0 (no-rust known-bad-output !)
  not written (rust !)
  not written (no-rust missing-correct-output !)

#endif
