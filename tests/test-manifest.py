import binascii
import itertools
import silenttestrunner
import unittest
import zlib

from mercurial.node import sha1nodeconstants

from mercurial import (
    manifest as manifestmod,
    match as matchmod,
    util,
)

EMTPY_MANIFEST = b''

HASH_1 = b'1' * 40
BIN_HASH_1 = binascii.unhexlify(HASH_1)
HASH_2 = b'f' * 40
BIN_HASH_2 = binascii.unhexlify(HASH_2)
HASH_3 = b'1234567890abcdef0987654321deadbeef0fcafe'
BIN_HASH_3 = binascii.unhexlify(HASH_3)
A_SHORT_MANIFEST = (
    b'bar/baz/qux.py\0%(hash2)s%(flag2)s\n' b'foo\0%(hash1)s%(flag1)s\n'
) % {
    b'hash1': HASH_1,
    b'flag1': b'',
    b'hash2': HASH_2,
    b'flag2': b'l',
}

A_DEEPER_MANIFEST = (
    b'a/b/c/bar.py\0%(hash3)s%(flag1)s\n'
    b'a/b/c/bar.txt\0%(hash1)s%(flag1)s\n'
    b'a/b/c/foo.py\0%(hash3)s%(flag1)s\n'
    b'a/b/c/foo.txt\0%(hash2)s%(flag2)s\n'
    b'a/b/d/baz.py\0%(hash3)s%(flag1)s\n'
    b'a/b/d/qux.py\0%(hash1)s%(flag2)s\n'
    b'a/b/d/ten.txt\0%(hash3)s%(flag2)s\n'
    b'a/b/dog.py\0%(hash3)s%(flag1)s\n'
    b'a/b/fish.py\0%(hash2)s%(flag1)s\n'
    b'a/c/london.py\0%(hash3)s%(flag2)s\n'
    b'a/c/paper.txt\0%(hash2)s%(flag2)s\n'
    b'a/c/paris.py\0%(hash2)s%(flag1)s\n'
    b'a/d/apple.py\0%(hash3)s%(flag1)s\n'
    b'a/d/pizza.py\0%(hash3)s%(flag2)s\n'
    b'a/green.py\0%(hash1)s%(flag2)s\n'
    b'a/purple.py\0%(hash2)s%(flag1)s\n'
    b'app.py\0%(hash3)s%(flag1)s\n'
    b'readme.txt\0%(hash2)s%(flag1)s\n'
) % {
    b'hash1': HASH_1,
    b'flag1': b'',
    b'hash2': HASH_2,
    b'flag2': b'l',
    b'hash3': HASH_3,
}

HUGE_MANIFEST_ENTRIES = 200001

A_HUGE_MANIFEST = b''.join(
    sorted(
        b'file%d\0%s%s\n' % (i, h, f)
        for i, h, f in zip(
            range(200001),
            itertools.cycle((HASH_1, HASH_2)),
            itertools.cycle((b'', b'x', b'l')),
        )
    )
)


class basemanifesttests:
    def parsemanifest(self, text):
        raise NotImplementedError('parsemanifest not implemented by test case')

    def testEmptyManifest(self):
        m = self.parsemanifest(20, EMTPY_MANIFEST)
        self.assertEqual(0, len(m))
        self.assertEqual([], list(m))

    def testManifest(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        self.assertEqual([b'bar/baz/qux.py', b'foo'], list(m))
        self.assertEqual(BIN_HASH_2, m[b'bar/baz/qux.py'])
        self.assertEqual(b'l', m.flags(b'bar/baz/qux.py'))
        self.assertEqual(BIN_HASH_1, m[b'foo'])
        self.assertEqual(b'', m.flags(b'foo'))
        with self.assertRaises(KeyError):
            m[b'wat']

    def testSetItem(self):
        want = BIN_HASH_1

        m = self.parsemanifest(20, EMTPY_MANIFEST)
        m[b'a'] = want
        self.assertIn(b'a', m)
        self.assertEqual(want, m[b'a'])
        self.assertEqual(b'a\0' + HASH_1 + b'\n', m.text())

        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        m[b'a'] = want
        self.assertEqual(want, m[b'a'])
        self.assertEqual(b'a\0' + HASH_1 + b'\n' + A_SHORT_MANIFEST, m.text())

    def testSetFlag(self):
        want = b'x'

        m = self.parsemanifest(20, EMTPY_MANIFEST)
        # first add a file; a file-less flag makes no sense
        m[b'a'] = BIN_HASH_1
        m.setflag(b'a', want)
        self.assertEqual(want, m.flags(b'a'))
        self.assertEqual(b'a\0' + HASH_1 + want + b'\n', m.text())

        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        # first add a file; a file-less flag makes no sense
        m[b'a'] = BIN_HASH_1
        m.setflag(b'a', want)
        self.assertEqual(want, m.flags(b'a'))
        self.assertEqual(
            b'a\0' + HASH_1 + want + b'\n' + A_SHORT_MANIFEST, m.text()
        )
        with self.assertRaises(TypeError):
            m.setflag(b'a', b'q')

    def testCopy(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        m[b'a'] = BIN_HASH_1
        m2 = m.copy()
        del m
        del m2  # make sure we don't double free() anything

    def testCompaction(self):
        unhex = binascii.unhexlify
        h1, h2 = unhex(HASH_1), unhex(HASH_2)
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        m[b'alpha'] = h1
        m[b'beta'] = h2
        del m[b'foo']
        want = b'alpha\0%s\nbar/baz/qux.py\0%sl\nbeta\0%s\n' % (
            HASH_1,
            HASH_2,
            HASH_2,
        )
        self.assertEqual(want, m.text())
        self.assertEqual(3, len(m))
        self.assertEqual([b'alpha', b'bar/baz/qux.py', b'beta'], list(m))
        self.assertEqual(h1, m[b'alpha'])
        self.assertEqual(h2, m[b'bar/baz/qux.py'])
        self.assertEqual(h2, m[b'beta'])
        self.assertEqual(b'', m.flags(b'alpha'))
        self.assertEqual(b'l', m.flags(b'bar/baz/qux.py'))
        self.assertEqual(b'', m.flags(b'beta'))
        with self.assertRaises(KeyError):
            m[b'foo']

    def testMatchException(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        match = matchmod.match(util.localpath(b'/repo'), b'', [b're:.*'])

        def filt(path):
            if path == b'foo':
                assert False
            return True

        match.matchfn = filt
        with self.assertRaises(AssertionError):
            m._matches(match)

    def testRemoveItem(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        del m[b'foo']
        with self.assertRaises(KeyError):
            m[b'foo']
        self.assertEqual(1, len(m))
        self.assertEqual(1, len(list(m)))
        # now restore and make sure everything works right
        m[b'foo'] = b'a' * 20
        self.assertEqual(2, len(m))
        self.assertEqual(2, len(list(m)))

    def testManifestDiff(self):
        MISSING = (None, b'')
        addl = b'z-only-in-left\0' + HASH_1 + b'\n'
        addr = b'z-only-in-right\0' + HASH_2 + b'x\n'
        left = self.parsemanifest(
            20, A_SHORT_MANIFEST.replace(HASH_1, HASH_3 + b'x') + addl
        )
        right = self.parsemanifest(20, A_SHORT_MANIFEST + addr)
        want = {
            b'foo': ((BIN_HASH_3, b'x'), (BIN_HASH_1, b'')),
            b'z-only-in-left': ((BIN_HASH_1, b''), MISSING),
            b'z-only-in-right': (MISSING, (BIN_HASH_2, b'x')),
        }
        self.assertEqual(want, left.diff(right))

        want = {
            b'bar/baz/qux.py': (MISSING, (BIN_HASH_2, b'l')),
            b'foo': (MISSING, (BIN_HASH_3, b'x')),
            b'z-only-in-left': (MISSING, (BIN_HASH_1, b'')),
        }
        self.assertEqual(
            want, self.parsemanifest(20, EMTPY_MANIFEST).diff(left)
        )

        want = {
            b'bar/baz/qux.py': ((BIN_HASH_2, b'l'), MISSING),
            b'foo': ((BIN_HASH_3, b'x'), MISSING),
            b'z-only-in-left': ((BIN_HASH_1, b''), MISSING),
        }
        self.assertEqual(
            want, left.diff(self.parsemanifest(20, EMTPY_MANIFEST))
        )
        copy = right.copy()
        del copy[b'z-only-in-right']
        del right[b'foo']
        want = {
            b'foo': (MISSING, (BIN_HASH_1, b'')),
            b'z-only-in-right': ((BIN_HASH_2, b'x'), MISSING),
        }
        self.assertEqual(want, right.diff(copy))

        short = self.parsemanifest(20, A_SHORT_MANIFEST)
        pruned = short.copy()
        del pruned[b'foo']
        want = {
            b'foo': ((BIN_HASH_1, b''), MISSING),
        }
        self.assertEqual(want, short.diff(pruned))
        want = {
            b'foo': (MISSING, (BIN_HASH_1, b'')),
        }
        self.assertEqual(want, pruned.diff(short))
        want = {
            b'bar/baz/qux.py': None,
            b'foo': (MISSING, (BIN_HASH_1, b'')),
        }
        self.assertEqual(want, pruned.diff(short, clean=True))

    def testReversedLines(self):
        backwards = b''.join(
            l + b'\n' for l in reversed(A_SHORT_MANIFEST.split(b'\n')) if l
        )
        try:
            self.parsemanifest(20, backwards)
            self.fail('Should have raised ValueError')
        except ValueError as v:
            self.assertIn('Manifest lines not in sorted order.', str(v))

    def testNoTerminalNewline(self):
        try:
            self.parsemanifest(20, A_SHORT_MANIFEST + b'wat')
            self.fail('Should have raised ValueError')
        except ValueError as v:
            self.assertIn('Manifest did not end in a newline.', str(v))

    def testNoNewLineAtAll(self):
        try:
            self.parsemanifest(20, b'wat')
            self.fail('Should have raised ValueError')
        except ValueError as v:
            self.assertIn('Manifest did not end in a newline.', str(v))

    def testHugeManifest(self):
        m = self.parsemanifest(20, A_HUGE_MANIFEST)
        self.assertEqual(HUGE_MANIFEST_ENTRIES, len(m))
        self.assertEqual(len(m), len(list(m)))

    def testMatchesMetadata(self):
        """Tests matches() for a few specific files to make sure that both
        the set of files as well as their flags and nodeids are correct in
        the resulting manifest."""
        m = self.parsemanifest(20, A_HUGE_MANIFEST)

        match = matchmod.exact([b'file1', b'file200', b'file300'])
        m2 = m._matches(match)

        w = (b'file1\0%sx\n' b'file200\0%sl\n' b'file300\0%s\n') % (
            HASH_2,
            HASH_1,
            HASH_1,
        )
        self.assertEqual(w, m2.text())

    def testMatchesNonexistentFile(self):
        """Tests matches() for a small set of specific files, including one
        nonexistent file to make sure in only matches against existing files.
        """
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.exact(
            [b'a/b/c/bar.txt', b'a/b/d/qux.py', b'readme.txt', b'nonexistent']
        )
        m2 = m._matches(match)

        self.assertEqual(
            [b'a/b/c/bar.txt', b'a/b/d/qux.py', b'readme.txt'], m2.keys()
        )

    def testMatchesNonexistentDirectory(self):
        """Tests matches() for a relpath match on a directory that doesn't
        actually exist."""
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.match(
            util.localpath(b'/repo'), b'', [b'a/f'], default=b'relpath'
        )
        m2 = m._matches(match)

        self.assertEqual([], m2.keys())

    def testMatchesExactLarge(self):
        """Tests matches() for files matching a large list of exact files."""
        m = self.parsemanifest(20, A_HUGE_MANIFEST)

        flist = m.keys()[80:300]
        match = matchmod.exact(flist)
        m2 = m._matches(match)

        self.assertEqual(flist, m2.keys())

    def testMatchesFull(self):
        '''Tests matches() for what should be a full match.'''
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.match(util.localpath(b'/repo'), b'', [b''])
        m2 = m._matches(match)

        self.assertEqual(m.keys(), m2.keys())

    def testMatchesDirectory(self):
        """Tests matches() on a relpath match on a directory, which should
        match against all files within said directory."""
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.match(
            util.localpath(b'/repo'), b'', [b'a/b'], default=b'relpath'
        )
        m2 = m._matches(match)

        self.assertEqual(
            [
                b'a/b/c/bar.py',
                b'a/b/c/bar.txt',
                b'a/b/c/foo.py',
                b'a/b/c/foo.txt',
                b'a/b/d/baz.py',
                b'a/b/d/qux.py',
                b'a/b/d/ten.txt',
                b'a/b/dog.py',
                b'a/b/fish.py',
            ],
            m2.keys(),
        )

    def testMatchesExactPath(self):
        """Tests matches() on an exact match on a directory, which should
        result in an empty manifest because you can't perform an exact match
        against a directory."""
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.exact([b'a/b'])
        m2 = m._matches(match)

        self.assertEqual([], m2.keys())

    def testMatchesCwd(self):
        """Tests matches() on a relpath match with the current directory ('.')
        when not in the root directory."""
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.match(
            util.localpath(b'/repo'), b'a/b', [b'.'], default=b'relpath'
        )
        m2 = m._matches(match)

        self.assertEqual(
            [
                b'a/b/c/bar.py',
                b'a/b/c/bar.txt',
                b'a/b/c/foo.py',
                b'a/b/c/foo.txt',
                b'a/b/d/baz.py',
                b'a/b/d/qux.py',
                b'a/b/d/ten.txt',
                b'a/b/dog.py',
                b'a/b/fish.py',
            ],
            m2.keys(),
        )

    def testMatchesWithPattern(self):
        """Tests matches() for files matching a pattern that reside
        deeper than the specified directory."""
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        match = matchmod.match(util.localpath(b'/repo'), b'', [b'a/b/*/*.txt'])
        m2 = m._matches(match)

        self.assertEqual(
            [b'a/b/c/bar.txt', b'a/b/c/foo.txt', b'a/b/d/ten.txt'], m2.keys()
        )

    def testGet(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        self.assertEqual(BIN_HASH_1, m.get(b'foo'))
        self.assertEqual((BIN_HASH_2, b'l'), m.find(b'bar/baz/qux.py'))
        self.assertIsNone(m.get(b'wat'))
        self.assertEqual(b'default', m.get(b'wat', b'default'))
        self.assertEqual(b'', m.flags(b'wat'))
        with self.assertRaises(KeyError):
            m.find(b'wat')

    def testItems(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        want = [(b'bar/baz/qux.py', BIN_HASH_2), (b'foo', BIN_HASH_1)]
        self.assertEqual(want, list(m.items()))
        self.assertEqual(want, list(m.iteritems()))

    def testWalk(self):
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        def walk(pat):
            match = matchmod.match(
                util.localpath(b'/repo'), b'', [pat], default=b'relpath'
            )
            return list(m.walk(match))

        self.assertEqual(m.keys(), walk(b''))
        self.assertEqual([b'app.py'], walk(b'app.py'))
        self.assertEqual(
            [b'a/c/london.py', b'a/c/paper.txt', b'a/c/paris.py'], walk(b'a/c')
        )

    def testWalkReportsMissingPaths(self):
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        bad = []
        match = matchmod.match(
            util.localpath(b'/repo'),
            b'',
            [b'a/b', b'nosuchfile'],
            default=b'relpath',
            badfn=lambda path, msg: bad.append(path),
        )

        # Missing paths are only reported once the walk is over, so that
        # commands print them after the files they found. Directories, such
        # as a/b, are not missing.
        walk = iter(m.walk(match))
        next(walk)
        self.assertEqual([], bad)
        list(walk)
        self.assertEqual([b'nosuchfile'], bad)

    def testFilesNotIn(self):
        m1 = self.parsemanifest(20, A_DEEPER_MANIFEST)
        m2 = m1.copy()
        del m2[b'a/b/c/bar.py']
        del m2[b'a/green.py']
        m2[b'a/b/c/new.py'] = BIN_HASH_1

        self.assertEqual({b'a/b/c/bar.py', b'a/green.py'}, m1.filesnotin(m2))
        self.assertEqual({b'a/b/c/new.py'}, m2.filesnotin(m1))

        match = matchmod.match(
            util.localpath(b'/repo'), b'', [b'a/b'], default=b'relpath'
        )
        self.assertEqual({b'a/b/c/bar.py'}, m1.filesnotin(m2, match=match))

    def testHasDir(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        self.assertTrue(m.hasdir(b'bar/baz'))
        self.assertFalse(m.hasdir(b'bar/baz/qux.py'))
        self.assertFalse(m.hasdir(b'nosuchdir'))


class testmanifestdict(unittest.TestCase, basemanifesttests):
    def parsemanifest(self, nodelen, text):
        return manifestmod.manifestdict(nodelen, text)

    def testHasDirWithConsecutiveSlashes(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        m.set(b'a//b', BIN_HASH_1, b'')
        with self.assertRaises(ValueError):
            m.hasdir(b'a')

    def testMissingKey(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        self.assertNotIn(None, m)
        with self.assertRaises(KeyError):
            del m[b'wat']
        with self.assertRaises(KeyError):
            m.setflag(b'wat', b'x')

    def testDirs(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        self.assertEqual([b'', b'bar', b'bar/baz'], sorted(iter(m.dirs())))
        self.assertTrue(m.hasdir(b''))

    def testTextIsStable(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        self.assertEqual(A_SHORT_MANIFEST, m.text())
        self.assertIs(m.text(), m.text())

        m[b'a'] = BIN_HASH_1
        self.assertEqual(b'a\0' + HASH_1 + b'\n' + A_SHORT_MANIFEST, m.text())
        self.assertIs(m.text(), m.text())
        del m[b'a']
        self.assertEqual(A_SHORT_MANIFEST, m.text())

    def testPathsThatArePrefixes(self):
        # A path can be a prefix of another, and '/' sorts after '\0'.
        paths = [b'a', b'a-b', b'a.b', b'a/b', b'a/b/c', b'a0', b'ab']
        text = b''.join(p + b'\0' + HASH_1 + b'\n' for p in sorted(paths))
        m = self.parsemanifest(20, text)

        self.assertEqual(sorted(paths), m.keys())
        for p in paths:
            self.assertIn(p, m)
        self.assertNotIn(b'a/', m)
        self.assertTrue(m.hasdir(b'a/b'))
        self.assertFalse(m.hasdir(b'a-b'))

    def testManifestLongHashes(self):
        m = self.parsemanifest(32, b'a\0' + b'f' * 64 + b'\n')
        self.assertEqual(binascii.unhexlify(b'f' * 64), m[b'a'])

    def testObviouslyBogusManifest(self):
        # This is a 163k manifest that came from oss-fuzz. It was a
        # timeout there, but when run normally it doesn't seem to
        # present any particular slowness.
        data = zlib.decompress(
            b'x\x9c\xed\xce;\n\x83\x00\x10\x04\xd0\x8deNa\x93~\xf1\x03\xc9q\xf4'
            b'\x14\xeaU\xbdB\xda\xd4\xe6Cj\xc1FA\xde+\x86\xe9f\xa2\xfci\xbb\xfb'
            b'\xa3\xef\xea\xba\xca\x7fk\x86q\x9a\xc6\xc8\xcc&\xb3\xcf\xf8\xb8|#'
            b'\x8a9\x00\xd8\xe6v\xf4\x01N\xe1\n\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00'
            b'\x00\x00\xc0\x8aey\x1d}\x01\xd8\xe0\xb9\xf3\xde\x1b\xcf\x17'
            b'\xac\xbe'
        )
        with self.assertRaises(ValueError):
            self.parsemanifest(20, data)


@unittest.skipIf(
    manifestmod.rustmod is None, 'Rust manifest extension not available'
)
class testrustmanifestdict(testmanifestdict):
    def parsemanifest(self, nodelen, text):
        return manifestmod.rustmod.ManifestDict(nodelen, text)

    @unittest.skip('the Rust manifest only supports 20-byte nodes')
    def testManifestLongHashes(self):
        pass

    def testBadValues(self):
        # The pure Python manifestdict does not check what it stores.
        m = self.parsemanifest(20, A_SHORT_MANIFEST)

        for node in (b'', b'a' * 19, b'a' * 21, b'a' * 32):
            with self.assertRaises(TypeError):
                m.set(b'foo', node, b'')
            with self.assertRaises(TypeError):
                m[b'foo'] = node
        for flag in (b'q', b'xx', b'lx'):
            with self.assertRaises(TypeError):
                m.set(b'foo', BIN_HASH_1, flag)
            with self.assertRaises(TypeError):
                m.setflag(b'foo', flag)
        # As in C, longer flags get their own message.
        with self.assertRaisesRegex(TypeError, 'flags must a 0 or 1 bytes'):
            m.set(b'foo', BIN_HASH_1, b'xx')

    def testConstructor(self):
        self.assertEqual(b'', manifestmod.rustmod.ManifestDict(20).text())

        # A read-only view does not stop the bytearray under it from
        # changing, so the manifest has to copy it.
        data = bytearray(A_SHORT_MANIFEST)
        view = memoryview(data).toreadonly()
        m = manifestmod.rustmod.ManifestDict(20, view)
        data[0:3] = b'zzz'
        self.assertEqual(A_SHORT_MANIFEST, m.text())

    def testFastDeltaReturnsText(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        m[b'a'] = BIN_HASH_1
        text, _ = m.fastdelta(bytearray(A_SHORT_MANIFEST), [(b'a', False)])
        self.assertIs(m.text(), text)

    def testPathTooLong(self):
        # The Rust line table limits paths to 65492 bytes, far more than file
        # systems allow, and the C implementation does not limit them.
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        longest = b'a' * 65492
        m.set(longest, BIN_HASH_1, b'x')
        self.assertIn(longest + b'\0' + HASH_1 + b'x\n', m.text())

        for path in (b'a' * 65493, b'b' * 100000):
            with self.assertRaises(ValueError):
                m.set(path, BIN_HASH_1, b'')
            with self.assertRaises(ValueError):
                m[path] = BIN_HASH_1
        with self.assertRaises(ValueError):
            self.parsemanifest(20, b'a' * 65493 + b'\0' + HASH_1 + b'\n')

    def testDirsAfterChanges(self):
        # Python's manifestdict caches `dirs` and never invalidates it, so
        # this only holds for the Rust one.
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        self.assertTrue(m.hasdir(b'bar/baz'))

        # Removing the only file in a directory drops the directory.
        del m[b'bar/baz/qux.py']
        self.assertFalse(m.hasdir(b'bar'))
        self.assertFalse(m.hasdir(b'bar/baz'))

        # Adding a file in a new directory brings it back.
        m[b'bar/baz/other.py'] = BIN_HASH_1
        self.assertTrue(m.hasdir(b'bar'))
        self.assertTrue(m.hasdir(b'bar/baz'))

    def testMatchException(self):
        m = self.parsemanifest(20, A_SHORT_MANIFEST)
        match = matchmod.match(util.localpath(b'/repo'), b'', [b're:.*'])

        def filt(path):
            if path == b'foo':
                assert False
            return True

        match.matchfn = filt
        # Unlike the base test, the matcher has to say it was tampered with.
        # Otherwise the Rust code uses its own equivalent of the matcher and
        # never calls `filt`.
        match._was_tampered_with = True
        with self.assertRaises(AssertionError):
            m._matches(match)


class testtreemanifest(unittest.TestCase, basemanifesttests):
    def parsemanifest(self, nodelen, text):
        return manifestmod.treemanifest(sha1nodeconstants, b'', text)

    def testWalkSubtrees(self):
        m = self.parsemanifest(20, A_DEEPER_MANIFEST)

        dirs = [s._dir for s in m.walksubtrees()]
        self.assertEqual(
            sorted(
                [b'', b'a/', b'a/c/', b'a/d/', b'a/b/', b'a/b/c/', b'a/b/d/']
            ),
            sorted(dirs),
        )

        match = matchmod.match(util.localpath(b'/repo'), b'', [b'path:a/b/'])
        dirs = [s._dir for s in m.walksubtrees(matcher=match)]
        self.assertEqual(sorted([b'a/b/', b'a/b/c/', b'a/b/d/']), sorted(dirs))


if __name__ == '__main__':
    silenttestrunner.main(__name__)
