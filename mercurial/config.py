# config.py - configuration parsing for Mercurial
#
#  Copyright 2009 Olivia Mackall <olivia@selenic.com> and others
#
# This software may be used and distributed according to the terms of the
# GNU General Public License version 2 or any later version.

from __future__ import annotations

import errno
import os
import typing

from .i18n import _
from . import (
    configuration as conf_mod,
    encoding,
    error,
    util,
)
from .utils import stringutil

if typing.TYPE_CHECKING:
    from typing import Collection

    # a configuration level and the first source it is read from
    _BoundaryT = tuple[conf_mod.ConfigLevelT, bytes]

    from .interfaces.types import (
        CfgRemapT,
        CfgSectionsT,
    )

if typing.TYPE_CHECKING:
    # config hold tuple of (value, source, config_level)
    _ItemT = tuple[bytes, bytes, int]

    _SectionT = util.cowsortdict[bytes, _ItemT]
    _DataT = dict[bytes, _SectionT]

    # backup for missing value is (section, key)
    # backup for existing value is (section, key, *_ItemT)
    _BackupT = tuple[bytes, bytes] | tuple[bytes, bytes, bytes, bytes, int]


# Distance between the levels of two sources read one after the other.
#
# Consecutive sources are spaced out, leaving room to insert a source in
# between two others afterwards.
SOURCE_LEVEL_STEP = 10


def _check_round_trip(
    section: bytes, key: bytes, value: bytes, serialized: bytes
) -> None:
    """abort unless `serialized` parses back to exactly `section.key=value`"""
    parsed = config()
    try:
        parsed.parse(b'<value-check>', serialized)
        ok = parsed.items(section) == [(key, value)]
    except error.ConfigError:
        ok = False
    if not ok:
        msg = _(b"cannot store '%s.%s' value in a config file: %s")
        spec = (section, key, stringutil.pprint(value))
        raise error.InputError(msg % spec)


def _source_key(source: bytes) -> bytes:
    """return the key identifying `source` in `_source_levels`

    The same file can be reached through paths written differently (e.g.
    mixing `/` and `\\` on Windows), so the path is normalized. The source
    attached to the values is kept as is, since it is displayed.
    """
    return util.normpath(source)


class config:
    def __init__(self, data: config | None = None):
        self._current_source_level: int = 0
        self._data: _DataT = {}
        self._unset: list[tuple[bytes, bytes]] = []
        # levels of every source we ever saw, see `_register_source`
        #
        # Hold a set of levels, because a source with include will spawn
        # multiple levels.
        self._source_levels: dict[bytes, set[int]] = {}
        if data:
            for k, base in data._data.items():
                v: _SectionT = base.copy()
                self._data[k] = v
            self._source_levels = {
                source: set(levels)
                for source, levels in data._source_levels.items()
            }
            next_level = data._current_source_level + SOURCE_LEVEL_STEP
            self._current_source_level = next_level

    def new_source(self, source: bytes | None = None) -> None:
        """increment the source counter

        This is used to define source priority when reading

        A `source` that provides no value of its own can be given, to
        record it anyway.
        """
        self._current_source_level += SOURCE_LEVEL_STEP
        if source is not None:
            self._register_source(source)

    def _register_source(self, source: bytes) -> None:
        """record that `source` was seen at the current source level

        Every source is recorded, including the ones that provided no value
        at all (an empty configuration file for example), so that the
        priority of a source is known without having to find an item coming
        from it.

        >>> cfg = config()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-a',
        ...     b'[one]\\n'
        ...     b'key = a\\n',
        ... )
        >>> cfg.new_source()
        >>> cfg.parse(b'empty-file', b'')
        >>> cfg.new_source()
        >>> cfg.set(b'ui', b'editor', b'vi', b'$EDITOR')
        >>> for src, lvls in sorted(cfg._source_levels.items()):
        ...     print(src, lvls)
        b'$EDITOR' {30}
        b'empty-file' {20}
        b'file-a' {10}


        Reading a source again records the new level too:

        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-a',
        ...     b'[two]\\n'
        ...     b'key = b\\n',
        ... )
        >>> sorted(cfg._source_levels[b'file-a'])
        [10, 40]


        Reading a source spans several levels when it includes another one,
        the included source sitting in between:

        (the actual include logic is dealt with by `read`, not `parse`, but
        `read` access the read file systen, so we have to simulate it. redoing
        some of the work. This is "okay" as this test make sure "duplicated"
        source are recorded multiple time.)

        >>> cfg = config()
        >>> def include(path, remap=None, sections=None):
        ...     cfg.new_source()
        ...     cfg.parse(
        ...         path,
        ...         b'[one]\\n'
        ...         b'key = from-include\\n',
        ...     )
        ...     cfg.new_source()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-a',
        ...     b'%include file-b\\n'
        ...     b'[one]\\n'
        ...     b'key = a\\n',
        ...     include=include,
        ... )
        >>> sorted(cfg._source_levels[b'file-a'])
        [10, 30]
        >>> sorted(cfg._source_levels[b'file-b'])
        [20]

        Each include is accounted for, so a source including two others
        spans four levels, two of them its own:

        >>> cfg = config()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-a',
        ...     b'%include file-b\\n'
        ...     b'[one]\\n'
        ...     b'key = a\\n'
        ...     b'%include file-c\\n',
        ...     include=include,
        ... )
        >>> sorted(cfg._source_levels[b'file-a'])
        [10, 30, 50]
        >>> sorted(cfg._source_levels[b'file-b'])
        [20]
        >>> sorted(cfg._source_levels[b'file-c'])
        [40]


        Values set without a source are not recorded:

        >>> cfg.set(b'one', b'key', b'c')
        >>> sorted(cfg._source_levels)
        [b'file-a', b'file-b', b'file-c']
        """
        if not source:
            return
        levels = self._source_levels.setdefault(_source_key(source), set())
        levels.add(self._current_source_level)

    def insert_source_before(self, source: bytes, reference: bytes) -> None:
        """make `source` known, just below `reference`

        This declares a source that was not read, so that values can be
        attached to it (see `set_at_source`) at proper level: above
        everything read before `reference`, but below `reference` itself.

        This is meant to insert machine managed file before the traditional
        config file it get inserted into.

        Nothing happens if `source` is already known.

        >>> cfg = config()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-a',
        ...     b'[one]\\n'
        ...     b'key = a\\n',
        ... )
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'file-b',
        ...     b'[one]\\n'
        ...     b'key = b\\n',
        ... )
        >>> cfg.insert_source_before(b'file-b-managed', b'file-b')
        >>> sorted(cfg._source_levels[b'file-b-managed'])
        [19]

        The level is left alone for a source we already know about:

        >>> cfg.insert_source_before(b'file-b-managed', b'file-a')
        >>> sorted(cfg._source_levels[b'file-b-managed'])
        [19]

        Different spellings of the same path refer to the same source:

        >>> cfg.new_source()
        >>> cfg.parse(b'dir/file-c', b'')
        >>> cfg.insert_source_before(b'dir//file-c-managed', b'dir/./file-c')
        >>> sorted(cfg._source_levels[b'dir/file-c-managed'])
        [29]
        """
        source_key = _source_key(source)
        if source_key in self._source_levels:
            return
        reference_levels = self._source_levels.get(_source_key(reference))
        if reference_levels is None:
            msg = b'inserting before an unknown source: %s' % reference
            raise error.ProgrammingError(msg)
        self._source_levels[source_key] = {min(reference_levels) - 1}

    def copy(self) -> config:
        return config(self)

    def __contains__(self, section: bytes) -> bool:
        return section in self._data

    def hasitem(self, section: bytes, item: bytes) -> bool:
        return item in self._data.get(section, {})

    def __getitem__(self, section: bytes) -> dict[bytes, _ItemT]:
        return self._data.get(section, {})

    def __iter__(self) -> typing.Iterator[bytes]:
        yield from self.sections()

    def update(self, src: config) -> None:
        current_level = self._current_source_level
        current_level += SOURCE_LEVEL_STEP
        for s, n in src._unset:
            ds = self._data.get(s, None)
            if ds is not None and n in ds:
                self._data[s] = ds.preparewrite()
                del self._data[s][n]
        # import the value from `src`, all config level are shifted by
        # `current_level` to ensure the imported value overwrite the
        # pre-existing one.
        for s in src:
            ds = self._data.get(s, None)
            if ds:
                self._data[s] = ds.preparewrite()
            else:
                self._data[s] = util.cowsortdict()
            for k, v in src._data[s].items():
                value, source, level = v
                level += current_level
                self._data[s][k] = (value, source, level)
        # now that the value are imported, we need to also import the
        # `source_levels` value. Shifted in the same way.
        for source_name, source_levels in src._source_levels.items():
            shifted = {level + current_level for level in source_levels}
            self._source_levels.setdefault(source_name, set()).update(shifted)
        # now adjust the next level to be above everything we just imported.
        next_level = current_level + src._current_source_level
        next_level += SOURCE_LEVEL_STEP
        self._current_source_level = next_level

    def _get(self, section: bytes, item: bytes) -> _ItemT | None:
        return self._data.get(section, {}).get(item)

    def get(
        self,
        section: bytes,
        item: bytes,
        default: bytes | None = None,
    ) -> bytes | None:
        result = self._get(section, item)
        if result is None:
            return default
        return result[0]

    def backup(self, section: bytes, key: bytes) -> _BackupT:
        """return a tuple allowing restore to reinstall a previous value

        The main reason we need it is because it handles the "no data" case.
        """
        try:
            item = self._data[section][key]
        except KeyError:
            return (section, key)
        else:
            return (section, key) + item

    def source(self, section: bytes, item: bytes) -> bytes:
        result = self._get(section, item)
        if result is None:
            return b""
        return result[1]

    def level(self, section: bytes, item: bytes) -> int | None:
        result = self._get(section, item)
        if result is None:
            return None
        return result[2]

    def sections(self) -> list[bytes]:
        return sorted(self._data.keys())

    def items(self, section: bytes) -> list[tuple[bytes, bytes]]:
        items = self._data.get(section, {}).items()
        return [(k, v[0]) for (k, v) in items]

    def set(
        self,
        section: bytes,
        item: bytes,
        value: bytes,
        source: bytes = b"",
    ) -> None:
        """install `value` for `section.item`, at the current source level"""
        assert not isinstance(
            section, str
        ), b'config section may not be unicode strings on Python 3'
        assert not isinstance(
            item, str
        ), b'config item may not be unicode strings on Python 3'
        assert not isinstance(
            value, str
        ), b'config values may not be unicode strings on Python 3'
        self._register_source(source)
        self._set_item(section, item, value, source)

    def set_at_source(
        self,
        section: bytes,
        item: bytes,
        value: bytes,
        source: bytes,
        higher_level_boundaries: Collection[_BoundaryT] = (),
    ) -> conf_mod.Shadowing | None:
        """set a value as if it came from `source`

        Unlike `set`, the value is not installed at the current level but at
        the level of `source`, so that anything read after `source` keeps
        precedence over it, as it would on the next configuration read. The
        value is not installed at all in that case.

        `higher_level_boundaries` pairs each configuration level read after
        the one we write (user, repository, …) with the first source it is
        read from, in read order. It tells where these levels start, so
        that a definition from one of them is reported as
        `SHADOW.HIGHER_LEVEL`, with the level it belongs to.

        Return what hides the new value, None when it is the one in use.
        Return None when the value is the one in use, or the item that
        shadows it, as a Shadowing object.


        >>> cfg = config()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'user-rc',
        ...     b'[one]\\n'
        ...     b'key = from-user\\n',
        ... )
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'repo-rc',
        ...     b'[one]\\n'
        ...     b'repo-key = from-repo\\n',
        ... )
        >>> cfg.insert_source_before(b'user-rc-managed', b'user-rc')


        Value at higher level shadow the insert of a lower one.

        >>> cfg.set_at_source(b'one', b'key', b'managed', b'user-rc-managed')
        Shadowing(b'from-user', b'user-rc:2', SHADOW.SAME_LEVEL, None)
        >>> cfg.get(b'one', b'key')
        b'from-user'

        Value at lower level are overriden by a lower one.

        >>> cfg.set_at_source(
        ...     b'one',
        ...     b'other',
        ...     b'managed',
        ...     b'user-rc-managed',
        ... )
        >>> cfg.get(b'one', b'other')
        b'managed'

        The shadowing definition can come from a higher configuration level,
        which the caller tells us about:

        >>> cfg.set_at_source(
        ...     b'one',
        ...     b'repo-key',
        ...     b'managed',
        ...     b'user-rc-managed',
        ...     higher_level_boundaries=[('repo', b'repo-rc')],
        ... )
        Shadowing(b'from-repo', b'repo-rc:2', SHADOW.HIGHER_LEVEL, 'repo')

        A boundary spelled differently still matches the source it names:

        >>> cfg.set_at_source(
        ...     b'one',
        ...     b'repo-key',
        ...     b'managed',
        ...     b'user-rc-managed',
        ...     higher_level_boundaries=[('repo', b'dir/../repo-rc')],
        ... )
        Shadowing(b'from-repo', b'repo-rc:2', SHADOW.HIGHER_LEVEL, 'repo')
        """
        levels = self._source_levels.get(_source_key(source))
        if levels is None:
            msg = b'setting a value on an unknown source: %s' % source
            raise error.ProgrammingError(msg)
        # a source that spans multiple levels holds its own values at the
        # last one (the earlier ones cover what it includes).
        level = max(levels)
        shadowing = self.find_shadow(
            section,
            item,
            source,
            higher_level_boundaries=higher_level_boundaries,
        )
        # If an higher level value shadow the one we try to add, don't update
        # the config and return that value.
        #
        # Note: if a backup existed for this value that would be impacted by
        # this `set_at_source`, it will not be visible to `restore`.
        if shadowing is None:
            self._set_item(section, item, value, source, level=level)
        return shadowing

    def find_shadow(
        self,
        section: bytes,
        item: bytes,
        source: bytes,
        higher_level_boundaries: Collection[_BoundaryT] = (),
    ) -> conf_mod.Shadowing | None:
        """return what hides a value defined by `source`, if anything

        Anything read after `source` has precedence over what it defines, so
        such a definition is reported, as a Shadowing object. Nothing is
        installed in the config, see `set_at_source` for that.

        `higher_level_boundaries` is used as in `set_at_source`.

        >>> cfg = config()
        >>> cfg.new_source()
        >>> cfg.parse(
        ...     b'user-rc',
        ...     b'[one]\\n'
        ...     b'key = from-user\\n',
        ... )
        >>> cfg.insert_source_before(b'user-rc-managed', b'user-rc')

        A value read later hides what `source` defines:

        >>> cfg.find_shadow(b'one', b'key', b'user-rc-managed')
        Shadowing(b'from-user', b'user-rc:2', SHADOW.SAME_LEVEL, None)

        Nothing is reported for an item no later source defines:

        >>> cfg.find_shadow(b'one', b'other', b'user-rc-managed') is None
        True
        """
        levels = self._source_levels.get(_source_key(source))
        if levels is None:
            msg = b'looking for a shadow on an unknown source: %s' % source
            raise error.ProgrammingError(msg)
        # a source that spans multiple levels holds its own values at the
        # last one (the earlier ones cover what it includes).
        level = max(levels)
        existing = self._get(section, item)
        if existing is None or existing[2] <= level:
            return None
        e_value, e_source, e_level = existing
        status = conf_mod.SHADOW.SAME_LEVEL
        config_level = None
        # the boundaries come in read order, so the last one the definition
        # sits after is the level it belongs to.
        for lvl, boundary_source in higher_level_boundaries:
            boundary = self._source_levels.get(_source_key(boundary_source))
            if boundary is not None and e_level >= min(boundary):
                status = conf_mod.SHADOW.HIGHER_LEVEL
                config_level = lvl
        return conf_mod.Shadowing(e_value, e_source, status, config_level)

    def _set_item(
        self,
        section: bytes,
        item: bytes,
        value: bytes,
        source: bytes,
        level: int | None = None,
    ) -> None:
        """install `value` for `section.item`, at `level`

        The current source level is used when no level is given.

        Internal function, use `set(…)` instead.
        """
        if level is None:
            level = self._current_source_level
        if section not in self:
            self._data[section] = util.cowsortdict()
        else:
            self._data[section] = self._data[section].preparewrite()
        self._data[section][item] = (value, source, level)

    def remove_item(self, section: bytes, item: bytes) -> bool:
        """drop an item from the config, telling whether it was there

        Important note:

        Only this definition is dropped, so a value this one was
        shadowing is not restored and will only be visible when the
        configuration is read again.

        This is a limitation of the current config implementation in Python.
        Not design choice. The Rust implemention doesn't have the same
        limitation. When the Rust config gain similar feature it should use the
        more correct behavior of restoring previously shadowed value.

        >>> cfg = config()
        >>> cfg.set(b'one', b'key', b'value')
        >>> cfg.remove_item(b'one', b'key')
        True
        >>> cfg.get(b'one', b'key') is None
        True

        Removing an unknown item is harmless:

        >>> cfg.remove_item(b'one', b'key')
        False
        >>> cfg.remove_item(b'unknown', b'key')
        False
        """
        if not self.hasitem(section, item):
            return False
        self._data[section] = self._data[section].preparewrite()
        del self._data[section][item]
        return True

    def alter(self, section: bytes, key: bytes, new_value: bytes) -> None:
        """alter a value without altering its source or level

        This method is meant to be used by `ui.fixconfig` only."""
        item = self._data[section][key]
        size = len(item)
        new_item = (new_value,) + item[1:]
        assert len(new_item) == size
        self._data[section][key] = new_item

    def restore(self, data: _BackupT) -> None:
        """restore data returned by self.backup"""
        if len(data) != 2:
            # restore old data
            section, key = data[:2]
            item = data[2:]
            self._data[section] = self._data[section].preparewrite()
            self._data[section][key] = item
        else:
            # no data before, remove everything
            #
            # (the range usage ([:2]) helps pytype and `restore` is not used
            # often enough for the performance impact to matter.)
            section, item = data[:2]
            if section in self._data:
                self._data[section].pop(item, None)

    def parse(
        self,
        src: bytes,
        data: bytes,
        sections: CfgSectionsT | None = None,
        remap: CfgRemapT | None = None,
        include=None,
    ) -> None:
        sectionre = util.re.compile(br'\[([^\[]+)\]')
        itemre = util.re.compile(br'([^=\s][^=]*?)\s*=\s*(.*\S|)')
        contre = util.re.compile(br'\s+(\S|\S.*\S)\s*$')
        emptyre = util.re.compile(br'(;|#|\s*$)')
        commentre = util.re.compile(br'(;|#)')
        unsetre = util.re.compile(br'%unset\s+(\S+)')
        includere = util.re.compile(br'%include\s+(\S|\S.*\S)\s*$')
        section = b""
        item = None
        line = 0
        cont = False

        self._register_source(src)

        if remap:
            section = remap.get(section, section)

        for l in data.splitlines(True):
            line += 1
            if line == 1 and l.startswith(b'\xef\xbb\xbf'):
                # Someone set us up the BOM
                l = l[3:]
            if cont:
                if commentre.match(l):
                    continue
                m = contre.match(l)
                if m:
                    if sections and section not in sections:
                        continue
                    v = self.get(section, item) + b"\n" + m.group(1)
                    self._set_item(section, item, v, b"%s:%d" % (src, line))
                    continue
                item = None
                cont = False
            m = includere.match(l)

            if m and include:
                expanded = util.expandpath(m.group(1))
                try:
                    include(expanded, remap=remap, sections=sections)
                except OSError as inst:
                    if inst.errno != errno.ENOENT:
                        raise error.ConfigError(
                            _(b"cannot include %s (%s)")
                            % (expanded, encoding.strtolocal(inst.strerror)),
                            b"%s:%d" % (src, line),
                        )
                # the include consumed levels of its own, the rest of `src`
                # belongs to a new one.
                self._register_source(src)
                continue
            if emptyre.match(l):
                continue
            m = sectionre.match(l)
            if m:
                section = m.group(1)
                if remap:
                    section = remap.get(section, section)
                if section not in self:
                    self._data[section] = util.cowsortdict()
                continue
            m = itemre.match(l)
            if m:
                item = m.group(1)
                cont = True
                if sections and section not in sections:
                    continue
                self._set_item(
                    section,
                    item,
                    m.group(2),
                    b"%s:%d" % (src, line),
                )
                continue
            m = unsetre.match(l)
            if m:
                name = m.group(1)
                if sections and section not in sections:
                    continue
                if self.get(section, name) is not None:
                    self._data[section] = self._data[section].preparewrite()
                    del self._data[section][name]
                self._unset.append((section, name))
                continue

            message = l.rstrip()
            if l.startswith(b' '):
                message = b"unexpected leading whitespace: %s" % message
            raise error.ConfigError(message, (b"%s:%d" % (src, line)))

    def serialize(self) -> bytes:
        """serialize the config content to bytes

        The output can be parsed back into an equivalent config object.

        (except for "%include" and "%unset" which are not visible to the
        config object so far.)

        Values holding newlines are emitted as continuation lines.

        The file format cannot represent every byte sequence (for example a
        value with an empty inner line, or a carriage return). Such an item
        is rejected with an InputError rather than producing content that
        would not parse back to it.

        ### Basic tests
        >>> cfg = config()
        >>> cfg.set(b'ui', b'username', b'Babar')
        >>> cfg.set(b'ui', b'editor', b'emacs')
        >>> cfg.set(b'alias', b'log-x', b'log -G')
        >>> print(cfg.serialize().decode('ascii'), end='')
        [alias]
        log-x = log -G
        [ui]
        editor = emacs
        username = Babar

        ### Multi-line tests
        >>> cfg.set(b'ui', b'multi-line', b'the first line\\nand another one')
        >>> print(cfg.serialize().decode('ascii'), end='')
        [alias]
        log-x = log -G
        [ui]
        editor = emacs
        multi-line = the first line
          and another one
        username = Babar

        ### Round trip test
        >>> round_tripped = config()
        >>> round_tripped.parse(b'<serialized>', cfg.serialize())
        >>> round_tripped.serialize() == cfg.serialize()
        True

        ### Unrepresentable values
        >>> bad = config()
        >>> bad.set(b'ui', b'broken', b'first\\n\\nthird')
        >>> bad.serialize()
        Traceback (most recent call last):
          ...
        mercurial.error.InputError: cannot store 'ui.broken' value in a config file: 'first\\n\\nthird'
        """
        chunks = []
        for section in self.sections():
            header = b"[%s]\n" % section
            chunks.append(header)
            for key, value in sorted(self.items(section)):
                escaped = value.replace(b'\n', b'\n  ')
                item = b"%s = %s\n" % (key, escaped)
                _check_round_trip(section, key, value, header + item)
                chunks.append(item)
        return b"".join(chunks)

    def read(
        self,
        path: bytes,
        fp=None,
        sections: CfgSectionsT | None = None,
        remap: CfgRemapT | None = None,
    ) -> None:
        self.new_source()
        if not fp:
            fp = util.posixfile(path, b'rb')
        assert (
            getattr(fp, 'mode', 'rb') == 'rb'
        ), b'config files must be opened in binary mode, got fp=%r mode=%r' % (
            fp,
            fp.mode,
        )

        dir = os.path.dirname(path)

        def include(
            rel: bytes,
            remap: CfgRemapT | None,
            sections: CfgSectionsT | None,
        ) -> None:
            abs = os.path.normpath(os.path.join(dir, rel))
            self.read(abs, remap=remap, sections=sections)
            # anything after the include has a higher level
            self.new_source()

        self.parse(
            path, fp.read(), sections=sections, remap=remap, include=include
        )


def parse_single_key(spec: bytes) -> conf_mod.ConfigKeyT:
    """parse a ``section.name`` specification into a pair

    Whitespaces around the specification are stripped.

    A ``ValueError`` is raised for malformed specifications.

    >>> parse_single_key(b'ui.username')
    (b'ui', b'username')
    >>> parse_single_key(b' ui.username ')
    (b'ui', b'username')

    The name part may contain dots:

    >>> parse_single_key(b'alias.log.short')
    (b'alias', b'log.short')

    Malformed specifications are rejected:

    >>> parse_single_key(b'username')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'username'
    >>> parse_single_key(b'.username')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'.username'
    >>> parse_single_key(b'ui.username=Babar')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'ui.username=Babar'
    """
    key = spec.strip()
    if b'=' in key:
        raise ValueError('malformed config specification: %r' % spec)
    if b'.' not in key:
        raise ValueError('malformed config specification: %r' % spec)
    section, name = key.split(b'.', 1)
    if not section or not name:
        raise ValueError('malformed config specification: %r' % spec)
    return (section, name)


def parse_single_arg(spec: bytes) -> conf_mod.ConfigSpecT:
    """parse a ``section.name=value`` specification into a triplet

    Whitespaces around the ``section.name`` part and around the value are
    stripped.

    A ``ValueError`` is raised for malformed specifications.

    >>> parse_single_arg(b'ui.username=Babar')
    (b'ui', b'username', b'Babar')
    >>> parse_single_arg(b' ui.username = Babar the king ')
    (b'ui', b'username', b'Babar the king')

    The name part may contain dots and the value may be empty:

    >>> parse_single_arg(b'alias.log.short=')
    (b'alias', b'log.short', b'')

    Malformed specifications are rejected:

    >>> parse_single_arg(b'ui.username')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'ui.username'
    >>> parse_single_arg(b'username=Babar')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'username=Babar'
    >>> parse_single_arg(b'.username=Babar')
    Traceback (most recent call last):
        ...
    ValueError: malformed config specification: b'.username=Babar'
    """
    if b"=" not in spec:
        raise ValueError('malformed config specification: %r' % spec)
    key, value = spec.split(b'=', 1)
    try:
        section, name = parse_single_key(key)
    except ValueError:
        # the key alone is not what we were handed, so report the whole
        # specification instead.
        raise ValueError('malformed config specification: %r' % spec)
    return (section, name, value.strip())
