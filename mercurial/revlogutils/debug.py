# revlogutils/debug.py - utility used for revlog debuging
#
# Copyright 2005-2007 Olivia Mackall <olivia@selenic.com>
# Copyright 2022 Octobus <contact@octobus.net>
#
# This software may be used and distributed according to the terms of the
# GNU General Public License version 2 or any later version.

from __future__ import annotations

import collections
import os
import shutil
import string
import tempfile
import time

from typing import (
    Iterator,
)

from ..interfaces.types import (
    RevnumT,
)

from .. import (
    error,
    mdiff,
    node as nodemod,
    revlogutils,
    vfs as vfsmod,
)

from . import (
    config as revlog_config,
    constants,
    deltas as deltautil,
)

INDEX_ENTRY_DEBUG_COLUMN = []

NODE_SIZE = object()


class _column_base:
    """constains the definition of a revlog column

    name:         the column header,
    value_func:   the function called to get a value,
    size:         the width of the column,
    verbose_only: only include the column in verbose mode.
    """

    def __init__(self, name, value_func, size=None, verbose=False):
        self.name = name
        self.value_func = value_func
        if size is not NODE_SIZE:
            if size is None:
                size = 8  # arbitrary default
            size = max(len(name), size)
        self._size = size
        self.verbose_only = verbose

    def get_size(self, node_size):
        if self._size is NODE_SIZE:
            return node_size
        else:
            return self._size


def debug_column(name, size=None, verbose=False):
    """decorated function is registered as a column

    name: the name of the column,
    size: the expected size of the column.
    """

    def register(func):
        entry = _column_base(
            name=name,
            value_func=func,
            size=size,
            verbose=verbose,
        )
        INDEX_ENTRY_DEBUG_COLUMN.append(entry)
        return entry

    return register


@debug_column(b"rev", size=6)
def _rev(index, rev, hexfn):
    return b"%d" % rev


@debug_column(b"rank", size=6, verbose=True)
def rank(index, rev, hexfn):
    return b"%d" % index.lazy_rank(rev)


@debug_column(b"linkrev", size=6)
def _linkrev(index, rev, hexfn):
    return b"%d" % index.linkrev(rev)


@debug_column(b"nodeid", size=NODE_SIZE)
def _nodeid(index, rev, hexfn):
    return hexfn(index.node(rev))


@debug_column(b"p1-rev", size=6, verbose=True)
def _p1_rev(index, rev, hexfn):
    return b"%d" % index.parents(rev)[0]


@debug_column(b"p1-nodeid", size=NODE_SIZE)
def _p1_node(index, rev, hexfn):
    p1 = index.parents(rev)[0]
    p1_node = index.node(p1)
    return hexfn(p1_node)


@debug_column(b"p2-rev", size=6, verbose=True)
def _p2_rev(index, rev, hexfn):
    return b"%d" % index.parents(rev)[1]


@debug_column(b"p2-nodeid", size=NODE_SIZE)
def _p2_node(index, rev, hexfn):
    p2 = index.parents(rev)[1]
    p2_node = index.node(p2)
    return hexfn(p2_node)


@debug_column(b"full-size", size=20, verbose=True)
def full_size(index, rev, hexfn):
    size = index.raw_size(rev)
    if size is None:
        return b"-"
    else:
        return b"%d" % size


@debug_column(b"delta-base", size=6, verbose=True)
def delta_base(index, rev, hexfn):
    return b"%d" % index.raw_delta_base(rev)


@debug_column(b"flags", size=2, verbose=True)
def flags(index, rev, hexfn):
    return b"%d" % index.flags(rev)


@debug_column(b"comp-mode", size=4, verbose=True)
def compression_mode(index, rev, hexfn):
    return b"%d" % index.data_chunk_compression_mode(rev)


@debug_column(b"data-offset", size=20, verbose=True)
def data_offset(index, rev, hexfn):
    return b"%d" % index.data_chunk_start(rev)


@debug_column(b"chunk-size", size=10, verbose=True)
def data_chunk_size(index, rev, hexfn):
    return b"%d" % index.data_chunk_length(rev)


@debug_column(b"sd-comp-mode", size=7, verbose=True)
def sidedata_compression_mode(index, rev, hexfn):
    compression = index.sidedata_chunk_compression_mode(rev)
    if compression == constants.COMP_MODE_PLAIN:
        return b"plain"
    elif compression == constants.COMP_MODE_DEFAULT:
        return b"default"
    elif compression == constants.COMP_MODE_INLINE:
        return b"inline"
    else:
        return b"%d" % compression


@debug_column(b"sidedata-offset", size=20, verbose=True)
def sidedata_offset(index, rev, hexfn):
    return b"%d" % index.sidedata_chunk_offset(rev)


@debug_column(b"sd-chunk-size", size=10, verbose=True)
def sidedata_chunk_size(index, rev, hexfn):
    return b"%d" % index.sidedata_chunk_length(rev)


@debug_column(b"changed-files-offset", size=20, verbose=True)
def changed_files_offset(index, rev, hexfn):
    return b"%d" % index.changed_files_offset(rev)


@debug_column(b"changed-files-size", size=10, verbose=True)
def changed_files_size(index, rev, hexfn):
    return b"%d" % index.changed_files_length(rev)


@debug_column(b"child-p1", size=10, verbose=True)
def child_p1(index, rev, hexfn):
    child = index.child_p1(rev)
    if child is None:
        return b"-"
    else:
        return b"%d" % child


@debug_column(b"child-p2", size=10, verbose=True)
def child_p2(index, rev, hexfn):
    child = index.child_p2(rev)
    if child is None:
        return b"-"
    else:
        return b"%d" % child


@debug_column(b"sibling-p1", size=10, verbose=True)
def sibling_p1(index, rev, hexfn):
    child = index.sibling_p1(rev)
    if child is None:
        return b"-"
    else:
        return b"%d" % child


@debug_column(b"sibling-p2", size=10, verbose=True)
def sibling_p2(index, rev, hexfn):
    child = index.sibling_p2(rev)
    if child is None:
        return b"-"
    else:
        return b"%d" % child


def debug_index(
    ui,
    repo,
    formatter,
    revlog,
    full_node,
):
    """display index data for a revlog"""
    if full_node:
        hexfn = nodemod.hex
    else:
        hexfn = nodemod.short

    idlen = 12
    for i in revlog:
        idlen = len(hexfn(revlog.node(i)))
        break

    fm = formatter

    header_pieces = []
    for column in INDEX_ENTRY_DEBUG_COLUMN:
        if column.verbose_only and not ui.verbose:
            continue
        size = column.get_size(idlen)
        name = column.name
        header_pieces.append(name.rjust(size))

    fm.plain(b' '.join(header_pieces) + b'\n')

    index = revlog.index

    for rev in revlog:
        fm.startitem()
        first = True
        for column in INDEX_ENTRY_DEBUG_COLUMN:
            if column.verbose_only and not ui.verbose:
                continue
            if not first:
                fm.plain(b' ')
            first = False

            size = column.get_size(idlen)
            value = column.value_func(index, rev, hexfn)
            display = b"%%%ds" % size
            fm.write(column.name.replace(b'-', b'_'), display, value)
        fm.plain(b'\n')

    fm.end()


def dump(ui, revlog):
    """perform the work for `hg debugrevlog --dump"""
    # XXX seems redundant with debug index ?
    r = revlog
    numrevs = len(r)
    ui.writenoi18n(
        b"# rev p1rev p2rev start   end deltastart base   p1   p2"
        b" rawsize totalsize compression heads chainlen\n"
    )
    ts = 0
    heads = set()

    for rev in range(numrevs):
        dbase = r.deltaparent(rev)
        if dbase == -1:
            dbase = rev
        cbase = r.chainbase(rev)
        clen = r.chainlen(rev)
        p1, p2 = r.parentrevs(rev)
        rs = r.rawsize(rev)
        ts = ts + rs
        heads -= set(r.parentrevs(rev))
        heads.add(rev)
        try:
            compression = ts / r.end(rev)
        except ZeroDivisionError:
            compression = 0
        ui.write(
            b"%5d %5d %5d %5d %5d %10d %4d %4d %4d %7d %9d "
            b"%11d %5d %8d\n"
            % (
                rev,
                p1,
                p2,
                r.start(rev),
                r.end(rev),
                r.start(dbase),
                r.start(cbase),
                r.start(p1),
                r.start(p2),
                rs,
                ts,
                compression,
                len(heads),
                clen,
            )
        )


def raw_link_revs(revlog) -> Iterator[tuple[RevnumT, int]]:
    """return the raw data from the link_revs block"""
    assert revlog.configs.feature.link_revs
    inner = revlog._inner
    docket = revlog._inner.docket
    lk_end = docket.get_data_block(docket.FT.LINK_REVS).end
    idx = 0
    while idx * constants.S_LINK_REVS.size < lk_end:
        yield inner._read_one_lkr(idx)
        idx += 1


def link_revs(revlog) -> Iterator[tuple[RevnumT, RevnumT, int, list[int]]]:
    """return an iterator over (rev, linkrev, last-idx, [link-revs, …])"""
    inner = revlog._inner
    index = revlog.index
    assert revlog.configs.feature.link_revs
    for rev in range(0, len(index)):
        yield (
            rev,
            index.linkrev(rev),
            index.link_revs_last_idx(rev),
            inner.link_revs(rev),
        )


def debug_revlog(ui, revlog, start_rev=None, stop_rev=None):
    """code for `hg debugrevlog`"""
    r = revlog
    format = r._format_version
    v = r._format_flags
    flags = []
    delta_info = gdelta = False

    if v & constants.FLAG_INLINE_DATA:
        flags.append(b'inline')

    if v & constants.FLAG_GENERALDELTA:
        gdelta = True
        flags.append(b'generaldelta')

    if v & constants.FLAG_FILELOG_META:
        gdelta = True
        flags.append(b'hasmeta')

    if v & constants.FLAG_DELTA_INFO:
        gdelta = True
        delta_info = True
        flags.append(b'delta-info')

    if not flags:
        flags = [b'(none)']

    ### the total size of stored content if incompressed.
    full_text_total_size = 0
    ### tracks merge vs single parent
    nummerges = 0

    ### tracks ways the "delta" are build
    # nodelta
    numempty = 0
    numemptytext = 0
    numemptydelta = 0
    # full file content
    numfull = 0
    # intermediate snapshot against a prior snapshot
    numsemi = 0
    # snapshot count per depth
    numsnapdepth = collections.defaultdict(int)
    # number of snapshots with a non-ancestor delta
    numsnapdepth_nad = collections.defaultdict(int)
    # delta against previous revision
    numprev = 0
    # delta against prev, where prev is a non-ancestor
    numprev_nad = 0
    # delta against first or second parent (not prev)
    nump1 = 0
    nump2 = 0
    # delta against first or second parent chain (not prev)
    num_p1_chain = 0
    num_p2_chain = 0
    # delta against neither prev nor parents
    numother = 0
    # delta against other that is a non-ancestor
    numother_nad = 0
    # delta against prev that are also first or second parent
    # (details of `numprev`)
    nump1prev = 0
    nump2prev = 0

    revs_has_quality = 0
    revs_quality_is_good = 0
    revs_quality_p1_small = 0
    revs_quality_p2_small = 0
    revs_has_p1 = 0
    revs_has_p2 = 0

    # data about delta chain of each revs
    chainlengths = []
    chainbases = []
    chainspans = []

    # data about each revision
    datasize = [None, 0, 0]
    fullsize = [None, 0, 0]
    semisize = [None, 0, 0]
    # snapshot count per depth
    snapsizedepth = collections.defaultdict(lambda: [None, 0, 0])
    deltasize = [
        None,  # min deltas' size
        0,  # max deltas' size
        0,  # deltas' size
        0,  # good deltas' size
        0,  # not-good deltas' size
        0,  # unknown deltas' size
    ]
    chunktypecounts = {}
    chunktypesizes = {}

    def addsize(size, l):
        if l[0] is None or size < l[0]:
            l[0] = size
        if size > l[1]:
            l[1] = size
        l[2] += size

    with r.reading():
        idx = r.index

        numrevs = len(r)
        if start_rev is None:
            start_rev = 0
        elif start_rev < 0:
            msg = b"invalid start-rev: %d < 0" % start_rev
            raise error.InputError(msg)
        elif start_rev >= numrevs:
            msg = b"invalid start-rev: %d >= %d" % (start_rev, numrevs)
            raise error.InputError(msg)
        if stop_rev is None:
            stop_rev = numrevs
        elif stop_rev <= 0:
            msg = b"invalid stop-rev: %d <= 0" % stop_rev
            raise error.InputError(msg)
        elif stop_rev > numrevs:
            msg = b"invalid stop-rev: %d > %d" % (stop_rev, numrevs)
            raise error.InputError(msg)

        for rev in range(numrevs):
            delta = r.deltaparent(rev)
            if delta == nodemod.nullrev:
                chainlengths.append(0)
                chainbases.append(r.start(rev))
            else:
                chainlengths.append(chainlengths[delta] + 1)
                chainbases.append(chainbases[delta])

        # update the expected number of revision
        numrevs = stop_rev - start_rev
        for rev in range(start_rev, stop_rev):
            p1, p2 = r.parentrevs(rev)

            if p1 != nodemod.nullrev:
                revs_has_p1 += 1
            if p2 != nodemod.nullrev:
                revs_has_p2 += 1
            flag = idx.flags(rev)
            is_good = None
            if flag & constants.REVIDX_DELTA_QUALITY:
                revs_has_quality += 1
                is_good = flag & constants.REVIDX_DELTA_GOOD
                if is_good:
                    revs_quality_is_good += 1
                if flag & constants.REVIDX_DELTA_P1_SMALL:
                    revs_quality_p1_small += 1
                if flag & constants.REVIDX_DELTA_P2_SMALL:
                    revs_quality_p2_small += 1

            delta = r.deltaparent(rev)
            if format > 0:
                s = r.rawsize(rev)
                full_text_total_size += s
                addsize(s, datasize)
            if p2 != nodemod.nullrev:
                nummerges += 1
            size = r.length(rev)
            if delta == nodemod.nullrev:
                chainspans.append(size)
                if size == 0:
                    numempty += 1
                    numemptytext += 1
                else:
                    numfull += 1
                    numsnapdepth[0] += 1
                    addsize(size, fullsize)
                    addsize(size, snapsizedepth[0])
            else:
                nad = False
                p1_chain = False
                p2_chain = False
                if delta != p1 and delta != p2:
                    if p1 != nodemod.nullrev and delta in r._deltachain(p1)[0]:
                        p1_chain = True
                    elif (
                        p2 != nodemod.nullrev and delta in r._deltachain(p2)[0]
                    ):
                        p2_chain = True
                    nad = not r.isancestorrev(delta, rev)
                baseaddr = chainbases[delta]
                revaddr = r.start(rev)
                chainspans.append((revaddr - baseaddr) + size)
                if size == 0:
                    numempty += 1
                    numemptydelta += 1
                elif r.issnapshot(rev):
                    addsize(size, semisize)
                    numsemi += 1
                    depth = r.snapshotdepth(rev)
                    numsnapdepth[depth] += 1
                    if nad:
                        numsnapdepth_nad[depth] += 1
                    addsize(size, snapsizedepth[depth])
                else:
                    addsize(size, deltasize)
                    if is_good is None:
                        deltasize[5] += size
                    elif is_good:
                        deltasize[3] += size
                    else:
                        deltasize[4] += size
                    if delta == rev - 1:
                        numprev += 1
                        if delta == p1:
                            nump1prev += 1
                        elif delta == p2:
                            nump2prev += 1
                        elif nad:
                            numprev_nad += 1
                    elif delta == p1:
                        nump1 += 1
                    elif delta == p2:
                        nump2 += 1
                    elif delta != nodemod.nullrev:
                        numother += 1
                        if p1_chain:
                            num_p1_chain += 1
                        elif p2_chain:
                            num_p2_chain += 1
                        elif nad:
                            numother_nad += 1

            # Obtain data on the raw chunks in the revlog.
            if hasattr(r, '_inner'):
                segment = r._inner.get_segment_for_revs(rev, rev)[1]
            else:
                segment = r._revlog._getsegmentforrevs(rev, rev)[1]
            if segment:
                chunktype = bytes(segment[0:1])
            else:
                chunktype = b'empty'

            if chunktype not in chunktypecounts:
                chunktypecounts[chunktype] = 0
                chunktypesizes[chunktype] = 0

            chunktypecounts[chunktype] += 1
            chunktypesizes[chunktype] += size

    chainlengths = chainlengths[start_rev:stop_rev]
    chainbases = chainlengths[start_rev:stop_rev]

    # Adjust size min value for empty cases
    for size in (datasize, fullsize, semisize, deltasize):
        if size[0] is None:
            size[0] = 0

    numdeltas = numrevs - numfull - numempty - numsemi
    numoprev = numprev - nump1prev - nump2prev - numprev_nad
    num_other_ancestors = numother - (
        numother_nad + num_p1_chain + num_p2_chain
    )
    totalrawsize = datasize[2]
    datasize[2] /= numrevs
    fulltotal = fullsize[2]
    if numfull == 0:
        fullsize[2] = 0
    else:
        fullsize[2] /= numfull
    semitotal = semisize[2]
    snaptotal = {}
    if numsemi > 0:
        semisize[2] /= numsemi
    for depth in snapsizedepth:
        snaptotal[depth] = snapsizedepth[depth][2]
        snapsizedepth[depth][2] /= numsnapdepth[depth]

    deltatotal = deltasize[2]
    if numdeltas > 0:
        deltasize[2] /= numdeltas
    totalsize = fulltotal + semitotal + deltatotal
    avgchainlen = sum(chainlengths) / numrevs
    maxchainlen = max(chainlengths)
    maxchainspan = max(chainspans)
    compratio = 1
    if totalsize:
        compratio = totalrawsize / totalsize

    basedfmtstr = b'%%%dd\n'
    basepcfmtstr = b'%%%dd %s(%%5.2f%%%%)\n'

    def dfmtstr(max):
        return basedfmtstr % len(str(max))

    def pcfmtstr(max, padding=0):
        return basepcfmtstr % (len(str(max)), b' ' * padding)

    def pcfmt(value, total):
        if total:
            return (value, 100 * float(value) / total)
        else:
            return value, 100.0

    ui.writenoi18n(b'format : %d\n' % format)
    ui.writenoi18n(b'flags  : %s\n' % b', '.join(flags))

    ui.write(b'\n')
    fmt = pcfmtstr(totalsize)
    fmt2 = dfmtstr(totalsize)
    ui.writenoi18n(b'revisions     : ' + fmt2 % numrevs)
    ui.writenoi18n(b'    merges    : ' + fmt % pcfmt(nummerges, numrevs))
    ui.writenoi18n(
        b'    normal    : ' + fmt % pcfmt(numrevs - nummerges, numrevs)
    )
    ui.writenoi18n(b'revisions     : ' + fmt2 % numrevs)
    ui.writenoi18n(b'    empty     : ' + fmt % pcfmt(numempty, numrevs))
    ui.writenoi18n(
        b'                   text  : '
        + fmt % pcfmt(numemptytext, numemptytext + numemptydelta)
    )
    ui.writenoi18n(
        b'                   delta : '
        + fmt % pcfmt(numemptydelta, numemptytext + numemptydelta)
    )
    ui.writenoi18n(
        b'    snapshot  : ' + fmt % pcfmt(numfull + numsemi, numrevs)
    )
    for depth in sorted(numsnapdepth):
        base = b'      lvl-%-3d :       ' % depth
        count = fmt % pcfmt(numsnapdepth[depth], numrevs)
        pieces = [base, count]
        if numsnapdepth_nad[depth]:
            pieces[-1] = count = count[:-1]  # drop the final '\n'
            more = b'  non-ancestor-bases: '
            anc_count = fmt
            anc_count %= pcfmt(numsnapdepth_nad[depth], numsnapdepth[depth])
            pieces.append(more)
            pieces.append(anc_count)
        ui.write(b''.join(pieces))
    ui.writenoi18n(b'    deltas    : ' + fmt % pcfmt(numdeltas, numrevs))
    ui.writenoi18n(b'revision size : ' + fmt2 % totalsize)
    ui.writenoi18n(
        b'    snapshot  : ' + fmt % pcfmt(fulltotal + semitotal, totalsize)
    )
    for depth in sorted(numsnapdepth):
        ui.write(
            (b'      lvl-%-3d :       ' % depth)
            + fmt % pcfmt(snaptotal[depth], totalsize)
        )
    ui.writenoi18n(b'    deltas    : ' + fmt % pcfmt(deltatotal, totalsize))
    if delta_info:
        ui.writenoi18n(
            b'      good    : ' + fmt % pcfmt(deltasize[3], totalsize)
        )
        ui.writenoi18n(
            b'      other   : ' + fmt % pcfmt(deltasize[4], totalsize)
        )
        ui.writenoi18n(
            b'      unknown : ' + fmt % pcfmt(deltasize[5], totalsize)
        )

    letters = string.ascii_letters.encode('ascii')

    def fmtchunktype(chunktype):
        if chunktype == b'empty':
            return b'    %s     : ' % chunktype
        elif chunktype in letters:
            return b'    0x%s (%s)  : ' % (nodemod.hex(chunktype), chunktype)
        else:
            return b'    0x%s      : ' % nodemod.hex(chunktype)

    ui.write(b'\n')
    ui.writenoi18n(b'chunks        : ' + fmt2 % numrevs)
    for chunktype in sorted(chunktypecounts):
        ui.write(fmtchunktype(chunktype))
        ui.write(fmt % pcfmt(chunktypecounts[chunktype], numrevs))
    ui.writenoi18n(b'chunks size   : ' + fmt2 % totalsize)
    for chunktype in sorted(chunktypecounts):
        ui.write(fmtchunktype(chunktype))
        ui.write(fmt % pcfmt(chunktypesizes[chunktype], totalsize))

    ui.write(b'\n')
    b_total = b"%d" % full_text_total_size
    p_total = []
    while len(b_total) > 3:
        p_total.append(b_total[-3:])
        b_total = b_total[:-3]
    p_total.append(b_total)
    p_total.reverse()
    b_total = b' '.join(p_total)

    ui.write(b'\n')
    ui.writenoi18n(b'total-stored-content: %s bytes\n' % b_total)
    ui.write(b'\n')
    fmt = dfmtstr(max(avgchainlen, maxchainlen, maxchainspan, compratio))
    ui.writenoi18n(b'avg chain length  : ' + fmt % avgchainlen)
    ui.writenoi18n(b'max chain length  : ' + fmt % maxchainlen)
    ui.writenoi18n(b'max chain reach   : ' + fmt % maxchainspan)
    ui.writenoi18n(b'compression ratio : ' + fmt % compratio)

    if format > 0:
        ui.write(b'\n')
        ui.writenoi18n(
            b'uncompressed data size (min/max/avg) : %d / %d / %d\n'
            % tuple(datasize)
        )
    ui.writenoi18n(
        b'full revision size (min/max/avg)     : %d / %d / %d\n'
        % tuple(fullsize)
    )
    ui.writenoi18n(
        b'inter-snapshot size (min/max/avg)    : %d / %d / %d\n'
        % tuple(semisize)
    )
    for depth in sorted(snapsizedepth):
        if depth == 0:
            continue
        ui.writenoi18n(
            b'    level-%-3d (min/max/avg)          : %d / %d / %d\n'
            % ((depth,) + tuple(snapsizedepth[depth]))
        )
    ui.writenoi18n(
        b'delta size (min/max/avg)             : %d / %d / %d\n'
        % tuple(deltasize[:3])
    )

    if numdeltas > 0:
        ui.write(b'\n')
        fmt = pcfmtstr(numdeltas)
        fmt2 = pcfmtstr(numdeltas, 4)
        ui.writenoi18n(
            b'deltas against prev  : ' + fmt % pcfmt(numprev, numdeltas)
        )
        if numprev > 0:
            ui.writenoi18n(
                b'    where prev = p1  : ' + fmt2 % pcfmt(nump1prev, numprev)
            )
            ui.writenoi18n(
                b'    where prev = p2  : ' + fmt2 % pcfmt(nump2prev, numprev)
            )
            ui.writenoi18n(
                b'    other-ancestor   : ' + fmt2 % pcfmt(numoprev, numprev)
            )
            ui.writenoi18n(
                b'    unrelated        : ' + fmt2 % pcfmt(numprev_nad, numprev)
            )
        if gdelta:
            ui.writenoi18n(
                b'deltas against p1    : ' + fmt % pcfmt(nump1, numdeltas)
            )
            ui.writenoi18n(
                b'deltas against p2    : ' + fmt % pcfmt(nump2, numdeltas)
            )
            ui.writenoi18n(
                b'deltas against chain1: '
                + fmt % pcfmt(num_p1_chain, numdeltas)
            )
            ui.writenoi18n(
                b'deltas against chain2: '
                + fmt % pcfmt(num_p2_chain, numdeltas)
            )
            ui.writenoi18n(
                b'deltas against ancs  : '
                + fmt % pcfmt(num_other_ancestors, numdeltas)
            )
            ui.writenoi18n(
                b'deltas against other : '
                + fmt % pcfmt(numother_nad, numdeltas)
            )

        if delta_info:
            ui.write(b'\n')
            d = fmt % pcfmt(revs_has_p1, numrevs)
            ui.writenoi18n(b'revision with p1        : ' + d)
            d = fmt % pcfmt(revs_has_p2, numrevs)
            ui.writenoi18n(b'revision with p2        : ' + d)

            ui.write(b'\n')
            d = fmt % pcfmt(revs_has_quality, numrevs)
            ui.writenoi18n(b'revs with quality info  : ' + d)
            d = fmt % pcfmt(revs_quality_is_good, numrevs)
            ui.writenoi18n(b'revs with good delta    : ' + d)
            d = fmt % pcfmt(revs_quality_p1_small, revs_has_p1)
            d = d.replace(b")", b" of revs with p1)")
            ui.writenoi18n(b'revs with small p1 delta: ' + d)
            d = fmt % pcfmt(revs_quality_p2_small, revs_has_p2)
            d = d.replace(b")", b" of revs with p2)")
            ui.writenoi18n(b'revs with small p2 delta: ' + d)


def debug_delta_find(ui, revlog, rev, base_rev=nodemod.nullrev):
    """display the search process for a delta"""
    deltacomputer = deltautil.deltacomputer(
        revlog,
        write_debug=ui.write,
        debug_search=not ui.quiet,
    )

    node = revlog.node(rev)
    p1r, p2r = revlog.parentrevs(rev)
    p1 = revlog.node(p1r)
    p2 = revlog.node(p2r)
    btext = full_text = revlog.revision(rev)
    textlen = len(full_text)
    cachedelta = None
    flags = revlog.flags(rev)

    if base_rev != nodemod.nullrev:
        base_text = revlog.revision(base_rev)
        delta = mdiff.textdiff(base_text, full_text)

        snapshotdepth = -1
        if revlog.issnapshot(rev):
            snapshotdepth = revlog.snapshotdepth(rev)
        cachedelta = revlogutils.CachedDelta(
            base_rev,
            delta,
            constants.DELTA_BASE_REUSE_TRY,
            snapshotdepth,
        )
        btext = None

    revinfo = revlogutils.revisioninfo(
        node,
        p1,
        p2,
        btext,
        textlen,
        cachedelta,
        flags,
    )

    with revlog.reading():
        deltacomputer.finddeltainfo(revinfo, target_rev=rev)


def debug_revlog_stats(
    repo, fm, changelog: bool, manifest: bool, filelogs: bool
):
    """Format revlog statistics for debugging purposes

    fm: the output formatter.
    """
    fm.plain(b'rev-count   data-size inl type      target \n')

    revlog_entries = [e for e in repo.store.walk() if e.is_revlog]
    revlog_entries.sort(key=lambda e: (e.revlog_type, e.target_id))

    for entry in revlog_entries:
        if not changelog and entry.is_changelog:
            continue
        elif not manifest and entry.is_manifestlog:
            continue
        elif not filelogs and entry.is_filelog:
            continue
        rlog = entry.get_revlog_instance(repo).get_revlog()
        fm.startitem()
        nb_rev = len(rlog)
        inline = rlog._inline
        data_size = rlog._inner.next_data_offset()

        target = rlog.target
        revlog_type = b'unknown'
        revlog_target = b''
        if target[0] == constants.KIND_CHANGELOG:
            revlog_type = b'changelog'
        elif target[0] == constants.KIND_MANIFESTLOG:
            revlog_type = b'manifest'
            revlog_target = target[1]
        elif target[0] == constants.KIND_FILELOG:
            revlog_type = b'file'
            revlog_target = target[1]

        fm.write(b'revlog_rev_count', b'%9d', nb_rev)
        fm.write(b'revlog_data_size', b'%12d', data_size)

        fm.write(b'revlog_inline', b' %-3s', b'yes' if inline else b'no')
        fm.write(b'revlog_type', b' %-9s', revlog_type)
        fm.write(b'revlog_target', b' %s', revlog_target)

        fm.plain(b'\n')


class DeltaChainAuditor:
    def __init__(self, revlog):
        self._revlog = revlog
        self._index = self._revlog.index
        self._generaldelta = revlog.delta_config.general_delta
        self._chain_size_cache = {}
        # security to avoid crash on corrupted revlogs
        self._total_revs = len(self._index)

    def revinfo(self, rev, size_info=True, dist_info=True, sparse_info=True):
        idx = self._index
        compsize = idx.data_chunk_length(rev)
        uncompsize = idx.raw_size(rev)

        base = idx.delta_base(rev)
        if base is None:
            base = rev
        p1, p2 = idx._parents_raw(rev)

        # If the parents of a revision has an empty delta, we never try to
        # delta against that parent, but directly against the delta base of
        # that parent (recursively). It avoids adding a useless entry in the
        # chain.
        #
        # However we need to detect that as a special case for delta-type, that
        # is not simply "other".
        p1_base = p1
        if p1 != nodemod.nullrev and p1 < self._total_revs:
            while idx.data_chunk_length(p1_base) == 0:
                new_base = idx.delta_base(p1_base)
                if (
                    new_base is None
                    or new_base == nodemod.nullrev
                    or new_base >= self._total_revs
                ):
                    break
                p1_base = new_base
        p2_base = p2
        if p2 != nodemod.nullrev and p2 < self._total_revs:
            while idx.data_chunk_length(p2_base) == 0:
                new_base = idx.delta_base(p2_base)
                if (
                    new_base is None
                    or new_base == nodemod.nullrev
                    or new_base >= self._total_revs
                ):
                    break
                p2_base = new_base

        if self._generaldelta:
            if base == p1:
                deltatype = b'p1'
            elif base == p2:
                deltatype = b'p2'
            elif base == rev:
                deltatype = b'base'
            elif base == p1_base:
                deltatype = b'skip1'
            elif base == p2_base:
                deltatype = b'skip2'
            elif self._revlog.issnapshot(rev):
                deltatype = b'snap'
            elif base == rev - 1:
                deltatype = b'prev'
            else:
                deltatype = b'other'
        else:
            if base == rev:
                deltatype = b'base'
            else:
                deltatype = b'prev'

        chain = self._revlog._deltachain(rev)[0]

        if uncompsize is None:
            uncompsize = -1
        data = {
            'p1': p1,
            'p2': p2,
            'compressed_size': compsize,
            'uncompressed_size': uncompsize,
            'deltatype': deltatype,
            'chain': chain,
        }

        if size_info or dist_info or sparse_info:
            chain_size = 0
            for iter_rev in reversed(chain):
                cached = self._chain_size_cache.get(iter_rev)
                if cached is not None:
                    chain_size += cached
                    break
                chain_size += idx.data_chunk_length(iter_rev)
            self._chain_size_cache[rev] = chain_size
            data['chain_size'] = chain_size

        return data


def debug_delta_chain(
    revlog,
    revs=None,
    size_info=True,
    dist_info=True,
    sparse_info=True,
):
    auditor = DeltaChainAuditor(revlog)
    r = revlog
    start = r.start
    length = r.length
    withsparseread = revlog.data_config.with_sparse_read

    header = (
        b'    rev'
        b'      p1'
        b'      p2'
        b'  chain#'
        b' chainlen'
        b'     prev'
        b'   delta'
    )
    if size_info:
        header += b'       size' b'    rawsize' b'  chainsize' b'     ratio'
    if dist_info:
        header += b'   lindist' b' extradist' b' extraratio'
    if withsparseread and sparse_info:
        header += b'   readsize' b' largestblk' b' rddensity' b' srchunks'
    header += b'\n'
    yield header

    if revs is None:
        all_revs = iter(r)
    else:
        revlog_size = len(r)
        all_revs = sorted(rev for rev in revs if rev < revlog_size)

    chainbases = {}
    for rev in all_revs:
        info = auditor.revinfo(
            rev,
            size_info=size_info,
            dist_info=dist_info,
            sparse_info=sparse_info,
        )
        comp = info['compressed_size']
        uncomp = info['uncompressed_size']
        chain = info['chain']
        chainbase = chain[0]
        chainid = chainbases.setdefault(chainbase, len(chainbases) + 1)
        if dist_info:
            basestart = start(chainbase)
            revstart = start(rev)
            lineardist = revstart + comp - basestart
            extradist = lineardist - info['chain_size']
        try:
            prevrev = chain[-2]
        except IndexError:
            prevrev = -1

        if size_info:
            chainsize = info['chain_size']
            if uncomp != 0:
                chainratio = float(chainsize) / float(uncomp)
            else:
                chainratio = chainsize

        if dist_info:
            chainsize = info['chain_size']
            if chainsize != 0:
                extraratio = float(extradist) / float(chainsize)
            else:
                extraratio = extradist

        # label, display-format, data-key, value
        entry = [
            (b'rev', b'%7d', 'rev', rev),
            (b'p1', b'%7d', 'p1', info['p1']),
            (b'p2', b'%7d', 'p2', info['p2']),
            (b'chainid', b'%7d', 'chainid', chainid),
            (b'chainlen', b'%8d', 'chainlen', len(chain)),
            (b'prevrev', b'%8d', 'prevrev', prevrev),
            (b'deltatype', b'%7s', 'deltatype', info['deltatype']),
        ]
        if size_info:
            entry.extend(
                [
                    (b'compsize', b'%10d', 'compsize', comp),
                    (b'uncompsize', b'%10d', 'uncompsize', uncomp),
                    (b'chainsize', b'%10d', 'chainsize', chainsize),
                    (b'chainratio', b'%9.5f', 'chainratio', chainratio),
                ]
            )
        if dist_info:
            entry.extend(
                [
                    (b'lindist', b'%9d', 'lindist', lineardist),
                    (b'extradist', b'%9d', 'extradist', extradist),
                    (b'extraratio', b'%10.5f', 'extraratio', extraratio),
                ]
            )
        if withsparseread and sparse_info:
            chainsize = info['chain_size']
            readsize = 0
            largestblock = 0
            srchunks = 0

            for revschunk in deltautil.slicechunk(r, chain, inlined=r._inline):
                srchunks += 1
                blkend = start(revschunk[-1]) + length(revschunk[-1])
                blksize = blkend - start(revschunk[0])

                readsize += blksize
                if largestblock < blksize:
                    largestblock = blksize

            if readsize:
                readdensity = float(chainsize) / float(readsize)
            else:
                readdensity = 1
            entry.extend(
                [
                    (b'readsize', b'%10d', 'readsize', readsize),
                    (b'largestblock', b'%10d', 'largestblock', largestblock),
                    (b'readdensity', b'%9.5f', 'readdensity', readdensity),
                    (b'srchunks', b'%8d', 'srchunks', srchunks),
                ]
            )
        yield entry


def reencoded_info(
    ui,
    repo,
    revlog_cls,
    orig_revlog,
    start_rev=None,
    stop_rev=None,
    delete=True,
    reuse_delta=True,
    report=True,
):
    class _faketr:
        def add(s, x, y, z=None):
            return None

        def _report(self, *args, **kwargs):
            ui.write_err(*args, **kwargs)

    is_inline = orig_revlog._inline

    indexfile = getattr(
        getattr(orig_revlog, '_inner', None), 'index_file', None
    )
    if indexfile is None:
        # compatibility with <= hg-7.2
        indexfile = getattr(orig_revlog, '_indexfile', None)
    if indexfile is None:
        # compatibility with <= hg-5.8
        indexfile = getattr(orig_revlog, 'indexfile')
    origindexpath = orig_revlog.opener.join(indexfile)

    if not is_inline:
        datafile = getattr(
            getattr(orig_revlog, '_inner', None), 'data_file', None
        )
        if datafile is None:
            datafile = getattr(
                orig_revlog,
                '_datafile',
                getattr(orig_revlog, 'datafile', None),
            )
            origdatapath = orig_revlog.opener.join(datafile)
    radix = b'revlog'

    truncaterev = 0
    if start_rev:
        truncaterev = int(start_rev)
    end_rev = len(orig_revlog)
    if stop_rev:
        end_rev = int(stop_rev)
    tmpdir = tempfile.mkdtemp(prefix='tmp-hgperf-').encode('ascii')
    ui.writenoi18n(b"working in: %s\n" % tmpdir)
    rev = None

    start = time.monotonic()
    try:
        if truncaterev != 0:
            # copy the data file in a temporary directory
            ui.debug(b'copying data in %s\n' % tmpdir)
            destindexpath = os.path.join(tmpdir, b'revlog.i')
            shutil.copyfile(origindexpath, destindexpath)
            if not is_inline:
                destdatapath = os.path.join(tmpdir, b'revlog.d')
                shutil.copyfile(origdatapath, destdatapath)

            # remove the data we want to add again
            ui.debug(b'truncating data to be rewritten\n')
            with open(destindexpath, 'ab') as index:
                total_size = index.tell()
                entry_size = total_size // len(orig_revlog)
                index.seek(0)
                if is_inline:
                    truncate_index = (
                        truncaterev * entry_size
                    ) + orig_revlog.start(truncaterev)
                else:
                    assert total_size % entry_size == 0
                    truncate_index = truncaterev * entry_size
                index.truncate(truncate_index)
            if not is_inline:
                with open(destdatapath, 'ab') as data:
                    data.seek(0)
                    data.truncate(orig_revlog.start(truncaterev))

        # instantiate a new revlog from the temporary copy
        ui.debug(b'adding new data\n')
        vfs = vfsmod.vfs(tmpdir)
        vfs.options = getattr(orig_revlog.opener, 'options', None)

        rl_conf = revlog_config.RevlogConfigs.from_opts(vfs.options)
        rl_conf.delta.upper_bound_comp = (
            orig_revlog.configs.delta.upper_bound_comp
        )
        rl_conf.feature.may_inline = False

        dest = revlog_cls(
            vfs,
            target=orig_revlog.target,
            radix=radix,
            configs=rl_conf,
            writable=True,
        )
        if dest._inline:
            raise error.Abort(b'not supporting inline revlog (yet)')
        # make sure internals are initialized
        dest.revision(len(dest) - 1)

        tr = _faketr()

        # REWRITE STUFF
        with ui.makeprogress(b"revs", total=end_rev) as p:
            for rev in range(truncaterev, end_rev):
                linkrev = orig_revlog.linkrev(rev)
                node = orig_revlog.node(rev)
                p1, p2 = orig_revlog.parents(node)
                flags = orig_revlog.flags(rev)

                delta_parent = orig_revlog.deltaparent(rev)
                text = None
                cachedelta = None
                if (
                    delta_parent == nodemod.nullrev
                    or delta_parent == rev
                    or not reuse_delta
                ):
                    text = orig_revlog.rawdata(rev, validate=False)
                else:
                    delta = orig_revlog._inner._chunk(rev)
                    if hasattr(delta, "tobytes"):
                        delta = delta.tobytes()
                    cachedelta = revlogutils.CachedDelta(
                        delta_parent,
                        delta,
                        constants.DELTA_BASE_REUSE_NO,
                    )

                dest.addrawrevision(
                    text,
                    tr,
                    linkrev,
                    p1,
                    p2,
                    node=node,
                    flags=flags,
                    cachedelta=cachedelta,
                )
                p.update(rev)
        rev = None
        if report:
            debug_revlog(ui, dest)
    finally:
        end = time.monotonic()
        if rev is not None:
            ui.writenoi18n(b"/!\\ interrupted while processing %d\n" % rev)
        ui.writenoi18n(b"duration: %f\n" % (end - start))
        if delete:
            ui.writenoi18n(b"cleaning up %s\n" % tmpdir)
            shutil.rmtree(tmpdir, True)
            ui.writenoi18n(b"  done\n")
        else:
            ui.writenoi18n(b"result in: %s\n" % tmpdir)
