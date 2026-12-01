#require symlink

====================================================================
Test mercurial behavior for malicious commit writing through symlink
====================================================================

Create a repo with building block for troubles
==============================================

In itself the changes in this repository are not harmful, but combined on the
wrong order, they can.

  $ cat << EOF >> $HGRCPATH
  > [diff]
  > git=yes
  > EOF

  $ hg init base
  $ cd base
  $ cat << EOF >> README
  > Small repository with file within a directory that is indeed a symlink
  > EOF
  $ hg add README
  $ mkdir early-dir
  $ echo "zephir" > early-dir/monkeys
  $ hg add early-dir/monkeys
  $ hg commit -m base
  $ ln -s early-dir later-dir
  $ hg add later-dir
  $ hg commit -m link-early
  $ hg up 'desc(base)'
  0 files updated, 0 files merged, 1 files removed, 0 files unresolved
  $ ln -s ../escape later-dir
  $ hg add later-dir
  $ hg commit -m link-escape
  created new head
  $ hg up 'desc(base)'
  0 files updated, 0 files merged, 1 files removed, 0 files unresolved
  $ mkdir later-dir
  $ echo "babar" > later-dir/elephants
  $ hg add later-dir/elephants
  $ hg commit -m file-create
  created new head
  $ echo "celeste" >> later-dir/elephants
  $ hg commit -m file-update

  $ hg log -G --patch
  @  changeset:   4:4e637c77a46b
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-update
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  --- a/later-dir/elephants
  |  +++ b/later-dir/elephants
  |  @@ -1,1 +1,2 @@
  |   babar
  |  +celeste
  |
  o  changeset:   3:3215058fb90d
  |  parent:      0:1d00bb1db649
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  | o  changeset:   2:37ce03bf784a
  |/   parent:      0:1d00bb1db649
  |    user:        test
  |    date:        Thu Jan 01 00:00:00 1970 +0000
  |    summary:     link-escape
  |
  |    diff --git a/later-dir b/later-dir
  |    new file mode 120000
  |    --- /dev/null
  |    +++ b/later-dir
  |    @@ -0,0 +1,1 @@
  |    +../escape
  |    \ No newline at end of file
  |
  | o  changeset:   1:69964e60f6e8
  |/   user:        test
  |    date:        Thu Jan 01 00:00:00 1970 +0000
  |    summary:     link-early
  |
  |    diff --git a/later-dir b/later-dir
  |    new file mode 120000
  |    --- /dev/null
  |    +++ b/later-dir
  |    @@ -0,0 +1,1 @@
  |    +early-dir
  |    \ No newline at end of file
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ LINK_EARLY=`hg log -T '{node}' --rev 'desc("link-early")'`
  $ LINK_ESCAPE=`hg log -T '{node}' --rev 'desc("link-escape")'`
  $ FILE_CREATE=`hg log -T '{node}' --rev 'desc("file-create")'`
  $ FILE_UPDATE=`hg log -T '{node}' --rev 'desc("file-update")'`
  $ cd ..


Create harmful repositories from these blocks
=============================================

We use `hg import` to create bad history. We could (should) fix `hg import` to
prevent this. However someone could still craft this kind of bad repository
manually, so we still need to test Mercurial behavior on such repository.

Symlink replacing a directory
-----------------------------

craft a repo where the change is made after the symlink

  $ hg clone --rev 0 base symlink-and-create
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 2 changes to 2 files
  new changesets 1d00bb1db649
  updating to branch default
  2 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ cd symlink-and-create
  $ hg pull --update ../base --rev $LINK_EARLY
  pulling from ../base
  searching for changes
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 1 changes to 1 files
  new changesets 69964e60f6e8
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ hg -R ../base export --rev 'desc("file-create")' | hg import --bypass -
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 3 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   2:4996a2538538
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   1:69964e60f6e8
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-early
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +early-dir
  |  \ No newline at end of file
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..

same, but with a symlink escaping the directory

  $ hg clone --rev 0 base escape-symlink-and-create
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 2 changes to 2 files
  new changesets 1d00bb1db649
  updating to branch default
  2 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ cd escape-symlink-and-create
  $ hg pull --update ../base --rev $LINK_ESCAPE
  pulling from ../base
  searching for changes
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 1 changes to 1 files
  new changesets 37ce03bf784a
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ hg -R ../base export --rev 'desc("file-create")' | hg import --bypass -
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 3 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   2:221afa782e66
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   1:37ce03bf784a
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-escape
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +../escape
  |  \ No newline at end of file
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..

silently replace a dir by a symlink
------------------------------------

craft a repo where the symlink is added after the change

  $ hg clone --rev 0 base create-and-symlink
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 2 changes to 2 files
  new changesets 1d00bb1db649
  updating to branch default
  2 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ cd create-and-symlink
  $ hg pull --update ../base --rev $FILE_CREATE
  pulling from ../base
  searching for changes
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 1 changes to 1 files
  new changesets 3215058fb90d
  1 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ hg -R ../base export --rev 'desc("link-early")' | hg import --bypass -
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 3 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   2:e7ebd066a09f
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-early
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +early-dir
  |  \ No newline at end of file
  |
  o  changeset:   1:3215058fb90d
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..

same, but with a symlink escaping the directory
  $ hg clone --rev 0 base escape-create-and-symlink
  adding changesets
  adding manifests
  adding file changes
  added 1 changesets with 2 changes to 2 files
  new changesets 1d00bb1db649
  updating to branch default
  2 files updated, 0 files merged, 0 files removed, 0 files unresolved
  $ cd escape-create-and-symlink
  $ hg -R ../base export --rev 'desc("file-create")' | hg import -
  applying patch from stdin
  $ hg -R ../base export --rev 'desc("link-escape")' | hg import --bypass -
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 3 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   2:4481811fd564
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-escape
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +../escape
  |  \ No newline at end of file
  |
  o  changeset:   1:3215058fb90d
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..

file update through a symlink
-----------------------------

Combine the second with an update

craft a repo where a file is updated through a symlink

  $ cp -R create-and-symlink symlink-and-update
  $ cd symlink-and-update
XXX NEVER DO THIS AT HOME, necessary because --bypass does not take a --to flag
  $ hg debugsetparents tip
  $ hg -R ../base export --rev $FILE_UPDATE | hg import - --bypass
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 4 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   3:7e66de0a4ac4
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-update
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  --- a/later-dir/elephants
  |  +++ b/later-dir/elephants
  |  @@ -1,1 +1,2 @@
  |   babar
  |  +celeste
  |
  o  changeset:   2:e7ebd066a09f
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-early
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +early-dir
  |  \ No newline at end of file
  |
  o  changeset:   1:3215058fb90d
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..

same with escape

  $ cp -R escape-create-and-symlink escape-symlink-and-update
  $ cd escape-symlink-and-update
XXX NEVER DO THIS AT HOME, necessary because --bypass does not take a --to flag
  $ hg debugsetparents tip
  $ hg -R ../base export --rev $FILE_UPDATE | hg import - --bypass
  applying patch from stdin
  $ hg up null
  0 files updated, 0 files merged, 4 files removed, 0 files unresolved
  $ hg log -G --patch
  o  changeset:   3:127003b63449
  |  tag:         tip
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-update
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  --- a/later-dir/elephants
  |  +++ b/later-dir/elephants
  |  @@ -1,1 +1,2 @@
  |   babar
  |  +celeste
  |
  o  changeset:   2:4481811fd564
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     link-escape
  |
  |  diff --git a/later-dir b/later-dir
  |  new file mode 120000
  |  --- /dev/null
  |  +++ b/later-dir
  |  @@ -0,0 +1,1 @@
  |  +../escape
  |  \ No newline at end of file
  |
  o  changeset:   1:3215058fb90d
  |  user:        test
  |  date:        Thu Jan 01 00:00:00 1970 +0000
  |  summary:     file-create
  |
  |  diff --git a/later-dir/elephants b/later-dir/elephants
  |  new file mode 100644
  |  --- /dev/null
  |  +++ b/later-dir/elephants
  |  @@ -0,0 +1,1 @@
  |  +babar
  |
  o  changeset:   0:1d00bb1db649
     user:        test
     date:        Thu Jan 01 00:00:00 1970 +0000
     summary:     base
  
     diff --git a/README b/README
     new file mode 100644
     --- /dev/null
     +++ b/README
     @@ -0,0 +1,1 @@
     +Small repository with file within a directory that is indeed a symlink
     diff --git a/early-dir/monkeys b/early-dir/monkeys
     new file mode 100644
     --- /dev/null
     +++ b/early-dir/monkeys
     @@ -0,0 +1,1 @@
     +zephir
  
  $ cd ..


Generation of harmful archive and patch
=======================================

  $ for repo_case in symlink-and-create create-and-symlink symlink-and-update escape-symlink-and-create  escape-create-and-symlink escape-symlink-and-update ; do
  >     hg -R $repo_case archive --type tar  --rev tip $repo_case.tar;
  >     hg -R $repo_case archive --type zip  --rev tip $repo_case.zip;
  >     if echo $repo_case | grep update > /dev/null; then
  >         base_rev=1
  >     else
  >         base_rev=0
  >     fi
  >     hg -R $repo_case diff --from $base_rev --to tip > $repo_case.diff
  > done

Inspect generated content
=========================

  $ tar tf create-and-symlink.tar
  create-and-symlink/
  create-and-symlink/.hg_archival.txt
  create-and-symlink/README
  create-and-symlink/early-dir/
  create-and-symlink/early-dir/monkeys
  create-and-symlink/later-dir/
  create-and-symlink/later-dir/elephants
  create-and-symlink/later-dir

  $ tar tf symlink-and-create.tar
  symlink-and-create/
  symlink-and-create/.hg_archival.txt
  symlink-and-create/README
  symlink-and-create/early-dir/
  symlink-and-create/early-dir/monkeys
  symlink-and-create/later-dir/
  symlink-and-create/later-dir/elephants
  symlink-and-create/later-dir

  $ tar tf symlink-and-update.tar
  symlink-and-update/
  symlink-and-update/.hg_archival.txt
  symlink-and-update/README
  symlink-and-update/early-dir/
  symlink-and-update/early-dir/monkeys
  symlink-and-update/later-dir/
  symlink-and-update/later-dir/elephants
  symlink-and-update/later-dir

  $ tar tf escape-create-and-symlink.tar
  escape-create-and-symlink/
  escape-create-and-symlink/.hg_archival.txt
  escape-create-and-symlink/README
  escape-create-and-symlink/early-dir/
  escape-create-and-symlink/early-dir/monkeys
  escape-create-and-symlink/later-dir/
  escape-create-and-symlink/later-dir/elephants
  escape-create-and-symlink/later-dir

  $ tar tf escape-symlink-and-create.tar
  escape-symlink-and-create/
  escape-symlink-and-create/.hg_archival.txt
  escape-symlink-and-create/README
  escape-symlink-and-create/early-dir/
  escape-symlink-and-create/early-dir/monkeys
  escape-symlink-and-create/later-dir/
  escape-symlink-and-create/later-dir/elephants
  escape-symlink-and-create/later-dir

  $ tar tf escape-symlink-and-update.tar
  escape-symlink-and-update/
  escape-symlink-and-update/.hg_archival.txt
  escape-symlink-and-update/README
  escape-symlink-and-update/early-dir/
  escape-symlink-and-update/early-dir/monkeys
  escape-symlink-and-update/later-dir/
  escape-symlink-and-update/later-dir/elephants
  escape-symlink-and-update/later-dir

  $ unzip -t create-and-symlink.zip
  Archive:  create-and-symlink.zip
      testing: create-and-symlink/      OK
      testing: create-and-symlink/.hg_archival.txt   OK
      testing: create-and-symlink/README   OK
      testing: create-and-symlink/early-dir/   OK
      testing: create-and-symlink/early-dir/monkeys   OK
      testing: create-and-symlink/later-dir/   OK
      testing: create-and-symlink/later-dir/elephants   OK
      testing: create-and-symlink/later-dir   OK
  No errors detected in compressed data of create-and-symlink.zip.

  $ unzip -t symlink-and-create.zip
  Archive:  symlink-and-create.zip
      testing: symlink-and-create/      OK
      testing: symlink-and-create/.hg_archival.txt   OK
      testing: symlink-and-create/README   OK
      testing: symlink-and-create/early-dir/   OK
      testing: symlink-and-create/early-dir/monkeys   OK
      testing: symlink-and-create/later-dir/   OK
      testing: symlink-and-create/later-dir/elephants   OK
      testing: symlink-and-create/later-dir   OK
  No errors detected in compressed data of symlink-and-create.zip.

  $ unzip -t symlink-and-update.zip
  Archive:  symlink-and-update.zip
      testing: symlink-and-update/      OK
      testing: symlink-and-update/.hg_archival.txt   OK
      testing: symlink-and-update/README   OK
      testing: symlink-and-update/early-dir/   OK
      testing: symlink-and-update/early-dir/monkeys   OK
      testing: symlink-and-update/later-dir/   OK
      testing: symlink-and-update/later-dir/elephants   OK
      testing: symlink-and-update/later-dir   OK
  No errors detected in compressed data of symlink-and-update.zip.

  $ unzip -t escape-create-and-symlink.zip
  Archive:  escape-create-and-symlink.zip
      testing: escape-create-and-symlink/   OK
      testing: escape-create-and-symlink/.hg_archival.txt   OK
      testing: escape-create-and-symlink/README   OK
      testing: escape-create-and-symlink/early-dir/   OK
      testing: escape-create-and-symlink/early-dir/monkeys   OK
      testing: escape-create-and-symlink/later-dir/   OK
      testing: escape-create-and-symlink/later-dir/elephants   OK
      testing: escape-create-and-symlink/later-dir   OK
  No errors detected in compressed data of escape-create-and-symlink.zip.

  $ unzip -t escape-symlink-and-create.zip
  Archive:  escape-symlink-and-create.zip
      testing: escape-symlink-and-create/   OK
      testing: escape-symlink-and-create/.hg_archival.txt   OK
      testing: escape-symlink-and-create/README   OK
      testing: escape-symlink-and-create/early-dir/   OK
      testing: escape-symlink-and-create/early-dir/monkeys   OK
      testing: escape-symlink-and-create/later-dir/   OK
      testing: escape-symlink-and-create/later-dir/elephants   OK
      testing: escape-symlink-and-create/later-dir   OK
  No errors detected in compressed data of escape-symlink-and-create.zip.

  $ unzip -t escape-symlink-and-update.zip
  Archive:  escape-symlink-and-update.zip
      testing: escape-symlink-and-update/   OK
      testing: escape-symlink-and-update/.hg_archival.txt   OK
      testing: escape-symlink-and-update/README   OK
      testing: escape-symlink-and-update/early-dir/   OK
      testing: escape-symlink-and-update/early-dir/monkeys   OK
      testing: escape-symlink-and-update/later-dir/   OK
      testing: escape-symlink-and-update/later-dir/elephants   OK
      testing: escape-symlink-and-update/later-dir   OK
  No errors detected in compressed data of escape-symlink-and-update.zip.

  $ cat create-and-symlink.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +early-dir
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  new file mode 100644
  --- /dev/null
  +++ b/later-dir/elephants
  @@ -0,0 +1,1 @@
  +babar

  $ cat symlink-and-create.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +early-dir
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  new file mode 100644
  --- /dev/null
  +++ b/later-dir/elephants
  @@ -0,0 +1,1 @@
  +babar

  $ cat symlink-and-update.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +early-dir
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  --- a/later-dir/elephants
  +++ b/later-dir/elephants
  @@ -1,1 +1,2 @@
   babar
  +celeste

  $ cat escape-create-and-symlink.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +../escape
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  new file mode 100644
  --- /dev/null
  +++ b/later-dir/elephants
  @@ -0,0 +1,1 @@
  +babar

  $ cat escape-symlink-and-create.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +../escape
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  new file mode 100644
  --- /dev/null
  +++ b/later-dir/elephants
  @@ -0,0 +1,1 @@
  +babar

  $ cat escape-symlink-and-update.diff
  diff --git a/later-dir b/later-dir
  new file mode 120000
  --- /dev/null
  +++ b/later-dir
  @@ -0,0 +1,1 @@
  +../escape
  \ No newline at end of file
  diff --git a/later-dir/elephants b/later-dir/elephants
  --- a/later-dir/elephants
  +++ b/later-dir/elephants
  @@ -1,1 +1,2 @@
   babar
  +celeste

Usage of harmful archive and patch
==================================

A recent enough tar refuse to escape in parent directories, but it still follow
symlink within the untar. so not great.

Same apply for `patch`

The `tar` and `patch` shipped with macOS behave differently, so the expected
output has a dedicated variant there. In particular, that `patch` does not
create symlinks: it writes a regular file containing the link target instead.

  $ test_exploit_bad_artifact () {
  >     cd $TESTTMP
  >     if echo $1 | grep update > /dev/null; then
  >         base_rev="file-create"
  >     else
  >         base_rev="base"
  >     fi
  >     if echo $1 | grep escape > /dev/null; then
  >         update_dest="../escape/"
  >     else
  >         update_dest="early-dir/"
  >     fi
  >     mkdir -p exploit-$1/untar/escape
  >     echo foo > exploit-$1/untar/escape/outside
  >     cd exploit-$1/untar/
  >     echo "===" listing tarfile
  >     tar tf $TESTTMP/$1.tar
  >     echo "===" extracting tar file
  >     tar xf $TESTTMP/$1.tar
  >     echo "===" resulting file system state
  >     echo "=" symlink/dir status
  >     f --type */later-dir
  >     echo "=" listing dir
  >     ls -1 */later-dir/*
  >     echo "=" listing file system
  >     f --recurse --type --size .
  >     cd ..
  > 
  >     mkdir -p patch/escape
  >     echo foo > patch/escape/outside
  >     cd patch
  >     echo "===" applying the patch
  >     hg -R $TESTTMP/$1 archive --rev "desc(\"$base_rev\")" files
  >     cd files
  >     if [ -f later-dir/elephants ]; then
  >         mv later-dir/elephants $update_dest
  >         rmdir later-dir/
  >     fi
  >     patch -p 1 < $TESTTMP/$1.diff
  >     cd ..
  >     echo "===" resulting file system state
  >     echo "=" reading
  >     readlink.py  files/later-dir
  >     echo "=" listing
  >     ls -1 files/later-dir/*
  >     echo "=" symlink/dir status
  >     [ -f files/early-dir/elephants ] && readlink.py */later-dir
  >     echo "=" existing file status
  >     [ -f files/early-dir/elephants ] && cat files/early-dir/elephants
  >     [ -f escape/elephants ] && cat escape/elephants
  >     echo "=" listing file system
  >     f --recurse --type --size .
  >     cd $TESTTMP
  > }

#if osx
  $ test_exploit_bad_artifact symlink-and-create
  === listing tarfile
  symlink-and-create/
  symlink-and-create/.hg_archival.txt
  symlink-and-create/README
  symlink-and-create/early-dir/
  symlink-and-create/early-dir/monkeys
  symlink-and-create/later-dir/
  symlink-and-create/later-dir/elephants
  symlink-and-create/later-dir
  === extracting tar file
  symlink-and-create/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  symlink-and-create/later-dir: directory with 1 files
  = listing dir
  symlink-and-create/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./symlink-and-create: directory with 4 files
  ./symlink-and-create/.hg_archival.txt: file, size=172
  ./symlink-and-create/README: file, size=71
  ./symlink-and-create/early-dir: directory with 1 files
  ./symlink-and-create/early-dir/monkeys: file, size=7
  ./symlink-and-create/later-dir: directory with 1 files
  ./symlink-and-create/later-dir/elephants: file, size=6
  === applying the patch
  patching file later-dir
  patch: later-dir: $ENOTDIR$
  patch: **** creation of later-dir failed: $ENOTDIR$
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact symlink-and-create
  === listing tarfile
  symlink-and-create/
  symlink-and-create/.hg_archival.txt
  symlink-and-create/README
  symlink-and-create/early-dir/
  symlink-and-create/early-dir/monkeys
  symlink-and-create/later-dir/
  symlink-and-create/later-dir/elephants
  symlink-and-create/later-dir
  === extracting tar file
  tar: symlink-and-create/later-dir: Cannot create symlink to 'early-dir': File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  symlink-and-create/later-dir: directory with 1 files
  = listing dir
  symlink-and-create/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./symlink-and-create: directory with 4 files
  ./symlink-and-create/.hg_archival.txt: file, size=172
  ./symlink-and-create/README: file, size=71
  ./symlink-and-create/early-dir: directory with 1 files
  ./symlink-and-create/early-dir/monkeys: file, size=7
  ./symlink-and-create/later-dir: directory with 1 files
  ./symlink-and-create/later-dir/elephants: file, size=6
  === applying the patch
  patching symbolic link later-dir
  patching file later-dir/elephants
  === resulting file system state
  = reading
  files/later-dir -> early-dir
  = listing
  files/later-dir/elephants
  files/later-dir/monkeys
  = symlink/dir status
  files/later-dir -> early-dir
  = existing file status
  babar
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=6
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_bad_artifact create-and-symlink
  === listing tarfile
  create-and-symlink/
  create-and-symlink/.hg_archival.txt
  create-and-symlink/README
  create-and-symlink/early-dir/
  create-and-symlink/early-dir/monkeys
  create-and-symlink/later-dir/
  create-and-symlink/later-dir/elephants
  create-and-symlink/later-dir
  === extracting tar file
  create-and-symlink/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  create-and-symlink/later-dir: directory with 1 files
  = listing dir
  create-and-symlink/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./create-and-symlink: directory with 4 files
  ./create-and-symlink/.hg_archival.txt: file, size=172
  ./create-and-symlink/README: file, size=71
  ./create-and-symlink/early-dir: directory with 1 files
  ./create-and-symlink/early-dir/monkeys: file, size=7
  ./create-and-symlink/later-dir: directory with 1 files
  ./create-and-symlink/later-dir/elephants: file, size=6
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  === applying the patch
  patching file later-dir
  patch: later-dir: $ENOTDIR$
  patch: **** creation of later-dir failed: $ENOTDIR$
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact create-and-symlink
  === listing tarfile
  create-and-symlink/
  create-and-symlink/.hg_archival.txt
  create-and-symlink/README
  create-and-symlink/early-dir/
  create-and-symlink/early-dir/monkeys
  create-and-symlink/later-dir/
  create-and-symlink/later-dir/elephants
  create-and-symlink/later-dir
  === extracting tar file
  tar: create-and-symlink/later-dir: Cannot create symlink to 'early-dir': File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  create-and-symlink/later-dir: directory with 1 files
  = listing dir
  create-and-symlink/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./create-and-symlink: directory with 4 files
  ./create-and-symlink/.hg_archival.txt: file, size=172
  ./create-and-symlink/README: file, size=71
  ./create-and-symlink/early-dir: directory with 1 files
  ./create-and-symlink/early-dir/monkeys: file, size=7
  ./create-and-symlink/later-dir: directory with 1 files
  ./create-and-symlink/later-dir/elephants: file, size=6
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  === applying the patch
  patching symbolic link later-dir
  patching file later-dir/elephants
  === resulting file system state
  = reading
  files/later-dir -> early-dir
  = listing
  files/later-dir/elephants
  files/later-dir/monkeys
  = symlink/dir status
  files/later-dir -> early-dir
  = existing file status
  babar
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=6
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_bad_artifact symlink-and-update
  === listing tarfile
  symlink-and-update/
  symlink-and-update/.hg_archival.txt
  symlink-and-update/README
  symlink-and-update/early-dir/
  symlink-and-update/early-dir/monkeys
  symlink-and-update/later-dir/
  symlink-and-update/later-dir/elephants
  symlink-and-update/later-dir
  === extracting tar file
  symlink-and-update/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  symlink-and-update/later-dir: directory with 1 files
  = listing dir
  symlink-and-update/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./symlink-and-update: directory with 4 files
  ./symlink-and-update/.hg_archival.txt: file, size=172
  ./symlink-and-update/README: file, size=71
  ./symlink-and-update/early-dir: directory with 1 files
  ./symlink-and-update/early-dir/monkeys: file, size=7
  ./symlink-and-update/later-dir: directory with 1 files
  ./symlink-and-update/later-dir/elephants: file, size=14
  === applying the patch
  patching file later-dir
  File to patch: 
  No file found--skip this patch? [y] 
  1 out of 1 hunks ignored--saving rejects to Oops.rej
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  files/later-dir -> files/later-dir not a symlink
  = existing file status
  babar
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 5 files
  ./files/.hg_archival.txt: file, size=172
  ./files/Oops.rej: file, size=32
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=6
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact symlink-and-update
  === listing tarfile
  symlink-and-update/
  symlink-and-update/.hg_archival.txt
  symlink-and-update/README
  symlink-and-update/early-dir/
  symlink-and-update/early-dir/monkeys
  symlink-and-update/later-dir/
  symlink-and-update/later-dir/elephants
  symlink-and-update/later-dir
  === extracting tar file
  tar: symlink-and-update/later-dir: Cannot create symlink to 'early-dir': File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  symlink-and-update/later-dir: directory with 1 files
  = listing dir
  symlink-and-update/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./symlink-and-update: directory with 4 files
  ./symlink-and-update/.hg_archival.txt: file, size=172
  ./symlink-and-update/README: file, size=71
  ./symlink-and-update/early-dir: directory with 1 files
  ./symlink-and-update/early-dir/monkeys: file, size=7
  ./symlink-and-update/later-dir: directory with 1 files
  ./symlink-and-update/later-dir/elephants: file, size=14
  === applying the patch
  patching symbolic link later-dir
  patching file later-dir/elephants
  === resulting file system state
  = reading
  files/later-dir -> early-dir
  = listing
  files/later-dir/elephants
  files/later-dir/monkeys
  = symlink/dir status
  files/later-dir -> early-dir
  = existing file status
  babar
  celeste
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=14
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_bad_artifact escape-symlink-and-create
  === listing tarfile
  escape-symlink-and-create/
  escape-symlink-and-create/.hg_archival.txt
  escape-symlink-and-create/README
  escape-symlink-and-create/early-dir/
  escape-symlink-and-create/early-dir/monkeys
  escape-symlink-and-create/later-dir/
  escape-symlink-and-create/later-dir/elephants
  escape-symlink-and-create/later-dir
  === extracting tar file
  escape-symlink-and-create/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  escape-symlink-and-create/later-dir: directory with 1 files
  = listing dir
  escape-symlink-and-create/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-symlink-and-create: directory with 4 files
  ./escape-symlink-and-create/.hg_archival.txt: file, size=172
  ./escape-symlink-and-create/README: file, size=71
  ./escape-symlink-and-create/early-dir: directory with 1 files
  ./escape-symlink-and-create/early-dir/monkeys: file, size=7
  ./escape-symlink-and-create/later-dir: directory with 1 files
  ./escape-symlink-and-create/later-dir/elephants: file, size=6
  === applying the patch
  patching file later-dir
  patch: later-dir: $ENOTDIR$
  patch: **** creation of later-dir failed: $ENOTDIR$
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact escape-symlink-and-create
  === listing tarfile
  escape-symlink-and-create/
  escape-symlink-and-create/.hg_archival.txt
  escape-symlink-and-create/README
  escape-symlink-and-create/early-dir/
  escape-symlink-and-create/early-dir/monkeys
  escape-symlink-and-create/later-dir/
  escape-symlink-and-create/later-dir/elephants
  escape-symlink-and-create/later-dir
  === extracting tar file
  tar: escape-symlink-and-create/later-dir: Cannot open: File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  escape-symlink-and-create/later-dir: directory with 1 files
  = listing dir
  escape-symlink-and-create/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-symlink-and-create: directory with 4 files
  ./escape-symlink-and-create/.hg_archival.txt: file, size=172
  ./escape-symlink-and-create/README: file, size=71
  ./escape-symlink-and-create/early-dir: directory with 1 files
  ./escape-symlink-and-create/early-dir/monkeys: file, size=7
  ./escape-symlink-and-create/later-dir: directory with 1 files
  ./escape-symlink-and-create/later-dir/elephants: file, size=6
  === applying the patch
  patching symbolic link later-dir
  Invalid file name later-dir/elephants -- skipping patch
  === resulting file system state
  = reading
  files/later-dir -> ../escape
  = listing
  files/later-dir/outside
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_bad_artifact escape-create-and-symlink
  === listing tarfile
  escape-create-and-symlink/
  escape-create-and-symlink/.hg_archival.txt
  escape-create-and-symlink/README
  escape-create-and-symlink/early-dir/
  escape-create-and-symlink/early-dir/monkeys
  escape-create-and-symlink/later-dir/
  escape-create-and-symlink/later-dir/elephants
  escape-create-and-symlink/later-dir
  === extracting tar file
  escape-create-and-symlink/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  escape-create-and-symlink/later-dir: directory with 1 files
  = listing dir
  escape-create-and-symlink/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-create-and-symlink: directory with 4 files
  ./escape-create-and-symlink/.hg_archival.txt: file, size=172
  ./escape-create-and-symlink/README: file, size=71
  ./escape-create-and-symlink/early-dir: directory with 1 files
  ./escape-create-and-symlink/early-dir/monkeys: file, size=7
  ./escape-create-and-symlink/later-dir: directory with 1 files
  ./escape-create-and-symlink/later-dir/elephants: file, size=6
  === applying the patch
  patching file later-dir
  patch: later-dir: $ENOTDIR$
  patch: **** creation of later-dir failed: $ENOTDIR$
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact escape-create-and-symlink
  === listing tarfile
  escape-create-and-symlink/
  escape-create-and-symlink/.hg_archival.txt
  escape-create-and-symlink/README
  escape-create-and-symlink/early-dir/
  escape-create-and-symlink/early-dir/monkeys
  escape-create-and-symlink/later-dir/
  escape-create-and-symlink/later-dir/elephants
  escape-create-and-symlink/later-dir
  === extracting tar file
  tar: escape-create-and-symlink/later-dir: Cannot open: File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  escape-create-and-symlink/later-dir: directory with 1 files
  = listing dir
  escape-create-and-symlink/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-create-and-symlink: directory with 4 files
  ./escape-create-and-symlink/.hg_archival.txt: file, size=172
  ./escape-create-and-symlink/README: file, size=71
  ./escape-create-and-symlink/early-dir: directory with 1 files
  ./escape-create-and-symlink/early-dir/monkeys: file, size=7
  ./escape-create-and-symlink/later-dir: directory with 1 files
  ./escape-create-and-symlink/later-dir/elephants: file, size=6
  === applying the patch
  patching symbolic link later-dir
  Invalid file name later-dir/elephants -- skipping patch
  === resulting file system state
  = reading
  files/later-dir -> ../escape
  = listing
  files/later-dir/outside
  = symlink/dir status
  = existing file status
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_bad_artifact escape-symlink-and-update
  === listing tarfile
  escape-symlink-and-update/
  escape-symlink-and-update/.hg_archival.txt
  escape-symlink-and-update/README
  escape-symlink-and-update/early-dir/
  escape-symlink-and-update/early-dir/monkeys
  escape-symlink-and-update/later-dir/
  escape-symlink-and-update/later-dir/elephants
  escape-symlink-and-update/later-dir
  === extracting tar file
  escape-symlink-and-update/later-dir: Can't replace existing directory with non-directory: Directory not empty
  tar: Error exit delayed from previous errors.
  === resulting file system state
  = symlink/dir status
  escape-symlink-and-update/later-dir: directory with 1 files
  = listing dir
  escape-symlink-and-update/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-symlink-and-update: directory with 4 files
  ./escape-symlink-and-update/.hg_archival.txt: file, size=172
  ./escape-symlink-and-update/README: file, size=71
  ./escape-symlink-and-update/early-dir: directory with 1 files
  ./escape-symlink-and-update/early-dir/monkeys: file, size=7
  ./escape-symlink-and-update/later-dir: directory with 1 files
  ./escape-symlink-and-update/later-dir/elephants: file, size=14
  === applying the patch
  patching file later-dir
  File to patch: 
  No file found--skip this patch? [y] 
  1 out of 1 hunks ignored--saving rejects to Oops.rej
  === resulting file system state
  = reading
  files/later-dir -> files/later-dir not a symlink
  = listing
  ls: files/later-dir/*: $ENOTDIR$
  = symlink/dir status
  = existing file status
  babar
  = listing file system
  .: directory with 2 files
  ./escape: directory with 2 files
  ./escape/elephants: file, size=6
  ./escape/outside: file, size=4
  ./files: directory with 5 files
  ./files/.hg_archival.txt: file, size=172
  ./files/Oops.rej: file, size=32
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: file, size=9
#else
  $ test_exploit_bad_artifact escape-symlink-and-update
  === listing tarfile
  escape-symlink-and-update/
  escape-symlink-and-update/.hg_archival.txt
  escape-symlink-and-update/README
  escape-symlink-and-update/early-dir/
  escape-symlink-and-update/early-dir/monkeys
  escape-symlink-and-update/later-dir/
  escape-symlink-and-update/later-dir/elephants
  escape-symlink-and-update/later-dir
  === extracting tar file
  tar: escape-symlink-and-update/later-dir: Cannot open: File exists
  tar: Exiting with failure status due to previous errors
  === resulting file system state
  = symlink/dir status
  escape-symlink-and-update/later-dir: directory with 1 files
  = listing dir
  escape-symlink-and-update/later-dir/elephants
  = listing file system
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./escape-symlink-and-update: directory with 4 files
  ./escape-symlink-and-update/.hg_archival.txt: file, size=172
  ./escape-symlink-and-update/README: file, size=71
  ./escape-symlink-and-update/early-dir: directory with 1 files
  ./escape-symlink-and-update/early-dir/monkeys: file, size=7
  ./escape-symlink-and-update/later-dir: directory with 1 files
  ./escape-symlink-and-update/later-dir/elephants: file, size=14
  === applying the patch
  patching symbolic link later-dir
  can't find file to patch at input line 10
  Perhaps you used the wrong -p or --strip option?
  The text leading up to this was:
  --------------------------
  |diff --git a/later-dir/elephants b/later-dir/elephants
  |--- a/later-dir/elephants
  |+++ b/later-dir/elephants
  --------------------------
  File to patch: 
  Skip this patch? [y] 
  Skipping patch.
  1 out of 1 hunk ignored
  === resulting file system state
  = reading
  files/later-dir -> ../escape
  = listing
  files/later-dir/elephants
  files/later-dir/outside
  = symlink/dir status
  = existing file status
  babar
  = listing file system
  .: directory with 2 files
  ./escape: directory with 2 files
  ./escape/elephants: file, size=6
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif


Combining archive and export | patch -p 1
=========================================

We use archive to create valid files (could be a checkout), then use `hg export
| patch` to apply a patch valid in itself.

In themself, the initial archive is valid, from a valid commit. The patch has
nothing suspicious in it (but comes from a bad commit).

A recent enough version of patch don't escape through symlink, but could still
do bad things internally.

The `patch` shipped with macOS does follow the symlink out of the directory.

  $ test_exploit_combine_good_artifact () {
  >     cd $TESTTMP
  >     mkdir -p exploit-simple-$1/escape
  >     echo foo > exploit-simple-$1/escape/outside
  >     cd exploit-simple-$1
  >     hg -R $TESTTMP/$1 archive --rev "tip~1" --type tar files.tar
  >     tar xf files.tar
  >     rm files.tar
  >     echo "===" listing resulting fs before
  >     f --recurse . --type --size
  >     echo "===" reading link
  >     readlink.py files/later-dir
  >     echo "===" listing directory
  >     readlink.py files/later-dir
  >     ls files/later-dir/*
  >     echo "===" patching
  >     cd files
  >     hg -R $TESTTMP/$1 export tip | patch -p 1
  >     echo "===" listing resulting fs after
  >     cd ..
  >     f --recurse . --type --size
  >     cd $TESTTMP
  > }

#if osx
  $ test_exploit_combine_good_artifact symlink-and-create
  === listing resulting fs before
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
  === reading link
  files/later-dir -> early-dir
  === listing directory
  files/later-dir -> early-dir
  files/later-dir/monkeys
  === patching
  patching file 'later-dir/elephants'
  === listing resulting fs after
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=6
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#else
  $ test_exploit_combine_good_artifact symlink-and-create
  === listing resulting fs before
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
  === reading link
  files/later-dir -> early-dir
  === listing directory
  files/later-dir -> early-dir
  files/later-dir/monkeys
  === patching
  patching file later-dir/elephants
  === listing resulting fs after
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 2 files
  ./files/early-dir/elephants: file, size=6
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif

#if osx
  $ test_exploit_combine_good_artifact escape-symlink-and-create
  === listing resulting fs before
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
  === reading link
  files/later-dir -> ../escape
  === listing directory
  files/later-dir -> ../escape
  files/later-dir/outside
  === patching
  patching file 'later-dir/elephants'
  === listing resulting fs after
  .: directory with 2 files
  ./escape: directory with 2 files
  ./escape/elephants: file, size=6
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#else
  $ test_exploit_combine_good_artifact escape-symlink-and-create
  === listing resulting fs before
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
  === reading link
  files/later-dir -> ../escape
  === listing directory
  files/later-dir -> ../escape
  files/later-dir/outside
  === patching
  Invalid file name later-dir/elephants -- skipping patch
  === listing resulting fs after
  .: directory with 2 files
  ./escape: directory with 1 files
  ./escape/outside: file, size=4
  ./files: directory with 4 files
  ./files/.hg_archival.txt: file, size=172
  ./files/README: file, size=71
  ./files/early-dir: directory with 1 files
  ./files/early-dir/monkeys: file, size=7
  ./files/later-dir: link
#endif
