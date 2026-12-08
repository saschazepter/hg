# docket - code related to revlog "docket"
#
# Copyright 2021 Pierre-Yves David <pierre-yves.david@octobus.net>
#
# This software may be used and distributed according to the terms of the
# GNU General Public License version 2 or any later version.

### Revlog docket file
#
# The revlog is stored on disk using multiple files:
#
# * a small docket file, containing metadata and a pointer,
#
# * an index file, containing fixed width information about revisions,
#
# * a data file, containing variable width data for these revisions,

from __future__ import annotations

import struct
import typing

from typing import (
    BinaryIO,
    Dict,
    Iterator,
    Optional,
    TypedDict,
)

from ..interfaces.types import (
    HgPathT,
    RevnumT,
    VfsT,
)

from ..thirdparty import attr
from .. import error, revlogutils, util
from ..utils import docket as docket_mod

from . import (
    constants,
)

if typing.TYPE_CHECKING:
    import attr


make_uid = docket_mod.make_uid


# Docket format
#
# Fixed size header:
S_HEADER = struct.Struct(
    # * 4 bytes: revlog version
    #          |   This is mandatory as docket must be compatible with the
    #          |    previous revlog index header.
    constants.INDEX_HEADER_FMT
    # * 1 byte:  default compression header
    + b's'
    # * 1 byte:  number of current uuids (A)
    + b'B'
    # * 1 byte:  number of pending uuids (B)
    + b'B'
    # * 1 byte:  number of outdated uuids (C)
    + b'B'
)
# "current" section:
# * A groups of:
#   * 1 byte:  file type for each entry
#   * 8 bytes: size for each entry
#   * UID_SIZE bytes: uuis for each entry
#
# * B groups of:
#   * 1 byte:  file type for each ENTRY
#   * 8 bytes: size for each entry
#   * UID_SIZE bytes: uuis for each entry
S_ENTRY = struct.Struct('>BQ%ds' % docket_mod.UID_SIZE)  # and U bytes
# "outdated" section:
# * C group of:
#   * 1 byte:  file type for each ENTRYy
#   * UID_SIZE bytes: uuis for each entry
S_OLD_ENTRY = struct.Struct('>B%ds' % docket_mod.UID_SIZE)  # and U bytes

UidT = int

FileType = constants.V2FileType
EXT = constants.V2_FILE_TYPE_EXT

_UuidT = bytes
"""type alias that helps to clarify type signature"""


@attr.s
class BlockInfo:
    """hold attributes of a index/data block tracked by a docket"""

    uuid = attr.ib(type=_UuidT)
    """The uuid used for that data block"""

    radix = attr.ib(type=HgPathT)
    """The radix of the revlog this block belongs to"""

    file_type = attr.ib(type=FileType)
    """The type of data held in that block"""

    end = attr.ib(type=int, default=0)
    """The number of bytes marking the end of the active data"""

    immutable_end = attr.ib(type=int, default=0)
    """The number of bytes that are can't be mutated

    This is the part of the file that is accessible to other process and can't
    be mutated.
    """

    write_handle = attr.ib(
        type=Optional[BinaryIO],
        default=None,
        eq=False,
        repr=False,
    )
    """The file handle used to write to that block, if any

    Only set while the revlog is writing, never serialized nor copied.
    """

    @util.propertycache
    def path(self) -> HgPathT:
        """The path of the file holding that data block"""
        return file_path(self.file_type, self.radix, self.uuid)

    def serialize(self) -> bytes:
        return S_ENTRY.pack(
            int(self.file_type),
            self.end,
            self.uuid,
        )

    @staticmethod
    def deserialize(data: bytes, radix: HgPathT) -> BlockInfo:
        pieces = S_ENTRY.unpack(data)
        return BlockInfo(
            uuid=pieces[2],
            radix=radix,
            file_type=FileType(pieces[0]),
            end=pieces[1],
            immutable_end=pieces[1],
        )

    def freeze(self) -> BlockInfo:
        """Mark the pending data as immutable

        To be used when data are persisted on disk at transaction end.

        Return a copy of the object to keep as the new reference
        """
        # mark the previously pending data as immutable
        self.immutable_end = self.end
        # return a copy of the object to be used as reference. Using the same
        # object for reference and current data would mean mutating the
        # reference when we mutate the current data.
        return BlockInfo(
            uuid=self.uuid,
            radix=self.radix,
            file_type=self.file_type,
            end=self.end,
            immutable_end=self.immutable_end,
        )

    def is_pending_offset(self, offset: int) -> bool:
        """True if the data at `offset` in this block can be mutated

        This is the case for data written since the last time the docket was
        committed to disk, other processes cannot see them yet.
        """
        return self.immutable_end <= offset

    def set_end(self, docket: RevlogDocket, new_end: int) -> None:
        """set the end of the active data of this block

        `docket` is the docket holding this block, it checks the update is
        allowed and tracks that it needs to be written.
        """
        docket._check_writable()
        assert docket._current.get(self.file_type) is self
        if new_end != self.end:
            self.end = new_end
            docket._dirty = True


def file_path(file_type: FileType, radix: bytes, uuid: bytes) -> bytes:
    """compute a file path from a revlog radix, a uuid and a file type"""
    return b"%s-%s.%s" % (radix, uuid, EXT[file_type])


_BlockIndexT = Dict[FileType, BlockInfo]
"""Type alias to simplify and align definitions"""


class RevlogDocket:
    """metadata associated with revlog"""

    # short hand to avoid having to import the module all around
    FT = FileType

    _initial: _BlockIndexT | None
    _current: _BlockIndexT

    def __init__(
        self,
        vfs: VfsT,
        radix: HgPathT,
        file_path: HgPathT,
        use_pending: bool = False,
        version_header: int | None = None,
        default_compression_header: revlogutils.CompModeT | None = None,
        blocks: tuple[_BlockIndexT, _BlockIndexT] | None = None,
        pending: _BlockIndexT | None = None,
        outdated_uuids: list[tuple[FileType, _UuidT]] | None = None,
    ):
        assert version_header is not None
        self._version_header: int = version_header
        self._dirty: bool = False
        self._radix: HgPathT = radix
        self._path: HgPathT = file_path
        self._opener: VfsT = vfs
        self._initial: _BlockIndexT | None = None
        if blocks is None:
            base, pending = {}, {}
            has_pending = False
        else:
            base, pending = blocks
            # if the pending data are different from the current data, we are
            # reading a docket written during a pending transaction by another
            # "process". We can't start updating data with such docket as we
            # need to let the other process commit or rollback its transaction
            # first. We will have to reload the docket with up to date
            # information at that time.
            #
            # This means we have three case overall:
            # - explicit use of `pending` data:
            #   → read only use of  "pending"   data.
            # - reading data that highlight another writer active:
            #   → read only use of "current" data.
            # - base == pending:
            #   →  read write, base will not change, we will write the updated
            #   version as pending.
            has_pending = base != pending

            if has_pending:
                for ft, block in sorted(base.items()):
                    assert ft in pending
                    if pending[ft].uuid == block.uuid:
                        assert block.end <= pending[ft].end

        if use_pending:
            self._current = pending
        elif has_pending:
            self._current = base
        else:
            self._initial = base
            self._current = pending

        if outdated_uuids is None:
            outdated_uuids = []
        self._outdated_uuids: list[tuple[FileType, _UuidT]] = outdated_uuids
        assert default_compression_header is not None
        self.default_compression_header = default_compression_header

    @util.propertycache
    def _read_only(self) -> bool:
        return self._initial is None

    def _check_writable(self) -> None:
        """raise a ProgrammingError if this docket cannot be updated"""
        if self._read_only:
            msg = b'updating read-only docket: %s'
            msg %= self._path
            raise error.ProgrammingError(msg)

    @util.propertycache
    def active_fts(self) -> tuple[FileType]:
        """The list of active file types for the revlog variant of this docket

        Ordering matter as this will control the order in which they will be
        open, and close.

        It seems like good hygiene to keep consistent in terms of data
        referencing each other (e.g, making sure we open indexes first and close
        them last.). However unlinke revlog-v1 where this was a hard
        requirements, the docket used here should garantee that we ever only
        access consistent data (as long as the docket is open first, and written
        last, as it should be)

        Regardless of consistency, keeping the order consistent makes testing
        and debugging simpler.
        """
        features = constants.FEATURES_BY_VERSION[self._version_header]
        return tuple(sorted(features['active_file_types']))

    @util.propertycache
    def index_fts(self) -> tuple[FileType]:
        return tuple(ft for ft in self.active_fts if ft.is_index)

    def docket_path(self) -> HgPathT:
        """file path of that docket"""
        return self._path

    def get_index_block(self, file_type: FileType, rev: RevnumT) -> BlockInfo:
        """return the block holding the `file_type` index entry for `rev`

        There is a single block per file type for now, so `rev` is ignored.
        """
        assert file_type.is_index, file_type
        return self._ensure_block(file_type)

    def all_index_blocks(self, file_type: FileType) -> list[BlockInfo]:
        """return all the blocks holding `file_type` index entries

        The blocks are returned in offset order. There is a single block per
        file type for now.
        """
        assert file_type.is_index, file_type
        return [self._ensure_block(file_type)]

    def get_data_block(self, file_type: FileType) -> BlockInfo:
        """return the block new `file_type` data get appended to"""
        assert not file_type.is_index, file_type
        return self._ensure_block(file_type)

    def _ensure_block(self, file_type: FileType) -> BlockInfo:
        """return the current `file_type` block, creating it if missing

        A newly created block is empty and gets a new uid.
        """
        block = self._current.get(file_type)
        if block is None:
            block = BlockInfo(
                uuid=make_uid(),
                radix=self._radix,
                file_type=file_type,
            )
            self._current[file_type] = block
        return block

    def segments(self, file_type: FileType) -> list[tuple[HgPathT, int, int]]:
        """return the (path, start, end) of all files holding `file_type` data

        `start` and `end` are offsets in the `file_type` data, `end` being
        exclusive. The segments are returned in offset order.
        """
        block = self._ensure_block(file_type)
        return [(block.path, 0, block.end)]

    def replace_block(self, block: BlockInfo) -> BlockInfo:
        """replace `block` by a new block stored in a new file

        The new block has the same end as `block`, whose file is moved to the
        "older" list. The caller is responsible for filling the new file.

        Return the new block."""
        self._check_writable()
        file_type = block.file_type
        # sanity check until we start getting more block per ft.
        assert self._current.get(file_type) is block
        # XXX if the old size is 0, we could skip adding it and delete it on
        # XXX the spot.
        new_uuid = make_uid()
        assert new_uuid != block.uuid
        self._outdated_uuids.append((file_type, block.uuid))
        new = BlockInfo(
            uuid=new_uuid,
            radix=self._radix,
            file_type=file_type,
            end=block.end,
        )
        self._current[file_type] = new
        self._dirty = True
        return new

    def old_filepaths(self) -> Iterator[HgPathT]:
        """yield file path to older index files associated to this docket"""
        # very simplistic version at first
        for file_type, uuid in self._outdated_uuids:
            yield file_path(file_type, self._radix, uuid)

    def write(
        self,
        transaction,
        pending: bool = False,
        stripping: bool = False,
    ) -> bool:
        """write the modification of disk if any

        This make the new content visible to all process"""
        if not self._dirty:
            return False
        else:
            if self._read_only:
                msg = b'writing read-only docket: %s'
                msg %= self._path
                raise error.ProgrammingError(msg)
            if not stripping:
                # XXX we could, leverage the docket while stripping. However it
                # is not powerfull enough at the time of this comment
                transaction.addbackup(self._path, location=b'store')
            if not pending:
                self._initial = {
                    k: v.freeze() for (k, v) in self._current.items()
                }
            with self._opener(self._path, mode=b'w', atomictemp=True) as f:
                f.write(self._serialize(pending=pending))
            # if pending we still need to the write final data eventually
            #
            # We could maybe have a `_dirty_pending` attribut to avoid
            # rewriting the same pending data over and over.
            self._dirty = pending
            return True

    def _serialize(self, pending: bool = False) -> bytes:
        data = (
            self._version_header,
            self.default_compression_header,
            # currently fixed to index, data, sidedata
            len(self._initial),
            len(self._current),
            len(self._outdated_uuids),
        )
        s = []
        s.append(S_HEADER.pack(*data))

        for _ft, block in sorted(self._initial.items()):
            s.append(block.serialize())

        for _ft, block in sorted(self._current.items()):
            s.append(block.serialize())

        for ft, uuid in self._outdated_uuids:
            s.append(S_OLD_ENTRY.pack(ft, uuid))
        return b''.join(s)


def default_docket(
    vfs,
    radix,
    file_path,
    configs,
    version_header,
) -> RevlogDocket | None:
    """given a revlog version a new docket object for the given revlog"""
    rl_version = version_header & 0xFFFF
    if rl_version not in (constants.REVLOGV2, constants.CHANGELOGV2):
        return None
    comp = util.compengines[configs.feature.compression_engine].revlogheader()
    docket = RevlogDocket(
        vfs,
        radix,
        file_path,
        version_header=version_header,
        default_compression_header=comp,
    )
    docket._dirty = True
    return docket


class _DocketArgsT(TypedDict):
    version_header: int
    default_compression_header: int
    blocks: tuple[_BlockIndexT, _BlockIndexT]
    outdated_uuids: list[tuple[FileType, _UuidT]]


def parse_docket_args(data, radix) -> _DocketArgsT:
    """given some docket data return the argument to initialize a docket"""
    header = S_HEADER.unpack(data[: S_HEADER.size])

    # this is a mutable closure capture used in `get_data`
    offset = [S_HEADER.size]

    def get_data(size) -> bytes:
        """utility closure to access the `size` next bytes"""
        if offset[0] + size > len(data):
            # XXX better class
            msg = b"docket is too short, expected %d got %d"
            msg %= (offset[0] + size, len(data))
            raise error.Abort(msg)
        raw = data[offset[0] : offset[0] + size]
        offset[0] += size
        return raw

    iheader = iter(header)

    version_header = next(iheader)
    default_compression_header = next(iheader)

    current_count = next(iheader)
    pending_count = next(iheader)
    outdated_count = next(iheader)

    current_data = {}
    for __ in range(0, current_count):
        block = BlockInfo.deserialize(get_data(S_ENTRY.size), radix)
        current_data[block.file_type] = block

    pending_data = {}
    for __ in range(0, pending_count):
        block = BlockInfo.deserialize(get_data(S_ENTRY.size), radix)
        pending_data[block.file_type] = block

    older_uuids = []
    for __ in range(outdated_count):
        ft, uuid = S_OLD_ENTRY.unpack(get_data(S_OLD_ENTRY.size))
        older_uuids.append((FileType(ft), uuid))

    return {
        'version_header': version_header,
        'default_compression_header': default_compression_header,
        'blocks': (current_data, pending_data),
        'outdated_uuids': older_uuids,
    }


def parse_docket(
    vfs,
    radix,
    file_path,
    data,
    use_pending=False,
) -> RevlogDocket:
    """given some docket data return a docket object for the given revlog"""
    args = parse_docket_args(data, radix)
    docket = RevlogDocket(
        vfs,
        radix,
        file_path,
        use_pending=use_pending,
        **args,
    )
    return docket
