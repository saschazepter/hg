# util.py - Common packaging utility code.
#
# Copyright 2019 Gregory Szorc <gregory.szorc@gmail.com>
#
# This software may be used and distributed according to the terms of the
# GNU General Public License version 2 or any later version.

# no-check-code because Python 3 native.

import glob
import os
import pathlib
import re
import shutil
import subprocess
import sys
import zipfile


def extract_zip_to_directory(source: pathlib.Path, dest: pathlib.Path):
    with zipfile.ZipFile(source, 'r') as zf:
        zf.extractall(dest)


def find_vc_runtime_dll(x64=False):
    """Finds Visual C++ Runtime DLL to include in distribution."""
    # We invoke vswhere to find the latest Visual Studio install.
    vswhere = (
        pathlib.Path(os.environ["ProgramFiles(x86)"])
        / "Microsoft Visual Studio"
        / "Installer"
        / "vswhere.exe"
    )

    if not vswhere.exists():
        raise Exception(
            "could not find vswhere.exe: %s does not exist" % vswhere
        )

    args = [
        str(vswhere),
        # -products * is necessary to return results from Build Tools
        # (as opposed to full IDE installs).
        "-products",
        "*",
        "-requires",
        "Microsoft.VisualCpp.Redist.14.Latest",
        "-latest",
        "-property",
        "installationPath",
    ]

    vs_install_path = pathlib.Path(
        os.fsdecode(subprocess.check_output(args).strip())
    )

    # This just gets us a path like
    # C:\Program Files (x86)\Microsoft Visual Studio\2019\Community
    # Actually vcruntime140.dll is under a path like:
    # VC\Redist\MSVC\<version>\<arch>\Microsoft.VC14<X>.CRT\vcruntime140.dll.

    arch = "x64" if x64 else "x86"

    search_glob = (
        r"%s\VC\Redist\MSVC\*\%s\Microsoft.VC14*.CRT\vcruntime140.dll"
        % (vs_install_path, arch)
    )

    candidates = glob.glob(search_glob, recursive=True)

    for candidate in reversed(candidates):
        return pathlib.Path(candidate)

    raise Exception("could not find vcruntime140.dll")


def normalize_windows_version(version):
    """Normalize Mercurial version string so WiX/Inno accepts it.

    Version strings have to be numeric ``A.B.C[.D]`` to conform with MSI's
    requirements, and each component is an unsigned integer.

    A release candidate ``X.YrcN`` becomes ``X.(Y-1).(90+N)``, so that it
    sorts before the ``X.Y`` release: ``7.3rc1`` is ``7.2.91.0``. The 4th
    version component is the commit count of the ``+`` suffix, when there is
    one.

    Release candidates of point releases (``X.Y.ZrcN``) are not supported.

    >>> normalize_windows_version("5.3")
    '5.3.0'

    >>> normalize_windows_version("5.3rc0")
    '5.2.90.0'

    >>> normalize_windows_version("5.3rc1")
    '5.2.91.0'

    >>> normalize_windows_version("5.3rc1+hg2.abcdef")
    '5.2.91.2'

    >>> normalize_windows_version("5.3+hg2.abcdef")
    '5.3.0.2'

    >>> normalize_windows_version("7.0rc0")
    '6.9.90.0'

    >>> normalize_windows_version("7.2.4.post1.dev12+h1234abcd")
    '7.2.4.12'

    >>> normalize_windows_version("7.3rc0.post1.dev3+h1234abcd.d20261126")
    '7.2.90.3'

    >>> normalize_windows_version("5.3.1rc2")
    Traceback (most recent call last):
    ...
    ValueError: release candidate of a point release: 5.3.1rc2
    """
    requested_version = version
    if '+' in version:
        version, extra = version.split('+', 1)
    else:
        extra = None

    # 7.2.4.post1.dev12+h1234abcd, from setuptools-scm, goes as 7.2.4+hg12
    scm_match = re.fullmatch(r'(.+)\.post\d+\.dev(\d+)', version)
    if scm_match is not None:
        version = scm_match.group(1)
        extra = 'hg%s' % scm_match.group(2)

    # 4.9rc0
    if version[:-1].endswith('rc'):
        rc = int(version[-1:])
        version = version[:-3]
    else:
        rc = None

    if extra:
        # hg<commit count>.<hash>+<date>
        count = int(extra.split('.')[0][2:])
    else:
        count = None

    # Ensure we have at least X.Y version components.
    versions = [int(v) for v in version.split('.')]
    while len(versions) < 3:
        versions.append(0)

    if rc is not None:
        major, minor, point = versions[0:3]
        if point != 0:
            raise ValueError(
                'release candidate of a point release: %s' % requested_version
            )
        if minor == 0:
            # 7.0rc1 goes as 6.9.91.
            # The second number always stop at 9 in Mercurial.
            major, minor = major - 1, 10
        versions = [major, minor - 1, 90 + rc, 0 if count is None else count]
    elif len(versions) < 4 and count is not None:
        versions.append(count)

    return '.'.join('%d' % x for x in versions[0:4])


def process_install_rules(
    rules: list, source_dir: pathlib.Path, dest_dir: pathlib.Path
):
    for source, dest in rules:
        if '*' in source:
            if not dest.endswith('/'):
                raise ValueError('destination must end in / when globbing')

            # We strip off the source path component before the first glob
            # character to construct the relative install path.
            prefix_end_index = source[: source.index('*')].rindex('/')
            relative_prefix = source_dir / source[0:prefix_end_index]

            for res in glob.glob(str(source_dir / source), recursive=True):
                source_path = pathlib.Path(res)

                if source_path.is_dir():
                    continue

                rel_path = source_path.relative_to(relative_prefix)

                dest_path = dest_dir / dest[:-1] / rel_path

                dest_path.parent.mkdir(parents=True, exist_ok=True)
                print('copying %s to %s' % (source_path, dest_path))
                shutil.copy(source_path, dest_path)

        # Simple file case.
        else:
            source_path = pathlib.Path(source)

            if dest.endswith('/'):
                dest_path = pathlib.Path(dest) / source_path.name
            else:
                dest_path = pathlib.Path(dest)

            full_source_path = source_dir / source_path
            full_dest_path = dest_dir / dest_path

            full_dest_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(full_source_path, full_dest_path)
            print('copying %s to %s' % (full_source_path, full_dest_path))


def compute_scm_version(source_dir: pathlib.Path) -> str:
    """Compute the version string of the source with setuptools-scm.

    This works before anything was built.  It uses the configuration of
    ``pyproject.toml``, like the build does, and the setuptools-scm of the
    packaging requirements.
    """
    process = subprocess.run(
        [sys.executable, '-m', 'setuptools_scm'],
        cwd=str(source_dir),
        check=True,
        stdout=subprocess.PIPE,
    )
    return process.stdout.decode('ascii').strip()
