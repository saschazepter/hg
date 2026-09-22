================================================
Test changing config value from the command line
================================================

  $ BCK_HGRCPATH="$HGRCPATH"
  $ unset HGRCPATH

This test writes to the user level configuration file, so it needs a home
directory of its own, free of the test runner's own configuration.

  $ HOME="$TESTTMP/home"
  $ export HOME
  $ USERPROFILE="$HOME"
  $ export USERPROFILE
  $ mkdir "$HOME"

Show files involved
===================

(we list config for "no.value" because we don't actually want to display a
value, we just care about the debug output)

Small helper to avoid unstable output depending of the host system.

  $ filter_hgrcd() {
  >    sed 's,/etc/mercurial/hgrc.d/.*\.rc,/etc/mercurial/hgrc.d/XXX.rc,' | uniq
  > }

no repo

#if windows
  $ USER_RC="$HOME\\mercurial.ini"
  $ AUTO_BASENAME="mercurial-managed.ini"
  $ USER_AUTO_RC="$HOME\\$AUTO_BASENAME"
#else
  $ USER_RC="$HOME/.hgrc"
  $ AUTO_BASENAME=".hgrc-managed"
  $ USER_AUTO_RC="$HOME/$AUTO_BASENAME"
#endif

#if windows
  $ hg config --debug no.item
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: *\python*\mercurial.ini (glob) (no-pyoxidizer !)
  read config from: *\mercurial.ini (glob) (pyoxidizer !)
  read config from: $TESTTMP\home\mercurial.ini
  read config from: $TESTTMP\home\.hgrc
  [1]
#else
  $ hg config --debug no.item | filter_hgrcd
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: */hgtests*/install/etc/mercurial/hgrc (glob) (?)
  read config from: /usr/etc/mercurial/hgrc (?)
  read config from: /etc/mercurial/hgrc
  read config from: /etc/mercurial/hgrc.d/XXX.rc (?)
  read config from: $TESTTMP/home/.hgrc
  read config from: $TESTTMP/home/.config/hg/hgrc
#endif


no repo with HGRCPATH

  $ HGRCPATH=$BCK_HGRCPATH hg config --debug no.item
  read config from: $HGRCPATH
  [1]

with repo

  $ hg init repo
#if windows
  $ hg -R repo config --debug no.item
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: *\python*\mercurial.ini (glob) (no-pyoxidizer !)
  read config from: *\mercurial.ini (glob) (pyoxidizer !)
  read config from: $TESTTMP\home\mercurial.ini
  read config from: $TESTTMP\home\.hgrc
  read config from: $TESTTMP\repo\.hg\hgrc
  read config from: $TESTTMP\repo\.hg\hgrc-not-shared
  [1]
#else
  $ hg -R repo config --debug no.item | filter_hgrcd
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: */hgtests*/install/etc/mercurial/hgrc (glob) (?)
  read config from: /usr/etc/mercurial/hgrc (?)
  read config from: /etc/mercurial/hgrc
  read config from: /etc/mercurial/hgrc.d/XXX.rc (?)
  read config from: $TESTTMP/home/.hgrc
  read config from: $TESTTMP/home/.config/hg/hgrc
  read config from: $TESTTMP/repo/.hg/hgrc
  read config from: $TESTTMP/repo/.hg/hgrc-not-shared
#endif

with share

  $ hg share --quiet repo share --config extensions.share=

#if windows
  $ hg -R share config --debug no.item
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: *\python*\mercurial.ini (glob) (no-pyoxidizer !)
  read config from: *\mercurial.ini (glob) (pyoxidizer !)
  read config from: $TESTTMP\home\mercurial.ini
  read config from: $TESTTMP\home\.hgrc
  read config from: $TESTTMP\repo\.hg/hgrc
  read config from: $TESTTMP\share\.hg\hgrc
  read config from: $TESTTMP\share\.hg\hgrc-not-shared
  [1]
#else
  $ hg -R share config --debug no.item | filter_hgrcd
  read config from: resource:mercurial.defaultrc.mergetools.rc
  read config from: */hgtests*/install/etc/mercurial/hgrc (glob) (?)
  read config from: /usr/etc/mercurial/hgrc (?)
  read config from: /etc/mercurial/hgrc
  read config from: /etc/mercurial/hgrc.d/XXX.rc (?)
  read config from: $TESTTMP/home/.hgrc
  read config from: $TESTTMP/home/.config/hg/hgrc
  read config from: $TESTTMP/repo/.hg/hgrc
  read config from: $TESTTMP/share/.hg/hgrc
  read config from: $TESTTMP/share/.hg/hgrc-not-shared
#endif


Basic testing
=============

  $ hg config alias.config-set-test-A
  [1]

  $ hg config --set alias.config-set-test-A=value-1
  $ hg config alias.config-set-test-A
  value-1

  $ hg config --set alias.config-set-test-A=value-2
  $ hg config alias.config-set-test-A
  value-2

  $ hg config --set alias.config-set-test-B=value-x
  $ hg config alias.config-set-test-A
  value-2
  $ hg config alias.config-set-test-B
  value-x

Files written to disk
=====================

The values are stored in a machine-managed companion file; the human-edited
file only receives a single %include line pointing at it:

  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)

  $ cat $USER_AUTO_RC
  # This file is managed by Mercurial, do not edit it by hand.
  # Use `hg config --set` to change the values it holds.
  [alias]
  config-set-test-A = value-2
  config-set-test-B = value-x

Updating a value overwrites it in place (no duplicated entry) and does not
inject the %include a second time:

  $ hg config --set alias.config-set-test-A=value-3
  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)
  $ cat $USER_AUTO_RC
  # This file is managed by Mercurial, do not edit it by hand.
  # Use `hg config --set` to change the values it holds.
  [alias]
  config-set-test-A = value-3
  config-set-test-B = value-x
  $ hg config alias.config-set-test-A
  value-3

Existing hand-written content is preserved when the %include is injected:

  $ rm $USER_RC $USER_AUTO_RC
  $ cat > $USER_RC <<EOF
  > [alias]
  > # a hand written comment
  > config-set-hand-written = value-hand
  > EOF
  $ hg config --set alias.config-set-test-D=value-d
  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)
  [alias]
  # a hand written comment
  config-set-hand-written = value-hand
  $ hg config alias.config-set-hand-written
  value-hand
  $ hg config alias.config-set-test-D
  value-d

A later update still does not duplicate the include line:

  $ hg config --set alias.config-set-test-E=value-e
  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)
  [alias]
  # a hand written comment
  config-set-hand-written = value-hand

Malformed values
================

Specifications missing a value or a section are rejected with a clean error:

(HGRCPATH is unset in this file, so the test runner's detailed-exit-code=True
does not apply and the generic 255 exit code is used for InputError)

  $ hg config --set alias.config-set-test-F
  abort: malformed --set option: 'alias.config-set-test-F'
  (use --set section.name=value)
  [255]
  $ hg config --set alias=value-f
  abort: malformed --set option: 'alias=value-f'
  (use --set section.name=value)
  [255]

Deleting a value
================

dropping a value we wrote
-------------------------

`--del` drops the value, without touching the rest of the file:

  $ hg config alias.config-set-test-E
  value-e

  $ hg config --del alias.config-set-test-E

  $ hg config alias.config-set-test-E
  [1]
  $ cat $USER_AUTO_RC
  # This file is managed by Mercurial, do not edit it by hand.
  # Use `hg config --set` to change the values it holds.
  [alias]
  config-set-test-D = value-d

the %include line stays
-----------------------

The next write would put it back anyway:

  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)
  [alias]
  # a hand written comment
  config-set-hand-written = value-hand

a hand written value is not ours to delete
------------------------------------------

  $ hg config --del alias.config-set-hand-written
  note: no managed value for 'alias.config-set-hand-written'
  warning: 'alias.config-set-hand-written' is still defined by $TESTTMP/*:4 (glob)
  (clean your manual config to drop 'alias.config-set-hand-written')
  (nothing to delete in $TESTTMP/home/.hgrc-managed) (no-windows !)
  (nothing to delete in $TESTTMP\home\mercurial-managed.ini) (windows !)

  $ hg config alias.config-set-hand-written
  value-hand

deleting a value nobody ever set is harmless
--------------------------------------------

  $ hg config --del alias.config-set-test-unknown
  note: no managed value for 'alias.config-set-test-unknown'
  (nothing to delete in $TESTTMP/home/.hgrc-managed) (no-windows !)
  (nothing to delete in $TESTTMP\home\mercurial-managed.ini) (windows !)

the file we looked into is named once, after all the values
-----------------------------------------------------------

  $ hg config --del alias.config-set-test-unknown \
  >            --del alias.config-set-test-other
  note: no managed value for 'alias.config-set-test-unknown'
  note: no managed value for 'alias.config-set-test-other'
  (nothing to delete in $TESTTMP/home/.hgrc-managed) (no-windows !)
  (nothing to delete in $TESTTMP\home\mercurial-managed.ini) (windows !)

the notes go to stderr
----------------------

  $ hg config --del alias.config-set-test-unknown 2>/dev/null

nothing is reported when the user asked for quiet
-------------------------------------------------

  $ hg config --quiet --del alias.config-set-test-unknown

specifications are checked as they are for --set
------------------------------------------------

  $ hg config --del alias.config-set-test-D=value-d
  abort: malformed --del option: 'alias.config-set-test-D=value-d'
  (use --del section.name)
  [255]
  $ hg config --del alias
  abort: malformed --del option: 'alias'
  (use --del section.name)
  [255]

combining --set and --del is rejected
-------------------------------------

Setting and deleting the same value in the same command is weird and rejected
(in practice combining --set and --del is rejected in all case for now. As this
make things simpler. It could change in the future.)

  $ hg config --set alias.config-set-test-D=value-d --del alias.config-set-test-D
  abort: cannot specify both --set and --del
  [255]

Checking writing to the right level
===================================

Config start empty

  $ hg config alias.config-set-test-C
  [1]

Running --local outside a repository should error

  $ hg config --local --set  alias.config-set-test-G=value-00
  abort: no "local" configuration file location known
  [255]

Updating the repo and the share independently

  $ hg -R repo config --local --set  alias.config-set-test-G=value-01
  $ hg -R share config --local --set  alias.config-set-test-G=value-02
  $ hg config alias.config-set-test-G
  [1]
  $ hg -R repo config alias.config-set-test-G
  value-01
  $ hg -R share config alias.config-set-test-G
  value-02

The user level is the default, even within a repository:

  $ hg -R repo config --set alias.config-set-test-H=value-h
  $ hg config alias.config-set-test-H
  value-h
  $ hg -R repo config alias.config-set-test-H
  value-h


Checking we are smoothly integrating with existing config
=========================================================

(injecting the include when needed, and only once, is covered by the sections
above)

The include line is moved back to the top if hand edits pushed it further
down, so hand-written values keep overriding the managed ones:

  $ cat > $USER_RC <<EOF
  > [alias]
  > config-set-hand-written = value-hand
  > %include $AUTO_BASENAME
  > EOF
  $ hg config --set alias.config-set-test-H=value-h
  $ cat $USER_RC
  %include .hgrc-managed (no-windows !)
  %include mercurial-managed.ini (windows !)
  [alias]
  config-set-hand-written = value-hand
  $ hg config alias.config-set-test-H
  value-h
  $ hg config alias.config-set-hand-written
  value-hand

Updating the config of the current process
==========================================

The configuration already loaded in memory is updated too, so in-process
users running after the command (hooks, extensions, …) see the new value.

(Note that there are a few know issues with such update, like tweak default not
updating value, value transfered to the repository not being updated etc.)


basic in-memory update
----------------------

  $ cat > $TESTTMP/showlive.py <<EOF
  > import os
  > def showlive(ui, repo, **kwargs):
  >     if repo is None:
  >         baseui = None
  >     else:
  >         ui = repo.ui
  >         baseui = repo.baseui
  >     alias_name = os.environ["TEST_ALIAS_NAME"].encode("ascii")
  >     value = ui.config(b"alias", alias_name)
  >     if value is None:
  >        value = b"<unset>"
  >     ui.write(b"live value: %s\n" % value)
  >     if baseui is not None:
  >         base_value = baseui.config(b"alias", alias_name)
  >         if base_value is None:
  >            base_value = b"<unset>"
  >         ui.write(b"live value in baseui: %s\n" % base_value)
  > EOF

  $ TEST_ALIAS_NAME="config-set-live" hg -R repo \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-live=from-set
  live value: from-set
  live value in baseui: from-set

the same key set several times
------------------------------

The last value wins, overwriting the in-memory value registered for the
first one.

  $ TEST_ALIAS_NAME="config-set-live" hg -R repo \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-live=twice-1 \
  >            --set alias.config-set-live=twice-2
  live value: twice-2
  live value in baseui: twice-2

Setting a shadowed value does not affect the memory value
---------------------------------------------------------

The in-memory update respects the config priorities.


  $ cat >> repo/.hg/hgrc << EOF
  > [alias]
  > config-set-live-shadow = foo
  > EOF
  $ TEST_ALIAS_NAME="config-set-live-shadow" hg -R repo \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-live-shadow=foo-bar
  note: new value for 'alias.config-set-live-shadow' is shadowed by $TESTTMP/repo/.hg/hgrc:3 (glob)
  (use --local to set 'alias.config-set-live-shadow' at that level)
  live value: foo
  live value in baseui: foo-bar
  $ hg config alias.config-set-live-shadow
  foo-bar
  $ hg config alias.config-set-live-shadow -R repo
  foo

managed file created by the command
-----------------------------------

The managed file did not exist before the command, it gets the priority
of the file that includes it.

  $ hg init fresh
  $ TEST_ALIAS_NAME="config-set-fresh" hg -R fresh \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-fresh=fresh-value
  live value: fresh-value
  live value in baseui: fresh-value

value overriding the bundled default configuration
--------------------------------------------------

The bundled resources are read before any configuration file.

  $ cat > $TESTTMP/showtool.py <<EOF
  > def showtool(ui, repo, **kwargs):
  >     value = repo.ui.config(b"merge-tools", b"kdiff3.args") or b"<unset>"
  >     ui.write(b"live tool args: %s\n" % value)
  > EOF
  $ hg -R fresh config --local --set merge-tools.kdiff3.args=custom-args \
  >     --config hooks.post-config=python:$TESTTMP/showtool.py:showtool
  live tool args: custom-args
  $ hg -R fresh config merge-tools.kdiff3.args
  custom-args

value shadowed by an %include-d file
------------------------------------

The user file includes another one, read at a higher priority than the
file itself.

  $ cat > $HOME/team.rc <<EOF
  > [alias]
  > config-set-test-M = team-value
  > EOF
  $ cat >> $USER_RC <<EOF
  > %include team.rc
  > EOF
  $ TEST_ALIAS_NAME="config-set-test-M" hg \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-test-M=new-team-value
  warning: new value for 'alias.config-set-test-M' is shadowed by $TESTTMP/home/team.rc:2 (glob)
  (clean your manual config to use --set on 'alias.config-set-test-M')
  live value: team-value
  $ hg config alias.config-set-test-M
  team-value

  $ hg init fresh2
  $ TEST_ALIAS_NAME="config-set-test-M" hg -R fresh2 \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --local --set alias.config-set-test-M=repo-value
  live value: repo-value
  live value in baseui: team-value
  $ hg config alias.config-set-test-M
  team-value
  $ hg -R fresh2 config alias.config-set-test-M
  repo-value

value ignored by plain mode
---------------------------

Plain mode ignores some items of the configuration files, so the in-memory
update ignores them too.

  $ HGPLAIN=1 TEST_ALIAS_NAME="config-set-plain" hg -R repo \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-plain=plain-value
  live value: <unset>
  live value in baseui: <unset>

  $ hg -R repo config alias.config-set-plain
  plain-value

value kept by plain mode
------------------------

  $ HGPLAIN=1 hg -R fresh \
  >     --config hooks.post-config=python:$TESTTMP/showtool.py:showtool \
  >     config --local --set merge-tools.kdiff3.args=plain-args
  live tool args: plain-args

value of a feature excepted from plain mode
-------------------------------------------

  $ HGPLAINEXCEPT=alias TEST_ALIAS_NAME="config-set-plain-except" hg -R repo \
  >     --config hooks.post-config=python:$TESTTMP/showlive.py:showlive \
  >     config --set alias.config-set-plain-except=except-value
  live value: except-value
  live value in baseui: except-value

relative path in the shared configuration
-----------------------------------------

Relative paths of the shared configuration resolve against the root of the
share, as the configuration is first read relative to it, the in-memory update
does the same.

  $ cat > $TESTTMP/showpath.py <<EOF
  > def showpath(ui, repo, **kwargs):
  >     for path in repo.ui.paths.get(b"config-set-shared", []):
  >         ui.write(b"live path: %s\n" % path.rawloc)
  > EOF
  $ cd share
  $ hg --config hooks.post-config=python:$TESTTMP/showpath.py:showpath \
  >     config --shared --set paths.config-set-shared=../celeste
  live path: $TESTTMP/celeste

  $ hg paths config-set-shared
  $TESTTMP/celeste
  $ cd ..

Warning when the value we set is not the one in use
===================================================

The value `--set` writes is not always the one `hg config` displays. A
warning points at the definition that hides it, so the user understands
why the value they set is not visible.

shadowed by a value written by hand
-----------------------------------

  $ cat >> $USER_RC <<EOF
  > [alias]
  > config-set-test-hand = hand-written
  > EOF
  $ hg config --set alias.config-set-test-hand=from-set
  warning: new value for 'alias.config-set-test-hand' is shadowed by $TESTTMP/*:6 (glob)
  (clean your manual config to use --set on 'alias.config-set-test-hand')
  $ hg config alias.config-set-test-hand
  hand-written

shadowed by an %include-d file
------------------------------

The user file includes it from further down, so it is read later. It is
still the same configuration level, so the new value is useless.

  $ hg config --set alias.config-set-test-M=user-value
  warning: new value for 'alias.config-set-test-M' is shadowed by $TESTTMP/home/team.rc:2 (glob)
  (clean your manual config to use --set on 'alias.config-set-test-M')
  $ hg config alias.config-set-test-M
  team-value

several values set at once
--------------------------

Each one is reported separately.

  $ hg config --set alias.config-set-test-L=plain \
  >     --set alias.config-set-test-hand=from-set-too
  warning: new value for 'alias.config-set-test-hand' is shadowed by $TESTTMP/*:6 (glob)
  (clean your manual config to use --set on 'alias.config-set-test-hand')
  $ hg config alias.config-set-test-L
  plain

shadowed by the same value
--------------------------

We skip the warning in this case, the shadowing is only mentioned at
debug level.

  $ hg config --set alias.config-set-test-hand=hand-written
  $ hg config alias.config-set-test-hand
  hand-written
  $ hg config --debug --set alias.config-set-test-hand=hand-written \
  >    | grep shadowed
  new value for 'alias.config-set-test-hand' is shadowed by $TESTTMP/*:6 (glob)

no warning with --quiet
-----------------------

  $ hg config --quiet --set alias.config-set-test-hand=from-set-quiet
  $ hg config alias.config-set-test-hand
  hand-written

shadowed by another level of configuration
------------------------------------------

The value still applies outside of that repository, so this is not a warning,
just a note pointing at the flag that writes at that level. In case the user
need the nudge.

  $ hg -R repo config --local --set alias.config-set-test-I=local-i
  $ hg -R repo config --set alias.config-set-test-I=user-i
  note: new value for 'alias.config-set-test-I' is shadowed by $TESTTMP/repo/.hg/hgrc-managed:5 (glob)
  (use --local to set 'alias.config-set-test-I' at that level)
  $ hg -R repo config alias.config-set-test-I
  local-i
  $ hg config alias.config-set-test-I
  user-i

shadowed by a file the repository configuration includes
--------------------------------------------------------

Such a file is not a configuration file of its own, yet it is read within
the level of the file including it, so the note can point at that level.

  $ cat > $TESTTMP/repo-extra.rc <<EOF
  > [alias]
  > config-set-test-P = repo-include
  > EOF
  $ cat >> repo/.hg/hgrc <<EOF
  > %include $TESTTMP/repo-extra.rc
  > EOF
  $ hg -R repo config --set alias.config-set-test-P=user-value
  note: new value for 'alias.config-set-test-P' is shadowed by $TESTTMP/repo-extra.rc:2 (glob)
  (use --local to set 'alias.config-set-test-P' at that level)
  $ hg -R repo config alias.config-set-test-P
  repo-include
  $ hg config alias.config-set-test-P
  user-value

shadowed by an environment variable
-----------------------------------

A few items are read from the environment first, without the
configuration being consulted at all. The value is written, but useless
as long as the variable is set.

  $ HGMERGE=celeste-merge hg config --set 'merge-patterns.**.txt=babar-merge'
  warning: new value for 'merge-patterns.**.txt' is shadowed by $HGMERGE
  (unset $HGMERGE to use --set on 'merge-patterns.**.txt')
  $ hg config 'merge-patterns.**.txt'
  babar-merge

The same applies to the other items such a variable short circuits:

  $ HGUSER=celeste hg config --set ui.username=babar
  warning: new value for 'ui.username' is shadowed by $HGUSER
  (unset $HGUSER to use --set on 'ui.username')
  $ HGEDITOR=celeste-editor hg config --set ui.editor=babar-editor
  warning: new value for 'ui.editor' is shadowed by $HGEDITOR
  (unset $HGEDITOR to use --set on 'ui.editor')
  $ HGMERGE=celeste-merge hg config --set ui.merge=babar-merge
  warning: new value for 'ui.merge' is shadowed by $HGMERGE
  (unset $HGMERGE to use --set on 'ui.merge')

The variable keeps winning over the value we wrote:

  $ hg init env-repo
  $ cd env-repo
  $ echo zephir > a
  $ HGUSER=celeste hg commit --addremove --message 'adding a' --quiet
  $ hg log --template '{author}\n'
  celeste
  $ cd ..

shadowed by an environment variable feeding the configuration
-------------------------------------------------------------

$PAGER and friends are read as a configuration component of their own, in
between the global and the user level, so they only shadow a global
value.

HGTEST_EXTRA_SYSTEMRCPATH gives us a system level location we can write.

  $ HGTEST_EXTRA_SYSTEMRCPATH=$TESTTMP/system; export HGTEST_EXTRA_SYSTEMRCPATH
  $ PAGER=celeste-pager hg config --global --set pager.pager=babar-pager
  warning: new value for 'pager.pager' is shadowed by $PAGER
  (unset $PAGER to use --set on 'pager.pager')
  $ cat $TESTTMP/system/hgrc-managed
  # This file is managed by Mercurial, do not edit it by hand.
  # Use `hg config --set` to change the values it holds.
  [pager]
  pager = babar-pager
  $ PAGER=celeste-pager hg config pager.pager
  celeste-pager
  $ unset HGTEST_EXTRA_SYSTEMRCPATH

shadowed by an environment variable with the same value
-------------------------------------------------------

Just a debug message, as for a value shadowed by a configuration file.

  $ HGUSER=celeste hg config --set ui.username=celeste
  $ HGUSER=celeste hg config --debug --set ui.username=celeste \
  >    | grep shadowed
  new value for 'ui.username' is shadowed by $HGUSER

shadower by a --config override
----------------------------------

The override only lives for that command, the value written is the one
that will be used afterward, so the shadowing is only mentioned at debug
level.

  $ hg config --set alias.config-set-test-K=from-set \
  >     --config alias.config-set-test-K=from-cli
  $ hg config alias.config-set-test-K
  from-set
  $ hg config --debug --set alias.config-set-test-K=from-set \
  >     --config alias.config-set-test-K=from-cli | grep shadowed
  new value for 'alias.config-set-test-K' is shadowed by --config

Warning when the value we delete is not the one in use
======================================================

Dropping a value that something else hides changes nothing the user can
see, so the definition that keeps winning is reported, as it is on a write.

still defined by a value written by hand
----------------------------------------

  $ hg config --del alias.config-set-test-hand
  warning: 'alias.config-set-test-hand' is still defined by $TESTTMP/*:6 (glob)
  (clean your manual config to drop 'alias.config-set-test-hand')
  $ hg config alias.config-set-test-hand
  hand-written

no managed value, and a definition in use all the same
------------------------------------------------------

There is nothing to delete, and the value the user sees does not change
either, as it would have hidden a managed value too.

  $ cat >> $USER_RC <<EOF
  > [alias]
  > config-set-test-hand-only = hand-written
  > EOF

  $ hg config --del alias.config-set-test-hand-only
  note: no managed value for 'alias.config-set-test-hand-only'
  warning: 'alias.config-set-test-hand-only' is still defined by $TESTTMP/*:8 (glob)
  (clean your manual config to drop 'alias.config-set-test-hand-only')
  (nothing to delete in $TESTTMP/home/.hgrc-managed) (no-windows !)
  (nothing to delete in $TESTTMP\home\mercurial-managed.ini) (windows !)

  $ hg config alias.config-set-test-hand-only
  hand-written

still defined by an %include-d file
-----------------------------------

  $ hg config --del alias.config-set-test-M
  warning: 'alias.config-set-test-M' is still defined by $TESTTMP/home/team.rc:2 (glob)
  (clean your manual config to drop 'alias.config-set-test-M')
  $ hg config alias.config-set-test-M
  team-value

no warning with --quiet
-----------------------

  $ hg config --set alias.config-set-test-M=user-value
  warning: new value for 'alias.config-set-test-M' is shadowed by $TESTTMP/home/team.rc:2 (glob)
  (clean your manual config to use --set on 'alias.config-set-test-M')
  $ hg config --quiet --del alias.config-set-test-M

still defined by another level of configuration
-----------------------------------------------

The repository value is untouched by a deletion at the user level, so this
is a note pointing at the flag that deletes at that level.

  $ hg -R repo config --del alias.config-set-test-I
  note: 'alias.config-set-test-I' is still defined by $TESTTMP/repo/.hg/hgrc-managed:5 (glob)
  (use --local to delete 'alias.config-set-test-I' at that level)
  $ hg -R repo config alias.config-set-test-I
  local-i
  $ hg config alias.config-set-test-I
  [1]

still defined by an environment variable
----------------------------------------

The value does leave the file, but the variable keeps short circuiting the
configuration wherever that item is read, so nothing changes in practice.

  $ HGMERGE=celeste-merge hg config --del ui.merge
  warning: 'ui.merge' is still defined by $HGMERGE
  (unset $HGMERGE to use --del on 'ui.merge')
  $ hg config ui.merge
  [1]

shadowed by a --config override
-------------------------------

The override goes away with the command, so the deletion does take effect
and the shadowing is only mentioned at debug level.

  $ hg config --debug --del alias.config-set-test-K \
  >     --config alias.config-set-test-K=from-cli | grep 'still defined'
  'alias.config-set-test-K' is still defined by --config
  $ hg config alias.config-set-test-K
  [1]

Values the config file format cannot represent
==============================================

rejected values
---------------

Writing such a value would corrupt the managed file for every later run,
so it is rejected before anything is written:

  $ hg config --set "alias.config-set-test-O=$(printf 'first\n\nthird')"
  abort: cannot store 'alias.config-set-test-O' value in a config file: 'first\n\nthird'
  [255]
  $ hg config --set "alias.config-set-test-O=$(printf 'a\rb')"
  abort: cannot store 'alias.config-set-test-O' value in a config file: 'a\rb'
  [255]
  $ hg config alias.config-set-test-O
  [1]

multi-line values
-----------------

Multi-line values that round trip through the file format are fine (the
config command displays the newline escaped):

  $ hg config --set 'alias.config-set-test-Q=line-1
  > line-2'
  $ hg config alias.config-set-test-Q
  line-1\nline-2
