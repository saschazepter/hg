==========================================================================
Test potential config injestion through malformated hgsub (HG-SA-2026-004)
==========================================================================


A subrepository source read from an untrusted .hgsub must not be able to inject
configuration into the .hg/hgrc that Mercurial writes when it creates the
subrepository on demand

Such creation may happens not only during update, but through other command too
(for example while serving 'hg cat' in a bare clone).

CURRENTLY: Some of this operation are currently allowing arbitrary code execution.

In the same way, a `hg clone` or `hg share` command from a path containing new
line should not be able to inject configuration in the resulting repository.

CURRENTLY hg clone and hg share allow for that.

Setup
=====

  $ hg init sub
  $ echo s > sub/s
  $ hg -R sub commit -qAm s
  $ hg init src
  $ cd src
  $ echo hi > README
  $ hg commit -qAm init

The source has indented continuation lines, which the config parser used for
.hgsub folds into the value with embedded newlines.

(Create the commit with 'import --bypass' so that no subrepository is ever
opened while building it.)

  $ cat > ../evil.patch <<EOF
  > # HG changeset patch
  > # User Rataxes
  > # Date 1796086439 -3600
  > # Parent $(hg log -r tip -T '{node}\n')
  > add subrepo
  > 
  > diff --git a/.hgsub b/.hgsub
  > new file mode 100644
  > --- /dev/null
  > +++ b/.hgsub
  > @@ -0,0 +1,5 @@
  > +sub = /nonexistent
  > + [extensions]
  > + logtoprocess =
  > + [logtoprocess]
  > + extension = touch \$TESTTMP/pwned
  > diff --git a/.hgsubstate b/.hgsubstate
  > new file mode 100644
  > --- /dev/null
  > +++ b/.hgsubstate
  > @@ -0,0 +1,1 @@
  > +$(hg -R ../sub log -r tip -T '{node}') sub
  > EOF
  $ hg import -q --bypass ../evil.patch
  $ cd ..


Creating the repository through `hg update`
===========================================

updating the clone create the subrepository

  $ hg clone -q -U src updated
  $ cd updated

First update
------------

  $ hg update #1
  cloning subrepo sub from /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  abort: repository /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned not found (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255]

Is sub repo here? (after update #1)

  $ ls -1
  README
  sub (known-bad-output !)
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after update #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

Second update
-------------

  $ hg update #2
  cloning subrepo sub from /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  abort: repository /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned not found (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255]

Is sub repo here? (after update #2)
  $ ls -1
  README
  sub (known-bad-output !)
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after update #2)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

  $ cd ..


Creating the repository through `hg cat --rev X`
================================================

Read commands in a bare clone create the subrepository on demand.

  $ hg clone -q -U src bare
  $ cd bare

First cat use
-------------

  $ hg cat -r tip -- absent-file #1
  absent-file: no such file in rev 9cecc527812f (known-bad-output !)
  skipping missing subrepository: sub (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)
  [1]

Did the sub repo appeared? (after cat #1)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after cat #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

Second cat use
--------------

  $ hg cat -r tip -- absent-file #2
  absent-file: no such file in rev 9cecc527812f (known-bad-output !)
  skipping missing subrepository: sub (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)
  [1]

Is sub repo here? (after cat #2)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after cat #2)
  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

  $ cd ..



Creating the repository through `hg archive --rev X`
====================================================

  $ hg clone -q -U src bare-archive-plain
  $ cd bare-archive-plain

First archive run
-----------------

  $ hg archive -r tip ../out #1

Is sub repo here? (after archive #1)

  $ ls -1
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after archive #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

Second archive run
------------------

  $ hg archive -r tip ../out #2

Is sub repo here? (after archive #2)

  $ ls -1
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after archive #2)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

  $ cd ..


Creating the repository through `hg archive -S --rev X`
=======================================================

  $ hg clone -q -U src bare-archive-S
  $ cd bare-archive-S

First archive run
-----------------

  $ hg archive -S -r tip ../out #1
  cloning subrepo sub from /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  abort: repository /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned not found (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255]

Is sub repo here? (after archive -S #1)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after archive -S #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

Second archive run
------------------

  $ hg archive -S -r tip ../out #2
  cloning subrepo sub from /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  abort: repository /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned not found (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255]

Is sub repo here? (after archive -S #2)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  abort: repository sub not found
  [255]
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [1]

Did we run arbitrary code? (after archive -S #2)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  [1]
  $ rm -f $TESTTMP/pwned

  $ cd ..


Creating the repository through `hg log -p --rev X`
===================================================

  $ hg clone -q -U src bare-log-p
  $ cd bare-log-p

First log use
-------------

  $ hg log -p -r tip -T '{desc}\n' #1
  add subrepo (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsub (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsub	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,5 @@ (known-bad-output !)
  +sub = /nonexistent (known-bad-output !)
  + [extensions] (known-bad-output !)
  + logtoprocess = (known-bad-output !)
  + [logtoprocess] (known-bad-output !)
  + extension = touch $TESTTMP/pwned (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsubstate (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsubstate	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,1 @@ (known-bad-output !)
  +e9a815d3240a5f63c83a9cb07029582bc8c980c5 sub (known-bad-output !)
   (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)

Is sub repo here? (after log -p #1)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare-log-p/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after log -p #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

Second log use
--------------

  $ hg log -p -r tip -T '{desc}\n' #2
  add subrepo (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsub (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsub	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,5 @@ (known-bad-output !)
  +sub = /nonexistent (known-bad-output !)
  + [extensions] (known-bad-output !)
  + logtoprocess = (known-bad-output !)
  + [logtoprocess] (known-bad-output !)
  + extension = touch $TESTTMP/pwned (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsubstate (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsubstate	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,1 @@ (known-bad-output !)
  +e9a815d3240a5f63c83a9cb07029582bc8c980c5 sub (known-bad-output !)
   (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)

Is sub repo here? (after log -p #2)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare-log-p/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after log -p #2)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

  $ cd ..


Creating the repository through `hg diff -c X`
==============================================

  $ hg clone -q -U src bare-diff-c
  $ cd bare-diff-c

First diff use
--------------

  $ hg diff -c tip #1
  diff -r 013ee79f985c -r 9cecc527812f .hgsub (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsub	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,5 @@ (known-bad-output !)
  +sub = /nonexistent (known-bad-output !)
  + [extensions] (known-bad-output !)
  + logtoprocess = (known-bad-output !)
  + [logtoprocess] (known-bad-output !)
  + extension = touch $TESTTMP/pwned (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsubstate (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsubstate	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,1 @@ (known-bad-output !)
  +e9a815d3240a5f63c83a9cb07029582bc8c980c5 sub (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)

Is sub repo here? (after diff -c #1)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare-diff-c/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after diff -c #1)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

Second diff use
---------------

  $ hg diff -c tip #2
  diff -r 013ee79f985c -r 9cecc527812f .hgsub (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsub	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,5 @@ (known-bad-output !)
  +sub = /nonexistent (known-bad-output !)
  + [extensions] (known-bad-output !)
  + logtoprocess = (known-bad-output !)
  + [logtoprocess] (known-bad-output !)
  + extension = touch $TESTTMP/pwned (known-bad-output !)
  diff -r 013ee79f985c -r 9cecc527812f .hgsubstate (known-bad-output !)
  --- /dev/null	Thu Jan 01 00:00:00 1970 +0000 (known-bad-output !)
  +++ b/.hgsubstate	Tue Dec 01 01:53:59 2026 +0100 (known-bad-output !)
  @@ -0,0 +1,1 @@ (known-bad-output !)
  +e9a815d3240a5f63c83a9cb07029582bc8c980c5 sub (known-bad-output !)
  abort: subrepository path contains a line break: sub (missing-correct-output !)
  [255] (missing-correct-output !)

Is sub repo here? (after diff -c #2)

  $ ls -1
  sub (known-bad-output !)
  $ hg -R sub root
  $TESTTMP/bare-diff-c/sub (known-bad-output !)
  abort: repository sub not found (missing-correct-output !)
  [255] (missing-correct-output !)
  $ test -f sub/.hg/hgrc && cat sub/.hg/hgrc
  [paths] (known-bad-output !)
  default = /nonexistent (known-bad-output !)
  [extensions] (known-bad-output !)
  logtoprocess = (known-bad-output !)
  [logtoprocess] (known-bad-output !)
  extension = touch $TESTTMP/pwned (known-bad-output !)
  [1] (missing-correct-output !)

Did we run arbitrary code? (after diff -c #2)

  $ test -f $TESTTMP/pwned && echo "Arbitrary code execution!"
  Arbitrary code execution! (known-bad-output !)
  [1] (missing-correct-output !)
  $ rm -f $TESTTMP/pwned

  $ cd ..

#if eol-in-paths

Writing the default path through `hg clone`
===========================================

This is not subrepository related. Pure `hg clone` could achieve this as part
of HG-SA-2026-004, but only with a local path, so with limited effect.

  $ evil_source="`printf 'celeste\n[ui]\nusername = rataxes'`"
  $ hg init "$evil_source"
  $ hg clone "$evil_source" pom
  updating to branch default (known-bad-output !)
  0 files updated, 0 files merged, 0 files removed, 0 files unresolved (known-bad-output !)
  abort: path contains a line break: '$TESTTMP/celeste\n[ui]\nusername = rataxes' (missing-correct-output !)
  [255] (missing-correct-output !)

Did we inject configuration? (after clone)

  $ hg -R pom config ui.username
  rataxes (known-bad-output !)
  [1] (missing-correct-output !)

#endif


Writing the default path through `hg share`
===========================================

This is not subrepository related. Pure `hg share` sharing a repository with
malformated path.

(arguably, if the source repo was able to inject the malformated config, it
might be able to inject more, but this is still a different issue that could be
exploited further)

  $ hg init flore
  $ cat >> flore/.hg/hgrc << EOF
  > [paths]
  > default = /nonexistent
  >  [ui]
  >  username = rataxes
  > EOF
  $ hg share --config extensions.share= flore alexandre
  updating working directory (known-bad-output !)
  0 files updated, 0 files merged, 0 files removed, 0 files unresolved (known-bad-output !)
  abort: path contains a line break: '/nonexistent\n[ui]\nusername = rataxes' (missing-correct-output !)
  [255] (missing-correct-output !)

Did we inject configuration? (after share)

  $ hg -R alexandre config ui.username
  rataxes (known-bad-output !)
  [1] (missing-correct-output !)
