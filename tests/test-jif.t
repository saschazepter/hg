====================
Basic jif testing
====================

#require jif

Test behavior of repo command outside a repo
  $ jf status
  abort: no repository found in $TESTTMP
  [255]

Humans get errors on stderr, machines get them as normal records on stdout

  $ jf status >/dev/null
  abort: no repository found in $TESTTMP
  [255]
  $ jf status 2>/dev/null
  [255]
  $ jf status --do-not-use-format json 2>/dev/null
  {"_internal_jf_kind":"error","code":"repo-not-found","context":[],"hint":null,"message":{"args":{"path":"$TESTTMP"},"template":"no repository found in {path}","text":"no repository found in $TESTTMP"},"snippets":[]}
  [255]
  $ jf status --do-not-use-format json >/dev/null
  [255]

Get a small repo

  $ cat >> $HGRCPATH <<EOF
  > [extensions]
  > share=
  > EOF
  $ hg init repo
  $ hg share repo repo2 -q
  $ cd repo

Test we can find the root

  $ jf root
  $TESTTMP/repo

Test we can find the root from a share

  $ cd ..
  $ cd repo2
  $ jf root
  $TESTTMP/repo2
  $ jf root --share-source
  $TESTTMP/repo
  $ cd ../repo

Test displaying current branch
# TODO: testing topics is out of scope until core/jf grows official support for it
  $ jf branch
  default//

Test displaying branch using rev

  $ hg branch stable > /dev/null
  $ echo "test" > test.file
  $ hg add test.file
  $ hg commit -m "test commit"
  $ hg phase --public
  $ hg branch stable > /dev/null
  $ REF=$(hg id -r stable | cut -d ' ' -f1)
  $ jf branch --rev $REF
  stable//

Test some status output

  $ echo foo > foo
  $ jf status
  ? foo

  $ hg add foo
  $ jf status
  A foo

  $ hg commit -m 'foo'
  $ echo bar > bar
  $ jf status
  ? bar

  $ hg add bar
  $ jf status
  A bar

  $ echo fuz > foo
  $ jf status
  A bar
  M foo

  $ hg commit -m 'fuz'
  $ hg remove foo
  $ jf st
  R foo

Test copies, and output for machines

  $ hg copy bar baz
  $ jf status
  R foo
  A baz
    bar
  $ jf status --do-not-use-format json
  {"_internal_jf_kind":"status","path":"foo","status":"R"}
  {"_internal_jf_kind":"status","copy_source":"bar","path":"baz","status":"A"}

Test warnings

  $ echo 'syntax: bogus' > .hgignore
  $ jf status
  warning: $TESTTMP/repo/.hgignore: ignoring invalid syntax 'bogus'
  R foo
  A baz
    bar
  ? .hgignore
  $ jf status --do-not-use-format json
  {"_internal_jf_kind":"warning","message":{"args":{"path":"$TESTTMP/repo/.hgignore","syntax":"bogus"},"template":"{path}: ignoring invalid syntax '{syntax}'","text":"$TESTTMP/repo/.hgignore: ignoring invalid syntax 'bogus'"},"snippets":[]}
  {"_internal_jf_kind":"status","path":"foo","status":"R"}
  {"_internal_jf_kind":"status","copy_source":"bar","path":"baz","status":"A"}
  {"_internal_jf_kind":"status","path":".hgignore","status":"?"}

Test errors from `hg-core`, which `jf` describes on its own

#if unix-permissions no-root
  $ chmod 000 .hg/requires
  $ jf status
  abort: $EACCES$ while reading '$TESTTMP/repo/.hg/requires'
  [255]
  $ chmod 644 .hg/requires
#endif

  $ cat >> .hg/hgrc << EOF
  > [format]
  > chunkcachesize = bogus
  > EOF
  $ jf status
  abort: invalid value for config `format.chunkcachesize`: expected a byte quantity, got 'bogus'
  [255]

Errors specific to a part of `hg-core` are only named for now

  $ cd ..
  $ hg init unknown-requirement
  $ echo bogus-requirement >> unknown-requirement/.hg/requires
  $ cd unknown-requirement
  $ jf status
  abort: unsuitable repository requirements: Unknown(["bogus-requirement"])
  [255]
