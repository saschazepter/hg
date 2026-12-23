# This is the mercurial setup script.

import atexit  # no-atexit-check
import ctypes
import logging
import os
import re
import shutil
import ssl
import stat
import subprocess
import sys
import sysconfig
import tempfile

if not ssl.HAS_TLSv1_2 and not ssl.HAS_TLSv1_3:
    error = """
The `ssl` module does not advertise support for TLS 1.2 or later.
Please make sure that your Python installation was compiled against an OpenSSL
version enabling these features (likely this requires the OpenSSL version to
be at least 1.0.1).
"""
    print(error, file=sys.stderr)
    sys.exit(1)


def _split_arguments():
    """read a command line argument if it exists"""
    argv = sys.argv
    exec_name = argv[0]
    argv = argv[1:]
    suffix = []
    ARG_END = "--"
    if ARG_END in argv:
        args_end = argv.index("--")
        suffix = argv[args_end:]
        argv = argv[:args_end]

    return ([exec_name], argv, suffix)


def read_argument(argument, default=None):
    """read a command line argument if it exists"""
    exec_part, argv, suffix = _split_arguments()
    argument = "--" + argument

    value = default
    if argument in argv:
        index = argv.index(argument)
        if index + 1 == len(argv):
            error = "%s requires a value" % argument
            print(error, file=sys.stderr)
            sys.exit(2)
        value = argv[index + 1]
        del argv[index]
        del argv[index]
    # update sys.argv arguments
    sys.argv[:] = exec_part + argv + suffix
    return value


def read_flag(argument, default=False, *, keep=False):
    """read a command line argument if it exists

    With `keep`, the flag stays on the command line for setuptools to parse.
    """
    exec_part, argv, suffix = _split_arguments()

    argument = '--' + argument

    value = argument in argv
    if value and not keep:
        index = argv.index(argument)
        del argv[index]
    # update sys.argv arguments
    sys.argv[:] = exec_part + argv + suffix
    return value


# must run early to clean up sys.argv before it is used by setup tool
exec_type = read_argument('hg-exec-type', "default")

# Should we build and ship `--rhg` too.
with_rhg = read_flag('rhg')

# Should we build and ship `jif` related binary too
with_jif = read_flag('jif')

DYLIB_SUFFIX = sysconfig.get_config_vars()['EXT_SUFFIX']

# Solaris Python packaging brain damage
try:
    import hashlib

    sha = hashlib.sha1()
except ImportError:
    try:
        import sha

        del sha  # silence unused import warning
    except ImportError:
        raise SystemExit(
            "Couldn't import standard hashlib (incomplete Python install)."
        )

try:
    import zlib

    del zlib  # silence unused import warning
except ImportError:
    raise SystemExit(
        "Couldn't import standard zlib (incomplete Python install)."
    )

try:
    import bz2

    del bz2  # silence unused import warning
except ImportError:
    raise SystemExit(
        "Couldn't import standard bz2 (incomplete Python install)."
    )

from setuptools import setup, Command, Extension, Distribution
from setuptools.command.build import build
from setuptools.command.build_ext import build_ext
from setuptools.command.build_py import build_py
from setuptools.command.install import install
from setuptools.command.install_lib import install_lib

from setuptools.errors import (
    CCompilerError,
    BaseError as DistutilsError,
    ExecError as DistutilsExecError,
)

# no setuptools.command.build_scripts
from distutils.command.build_scripts import build_scripts
from distutils.errors import DistutilsArgError

from distutils.spawn import spawn
from distutils import file_util
from distutils.sysconfig import get_python_inc
from distutils.ccompiler import new_compiler

# raise an explicit error if setuptools_scm is not importable
try:
    import setuptools_scm
except ImportError:
    raise SystemExit(
        "Couldn't import setuptools_scm (direct call of setup.py?)."
    )
else:
    del setuptools_scm


ispypy = "PyPy" in sys.version


def sysstr(s):
    return s.decode('latin-1')


def eprint(*args, **kwargs):
    kwargs['file'] = sys.stderr
    print(*args, **kwargs)


def write_if_changed(path, content):
    """Write content to a file iff the content hasn't changed."""
    if os.path.exists(path):
        with open(path, 'rb') as fh:
            current = fh.read()
    else:
        current = b''

    if current != content:
        with open(path, 'wb') as fh:
            fh.write(content)


# the longest path a Unix socket can bind to, on macOS (108 bytes on Linux)
_UNIX_SOCKET_PATH_MAX = 103


def _isolate_sccache_server():
    """make the builds use an sccache server of their own

    sccache only reuses a crate built at the same absolute path.  setuptools
    run each build in a random directory, defeating the cache.

    The SCCACHE_BASEDIRS variable an be used to strips base directories from
    the paths sccache uses for its caching. However SCCACHE_BASEDIRS is read
    when the sccache server start, and since the build directory is random, we
    know what to set it to within each build.

    So we need each build to use it's own sccache server (sharing its
    SCCACHE_DIR with other servers).

    This function make sure we set `SCCACHE_BASEDIRS` appropriatly and use
    SCCACHE_SERVER_UDS to ensure a new server will be started for this build.
    It also make sure the server will be shutdown at the end of the build.

    This happens whether or not the build uses sccache, since it can be set up
    in ways this script cannot see (a Cargo config, a `CC` wrapper…). These
    variables mean nothing to other tools, and no server starts unless a
    compilation goes through sccache.

    To keep using a server started beforehand, for example one whose storage
    settings only exist in the environment it started in, set
    `SCCACHE_SERVER_PORT` (4226 by default) or `SCCACHE_SERVER_UDS` to reach
    it: this function then leaves sccache alone.
    """
    server_variables = ('SCCACHE_SERVER_UDS', 'SCCACHE_SERVER_PORT')
    if any(name in os.environ for name in server_variables):
        # the caller picked the server
        return
    # a socket path must be short, keep it out of the source tree
    socket_dir = tempfile.mkdtemp(prefix='hg-sccache-')
    socket_path = os.path.join(socket_dir, 'server.sock')
    if len(socket_path) > _UNIX_SOCKET_PATH_MAX:
        # no server could start there (a long `TMPDIR`), leave sccache alone
        os.rmdir(socket_dir)
        return
    os.environ['SCCACHE_SERVER_UDS'] = socket_path

    base_dirs = [os.path.dirname(os.path.abspath(__file__))]
    if 'SCCACHE_BASEDIRS' in os.environ:
        base_dirs.append(os.environ['SCCACHE_BASEDIRS'])
    os.environ['SCCACHE_BASEDIRS'] = os.pathsep.join(base_dirs)

    atexit.register(_stop_sccache_server, socket_dir)


def _stop_sccache_server(socket_dir):
    """stop the server `_isolate_sccache_server` set up, if a build started it

    Stopping it prints its statistics, the only report of what this build got
    from the cache.
    """
    if os.path.exists(os.environ['SCCACHE_SERVER_UDS']):
        sccache = os.environ.get('RUSTC_WRAPPER', '')
        if os.path.basename(sccache) not in ('sccache', 'sccache.exe'):
            # set up some other way, hopefully from the PATH
            sccache = 'sccache'
        try:
            subprocess.run([sccache, '--stop-server'], check=False)
        except FileNotFoundError:
            # it stops by itself once idle (`SCCACHE_IDLE_TIMEOUT`)
            pass
    shutil.rmtree(socket_dir, ignore_errors=True)


VALID_EXEC_TYPE = (
    # the default option (script)
    "default",
    # pass the `hg` script as `scripts` argument
    "script",
    # pass `mercurial.__main__.run` as an entry point
    "entry-point",
    # a minimal binary frontend that call the python after
    "rust-front",
)
if exec_type == "default":
    exec_type = "script"

# before the Rust builds are declared, as some copy the environment
_isolate_sccache_server()

scripts = []
console_scripts = []
rust_extensions = []

entry_points = {'console_scripts': console_scripts}

if exec_type == "script":
    scripts.append('hg')
elif exec_type == "entry-point":
    console_scripts.append("hg = mercurial.__main__:run")
elif exec_type == "rust-front":
    from setuptools_rust import RustBin

    rust_extensions.append(
        RustBin(
            "hg",
            path="rust/hg-bin/Cargo.toml",
        )
    )
    console_scripts.append(".__hg_internal__ = mercurial.__main__:run")
else:
    error = "invalid hg-exec-type: %s" % exec_type
    print(error, file=sys.stderr)
    error = "use one of: %s" % ', '.join(VALID_EXEC_TYPE)
    print(error, file=sys.stderr)
    sys.exit(2)

if with_rhg:
    from setuptools_rust import RustBin

    rust_extensions.append(
        RustBin(
            "rhg",
            path="rust/rhg/Cargo.toml",
        )
    )

if with_jif:
    from setuptools_rust import RustBin

    rust_extensions.append(
        RustBin(
            "jf",
            path="rust/jif/Cargo.toml",
        )
    )

print("using executable type for 'hg':", exec_type)


if os.name == 'nt':
    # We remove hg.bat if we are able to build hg.exe.
    scripts.append('contrib/win32/hg.bat')


def cancompile(cc, code):
    tmpdir = tempfile.mkdtemp(prefix='hg-install-')
    oldstderr = None
    try:
        fname = os.path.join(tmpdir, 'testcomp.c')
        with open(fname, 'w') as file:
            file.write(code)
        oldstderr = os.dup(sys.stderr.fileno())
        # Redirect stderr to /dev/null to hide any error messages
        # from the compiler.
        # This will have to be changed if we ever have to check
        # for a function on Windows.
        with open('/dev/null', 'w') as devnull:
            os.dup2(devnull.fileno(), sys.stderr.fileno())
        objects = cc.compile([fname], output_dir=tmpdir)
        cc.link_executable(objects, os.path.join(tmpdir, "a.out"))
        return True
    except Exception:
        return False
    finally:
        if oldstderr is not None:
            os.dup2(oldstderr, sys.stderr.fileno())
        shutil.rmtree(tmpdir)


# simplified version of distutils.ccompiler.CCompiler.has_function
# that actually removes its temporary files.
def hasfunction(cc, funcname):
    code = 'int main(void) { %s(); }\n' % funcname
    return cancompile(cc, code)


def hasheader(cc, headername):
    code = '#include <%s>\nint main(void) { return 0; }\n' % headername
    return cancompile(cc, code)


# py2exe needs to be installed to work
try:
    import py2exe

    py2exe.patch_distutils()
    py2exeloaded = True
    # import py2exe's patched Distribution class
    from distutils.core import Distribution
except ImportError:
    py2exeloaded = False


def runcmd(cmd, env, cwd=None):
    p = subprocess.Popen(
        cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, cwd=cwd
    )
    out, err = p.communicate()
    return p.returncode, out, err


class hgcommand:
    def __init__(self, cmd, env):
        self.cmd = cmd
        self.env = env

    def __repr__(self):
        return f"<hgcommand cmd={self.cmd} env={self.env}>"

    def run(self, args):
        cmd = self.cmd + args
        returncode, out, err = runcmd(cmd, self.env)
        err = filterhgerr(err)
        if err:
            print("stderr from '%s':" % (' '.join(cmd)), file=sys.stderr)
            print(err, file=sys.stderr)
        if returncode != 0:
            print(
                "non zero-return '%s': %d" % (' '.join(cmd), returncode),
                file=sys.stderr,
            )
            return b''
        return out


def filterhgerr(err):
    # If root is executing setup.py, but the repository is owned by
    # another user (as in "sudo python setup.py install") we will get
    # trust warnings since the .hg/hgrc file is untrusted. That is
    # fine, we don't want to load it anyway.  Python may warn about
    # a missing __init__.py in mercurial/locale, we also ignore that.
    err = [
        e
        for e in err.splitlines()
        if (
            not e.startswith(b'not trusting file')
            and not e.startswith(b'warning: Not importing')
            and not (
                e.startswith(b'obsolete feature not enabled')
                or e.startswith(b'"obsolete" feature not enabled')
            )
            and not e.startswith(b'*** failed to import extension')
            and not e.startswith(b'devel-warn:')
            and not (
                e.startswith(b'(third party extension')
                and e.endswith(b'or newer of Mercurial; disabling)')
            )
        )
    ]
    return b'\n'.join(b'  ' + e for e in err)


def localhgenv(pure_python=True):
    """Get an environment dictionary to use for invoking or importing
    mercurial from the local repository."""
    # Execute hg out of this directory with a custom environment which takes
    # care to not use any hgrc files and do no localization.
    env = {
        'HGRCPATH': '',
        'LANGUAGE': 'C',
        'PATH': '',
    }  # make pypi modules that use os.environ['PATH'] happy
    if pure_python:
        env['HGMODULEPOLICY'] = 'py'
    if 'LD_LIBRARY_PATH' in os.environ:
        env['LD_LIBRARY_PATH'] = os.environ['LD_LIBRARY_PATH']
    if 'SystemRoot' in os.environ:
        # SystemRoot is required by Windows to load various DLLs.  See:
        # https://bugs.python.org/issue13524#msg148850
        env['SystemRoot'] = os.environ['SystemRoot']
    return env


version = ''


class hgbuild(build):
    # Insert hgbuildmo first so that files in mercurial/locale/ are found
    # when build_py is run next.
    sub_commands = [('build_mo', None)] + build.sub_commands


class hgbuildmo(build):
    description = "build translations (.mo files)"

    def run(self):
        result = self._run()
        if (
            not result
            and os.environ.get('MERCURIAL_SETUP_FORCE_TRANSLATIONS') == '1'
        ):
            raise DistutilsExecError("failed to build translations")

    def _run(self):
        try:
            from shutil import which as find_executable
        except ImportError:
            # Deprecated in py3.12
            from distutils.spawn import find_executable

        if not find_executable('msgfmt'):
            logging.warning(
                "could not find msgfmt executable, no translations "
                "will be built"
            )
            return False

        podir = 'i18n'
        if not os.path.isdir(podir):
            logging.warning("could not find %s/ directory", podir)
            return False

        join = os.path.join
        for po in os.listdir(podir):
            if not po.endswith('.po'):
                continue
            pofile = join(podir, po)
            modir = join('locale', po[:-3], 'LC_MESSAGES')
            mofile = join(modir, 'hg.mo')
            mobuildfile = join('mercurial', mofile)
            cmd = ['msgfmt', '-v', '-o', mobuildfile, pofile]
            if sys.platform != 'sunos5':
                # msgfmt on Solaris does not know about -c
                cmd.append('-c')
            self.mkpath(join('mercurial', modir))
            self.make_file([pofile], mobuildfile, spawn, (cmd,))
        return True


class hgdist(Distribution):
    pure = False
    rust = False
    no_rust = False
    rust_ready = False
    cffi = ispypy

    global_options = Distribution.global_options + [
        ('pure', None, "use pure (slow) Python code instead of C extensions"),
        ('rust', None, "use Rust extensions additionally to C extensions"),
        (
            'no-rust',
            None,
            "do not use Rust extensions additionally to C extensions",
        ),
        (
            'rust-ready',
            None,
            "install the Rust extensions without using them by default",
        ),
    ]

    negative_opt = Distribution.negative_opt.copy()
    boolean_options = ['pure', 'rust', 'no-rust', 'rust-ready']
    negative_opt['no-rust'] = 'rust'

    def parse_command_line(self):
        """parse the command line, then reject contradictory flavors"""
        parsed = Distribution.parse_command_line(self)
        if self.pure and self.rust:
            raise DistutilsArgError("--pure and --rust are exclusive")
        if self.rust and self.rust_ready:
            raise DistutilsArgError("--rust and --rust-ready are exclusive")
        if self.pure and self.rust_ready:
            raise DistutilsArgError("--pure and --rust-ready are exclusive")
        return parsed

    def _set_command_options(self, command_obj, option_dict=None):
        # Not all distutils versions in the wild have boolean_options.
        # This should be cleaned up when we're Python 3 only.
        command_obj.boolean_options = (
            getattr(command_obj, 'boolean_options', []) + self.boolean_options
        )
        return Distribution._set_command_options(
            self, command_obj, option_dict=option_dict
        )

    def ships_rust_extensions(self):
        """Are the Rust extensions installed?

        They are built here too, unless `build_ext --no-rust` leaves that to
        an external build.
        """
        return self.rust or self.rust_ready

    def has_ext_modules(self):
        # self.ext_modules is emptied in hgbuildpy.finalize_options which is
        # too late for some cases
        return not self.pure and Distribution.has_ext_modules(self)


# This is ugly as a one-liner. So use a variable.
buildextnegops = dict(getattr(build_ext, 'negative_options', {}))
buildextnegops['no-zstd'] = 'zstd'
buildextnegops['no-rust'] = 'rust'


class hgbuildext(build_ext):
    user_options = build_ext.user_options + [
        ('zstd', None, 'compile zstd bindings [default]'),
        ('no-zstd', None, 'do not compile zstd bindings'),
        (
            'rust',
            None,
            'compile Rust extensions if they are installed '
            '(requires Cargo) [default]',
        ),
        ('no-rust', None, 'do not compile Rust extensions'),
    ]

    boolean_options = build_ext.boolean_options + ['zstd', 'rust']
    negative_opt = buildextnegops

    def initialize_options(self):
        self.zstd = True
        self.rust = True

        return build_ext.initialize_options(self)

    def finalize_options(self):
        # Unless overridden by the end user, build extensions in parallel.
        # Only influences behavior on Python 3.5+.
        if getattr(self, 'parallel', None) is None:
            self.parallel = True

        return build_ext.finalize_options(self)

    def run(self):
        # setuptools-rust installs everything in the scripts build dir, even
        # if it was from a previous build. Let's clear the dir here first.
        scripts_dir = self.get_finalized_command('build_scripts').build_dir
        if os.path.isdir(scripts_dir):
            shutil.rmtree(scripts_dir)
        return build_ext.run(self)

    def build_extensions(self):
        # Filter out zstd if disabled via argument.
        if not self.zstd:
            self.extensions = [
                e for e in self.extensions if e.name != 'mercurial.zstd'
            ]

        # Build the Rust extension module if it is installed and its build is
        # not explicitly disabled (for external build as Linux distributions
        # would do)
        if self.distribution.ships_rust_extensions() and self.rust:
            if not sys.platform.startswith('linux'):
                logging.warning(
                    "rust extensions have only been tested on Linux "
                    "and may not behave correctly on other platforms"
                )
        else:
            # setuptools-rust builds what this list (the one given to
            # `setup()`) holds, once this command is done
            rust_extensions[:] = [
                e for e in rust_extensions if e.name != RUST_EXT_MODULE
            ]

        if not self.distribution.ships_rust_extensions():
            # a previous build may have left the Rust extension module in the
            # build directory (or in the source tree for an in-place build):
            # it must not be shipped.
            if self.editable_mode:
                target_dir = ''
            else:
                target_dir = self.build_lib
            stale_path = os.path.join(target_dir, *RUST_EXT_MODULE.split('.'))
            stale_path += DYLIB_SUFFIX
            if os.path.exists(stale_path):
                os.unlink(stale_path)

        return build_ext.build_extensions(self)

    def build_extension(self, ext):
        try:
            build_ext.build_extension(self, ext)
        except CCompilerError:
            if not getattr(ext, 'optional', False):
                raise
            logging.warning(
                "Failed to build optional extension '%s' (skipping)", ext.name
            )


class hgbuildscripts(build_scripts):
    def run(self):
        if os.name != 'nt' or self.distribution.pure:
            return build_scripts.run(self)

        exebuilt = False
        try:
            self.run_command('build_hgexe')
            exebuilt = True
        except (DistutilsError, CCompilerError):
            logging.warning('failed to build optional hg.exe')

        if exebuilt:
            # Copying hg.exe to the scripts build directory ensures it is
            # installed by the install_scripts command.
            hgexecommand = self.get_finalized_command('build_hgexe')
            dest = os.path.join(self.build_dir, 'hg.exe')
            self.mkpath(self.build_dir)
            self.copy_file(hgexecommand.hgexepath, dest)

            # Remove hg.bat because it is redundant with hg.exe.
            self.scripts.remove('contrib/win32/hg.bat')

        return build_scripts.run(self)


class hgbuildpy(build_py):
    def finalize_options(self):
        build_py.finalize_options(self)

        if self.distribution.pure:
            self.distribution.ext_modules = []
        elif self.distribution.cffi:
            from mercurial.cffi import (
                bdiffbuild,
                mpatchbuild,
            )

            exts = [
                mpatchbuild.ffi.distutils_extension(),
                bdiffbuild.ffi.distutils_extension(),
            ]
            # cffi modules go here
            if sys.platform == 'darwin':
                from mercurial.cffi import osutilbuild

                exts.append(osutilbuild.ffi.distutils_extension())
            self.distribution.ext_modules = exts
        else:
            h = os.path.join(get_python_inc(), 'Python.h')
            if not os.path.exists(h):
                raise SystemExit(
                    'Python headers are required to build '
                    'Mercurial but weren\'t found in %s' % h
                )

    def run(self):
        # Only `--rust` enables the Rust extensions: `--rust-ready` installs
        # them but keeps them out of the default policy.
        rust = self.distribution.rust
        if self.distribution.pure:
            modulepolicy = 'py'
        elif self.build_lib == '.':
            # in-place build should run without rebuilding and Rust extensions
            modulepolicy = 'rust+c-allow' if rust else 'allow'
        else:
            modulepolicy = 'rust+c' if rust else 'c'

        # tell the `hg-bin` build what it ships (see `rust/hg-bin/build.rs`):
        # cargo inherits the environment and runs after `build_py`
        if self.distribution.cffi:
            # PyPy runs the cffi modules, whatever `__modulepolicy__` says
            os.environ['HG_BIN_MODULE_POLICY'] = 'cffi'
            os.environ['HG_BIN_RUST_AVAILABLE'] = '0'
        elif self.distribution.ships_rust_extensions():
            os.environ['HG_BIN_MODULE_POLICY'] = modulepolicy
            os.environ['HG_BIN_RUST_AVAILABLE'] = '1'
        else:
            os.environ['HG_BIN_MODULE_POLICY'] = modulepolicy
            os.environ['HG_BIN_RUST_AVAILABLE'] = '0'

        content = b''.join(
            [
                b'# this file is autogenerated by setup.py\n',
                b'modulepolicy = b"%s"\n' % modulepolicy.encode('ascii'),
                b'exec_type = b"%s"\n' % exec_type.encode('ascii'),
            ]
        )

        if self.editable_mode:
            here = os.path.dirname(__file__)
            basepath = os.path.join(here, 'mercurial')
        else:
            basepath = os.path.join(self.build_lib, 'mercurial')
            self.mkpath(basepath)

        write_if_changed(os.path.join(basepath, '__modulepolicy__.py'), content)

        build_py.run(self)


class buildhgextindex(Command):
    description = 'generate prebuilt index of hgext (for frozen package)'
    user_options = []
    _indexfilename = 'hgext/__index__.py'

    def initialize_options(self):
        pass

    def finalize_options(self):
        pass

    def run(self):
        if os.path.exists(self._indexfilename):
            with open(self._indexfilename, 'w') as f:
                f.write('# empty\n')

        # here no extension enabled, disabled() lists up everything
        code = (
            'import pprint; from mercurial import extensions; '
            'ext = extensions.disabled();'
            'ext.pop("__index__", None);'
            'pprint.pprint(ext)'
        )
        returncode, out, err = runcmd(
            [sys.executable, '-c', code], localhgenv()
        )
        if err or returncode != 0:
            raise DistutilsExecError(err)

        with open(self._indexfilename, 'wb') as f:
            f.write(b'# this file is autogenerated by setup.py\n')
            f.write(b'docs = ')
            f.write(out)


class buildhgexe(build_ext):
    description = 'compile hg.exe from mercurial/exewrapper.c'

    LONG_PATHS_MANIFEST = """\
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel
          level="asInvoker"
          uiAccess="false"
        />
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows Vista -->
      <supportedOS Id="{e2011457-1546-43c5-a5fe-008deee3d3f0}"/>
      <!-- Windows 7 -->
      <supportedOS Id="{35138b9a-5d96-4fbd-8e2d-a2440225f93a}"/>
      <!-- Windows 8 -->
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
      <!-- Windows 8.1 -->
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
      <!-- Windows 10 and Windows 11 -->
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings
        xmlns:ws2="http://schemas.microsoft.com/SMI/2016/WindowsSettings">
      <ws2:longPathAware>true</ws2:longPathAware>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32"
                        name="Microsoft.Windows.Common-Controls"
                        version="6.0.0.0"
                        processorArchitecture="*"
                        publicKeyToken="6595b64144ccf1df"
                        language="*" />
    </dependentAssembly>
  </dependency>
</assembly>
"""

    def initialize_options(self):
        build_ext.initialize_options(self)

    def build_extensions(self):
        if os.name != 'nt':
            return
        if isinstance(self.compiler, HackedMingw32CCompiler):
            self.compiler.compiler_so = self.compiler.compiler  # no -mdll
            self.compiler.dll_libraries = []  # no -lmsrvc90

        pythonlib = None

        dirname = os.path.dirname(self.get_ext_fullpath('dummy'))
        self.hgtarget = os.path.join(dirname, 'hg')

        if getattr(sys, 'dllhandle', None):
            # Different Python installs can have different Python library
            # names. e.g. the official CPython distribution uses pythonXY.dll
            # and MinGW uses libpythonX.Y.dll.
            _kernel32 = ctypes.windll.kernel32
            _kernel32.GetModuleFileNameA.argtypes = [
                ctypes.c_void_p,
                ctypes.c_void_p,
                ctypes.c_ulong,
            ]
            _kernel32.GetModuleFileNameA.restype = ctypes.c_ulong
            size = 1000
            buf = ctypes.create_string_buffer(size + 1)
            filelen = _kernel32.GetModuleFileNameA(
                sys.dllhandle, ctypes.byref(buf), size
            )

            if filelen > 0 and filelen != size:
                dllbasename = os.path.basename(buf.value)
                if not dllbasename.lower().endswith(b'.dll'):
                    raise SystemExit(
                        'Python DLL does not end with .dll: %s' % dllbasename
                    )
                pythonlib = dllbasename[:-4]

                # Copy the pythonXY.dll next to the binary so that it runs
                # without tampering with PATH.
                dest = os.path.join(
                    os.path.dirname(self.hgtarget),
                    os.fsdecode(dllbasename),
                )

                if not os.path.exists(dest):
                    shutil.copy(buf.value, dest)

                # Also overwrite python3.dll so that hgext.git is usable.
                # TODO: also handle the MSYS flavor
                python_x = os.path.join(
                    os.path.dirname(os.fsdecode(buf.value)),
                    "python3.dll",
                )

                if os.path.exists(python_x):
                    dest = os.path.join(
                        os.path.dirname(self.hgtarget),
                        os.path.basename(python_x),
                    )

                    shutil.copy(python_x, dest)

        if not pythonlib:
            logging.warning(
                'could not determine Python DLL filename; assuming pythonXY'
            )

            hv = sys.hexversion
            pythonlib = b'python%d%d' % (hv >> 24, (hv >> 16) & 0xFF)

        logging.info('using %s as Python library name', pythonlib)
        with open('mercurial/hgpythonlib.h', 'wb') as f:
            f.write(b'/* this file is autogenerated by setup.py */\n')
            f.write(b'#define HGPYTHONLIB "%s"\n' % pythonlib)

        objects = self.compiler.compile(
            ['mercurial/exewrapper.c'],
            output_dir=self.build_temp,
            macros=[('_UNICODE', None), ('UNICODE', None)],
        )
        self.compiler.link_executable(objects, self.hgtarget, libraries=[])

        self.addlongpathsmanifest()

    def addlongpathsmanifest(self):
        """Add manifest pieces so that hg.exe understands long paths

        Why resource #1 should be used for .exe manifests? I don't know and
        wasn't able to find an explanation for mortals. But it seems to work.
        """
        exefname = self.compiler.executable_filename(self.hgtarget)
        fdauto, manfname = tempfile.mkstemp(suffix='.hg.exe.manifest')
        os.close(fdauto)
        with open(manfname, 'w', encoding="UTF-8") as f:
            f.write(self.LONG_PATHS_MANIFEST)
        logging.info("long paths manifest is written to '%s'", manfname)
        outputresource = '-outputresource:%s;#1' % exefname
        logging.info("running mt.exe to update hg.exe's manifest in-place")

        self.spawn(
            [
                self.compiler.mt,
                '-nologo',
                '-manifest',
                manfname,
                outputresource,
            ]
        )
        logging.info("done updating hg.exe's manifest")
        os.remove(manfname)

    @property
    def hgexepath(self):
        return os.path.join(
            os.path.dirname(self.get_ext_fullpath('dummy')), 'hg.exe'
        )


class hgbuilddoc(Command):
    description = 'build documentation'
    user_options = [
        ('man', None, 'generate man pages'),
        ('html', None, 'generate html pages'),
    ]

    def initialize_options(self):
        self.man = None
        self.html = None

    def finalize_options(self):
        # If --man or --html are set, only generate what we're told to.
        # Otherwise generate everything.
        have_subset = self.man is not None or self.html is not None

        if have_subset:
            self.man = True if self.man else False
            self.html = True if self.html else False
        else:
            self.man = True
            self.html = True

    def run(self):
        def normalizecrlf(p):
            with open(p, 'rb') as fh:
                orig = fh.read()

            if b'\r\n' not in orig:
                return

            logging.info('normalizing %s to LF line endings', p)
            with open(p, 'wb') as fh:
                fh.write(orig.replace(b'\r\n', b'\n'))

        def gentxt(root):
            txt = 'doc/%s.txt' % root
            logging.info('generating %s', txt)
            res, out, err = runcmd(
                [sys.executable, 'gendoc.py', root], os.environ, cwd='doc'
            )
            if res:
                raise SystemExit(
                    'error running gendoc.py: %s'
                    % '\n'.join([sysstr(out), sysstr(err)])
                )

            with open(txt, 'wb') as fh:
                fh.write(out)

        def gengendoc(root):
            gendoc = 'doc/%s.gendoc.txt' % root

            logging.info('generating %s', gendoc)
            res, out, err = runcmd(
                [sys.executable, 'gendoc.py', '%s.gendoc' % root],
                os.environ,
                cwd='doc',
            )
            if res:
                raise SystemExit(
                    'error running gendoc: %s'
                    % '\n'.join([sysstr(out), sysstr(err)])
                )

            with open(gendoc, 'wb') as fh:
                fh.write(out)

        def genman(root):
            logging.info('generating doc/%s', root)
            res, out, err = runcmd(
                [
                    sys.executable,
                    'runrst',
                    'hgmanpage',
                    '--halt',
                    'warning',
                    '--strip-elements-with-class',
                    'htmlonly',
                    '%s.txt' % root,
                    root,
                ],
                os.environ,
                cwd='doc',
            )
            if res:
                raise SystemExit(
                    'error running runrst: %s'
                    % '\n'.join([sysstr(out), sysstr(err)])
                )

            normalizecrlf('doc/%s' % root)

        def genhtml(root):
            logging.info('generating doc/%s.html', root)
            res, out, err = runcmd(
                [
                    sys.executable,
                    'runrst',
                    'html',
                    '--halt',
                    'warning',
                    '--link-stylesheet',
                    '--stylesheet-path',
                    'style.css',
                    '%s.txt' % root,
                    '%s.html' % root,
                ],
                os.environ,
                cwd='doc',
            )
            if res:
                raise SystemExit(
                    'error running runrst: %s'
                    % '\n'.join([sysstr(out), sysstr(err)])
                )

            normalizecrlf('doc/%s.html' % root)

        # This logic is duplicated in doc/Makefile.
        sources = {
            f
            for f in os.listdir('mercurial/helptext')
            if re.search(r'[0-9]\.txt$', f)
        }

        # common.txt is a one-off.
        gentxt('common')

        for source in sorted(sources):
            assert source[-4:] == '.txt'
            root = source[:-4]

            gentxt(root)
            gengendoc(root)

            if self.man:
                genman(root)
            if self.html:
                genhtml(root)


class hginstall(install):
    user_options = install.user_options + [
        (
            'old-and-unmanageable',
            None,
            'noop, present for eggless setuptools compat',
        ),
        (
            'single-version-externally-managed',
            None,
            'noop, present for eggless setuptools compat',
        ),
    ]

    sub_commands = install.sub_commands + [
        ('install_completion', lambda self: True)
    ]

    # Also helps setuptools not be sad while we refuse to create eggs.
    single_version_externally_managed = True

    def get_sub_commands(self):
        # Screen out egg related commands to prevent egg generation.  But allow
        # mercurial.egg-info generation, since that is part of modern
        # packaging.
        excl = {'bdist_egg'}
        return filter(lambda x: x not in excl, install.get_sub_commands(self))


class hginstalllib(install_lib):
    """
    This is a specialization of install_lib that replaces the copy_file used
    there so that it supports setting the mode of files after copying them,
    instead of just preserving the mode that the files originally had.  If your
    system has a umask of something like 027, preserving the permissions when
    copying will lead to a broken install.

    Note that just passing keep_permissions=False to copy_file would be
    insufficient, as it might still be applying a umask.
    """

    def run(self):
        realcopyfile = file_util.copy_file

        def copyfileandsetmode(*args, **kwargs):
            src, dst = args[0], args[1]
            dst, copied = realcopyfile(*args, **kwargs)
            if copied:
                st = os.stat(src)
                # Persist executable bit (apply it to group and other if user
                # has it)
                if st[stat.ST_MODE] & stat.S_IXUSR:
                    setmode = int('0755', 8)
                else:
                    setmode = int('0644', 8)
                m = stat.S_IMODE(st[stat.ST_MODE])
                m = (m & ~int('0777', 8)) | setmode
                os.chmod(dst, m)

        file_util.copy_file = copyfileandsetmode
        try:
            install_lib.run(self)
        finally:
            file_util.copy_file = realcopyfile


class hginstallcompletion(Command):
    description = 'Install shell completion'

    def initialize_options(self):
        self.install_dir = None
        self.outputs = []

    def finalize_options(self):
        self.set_undefined_options(
            'install_data', ('install_dir', 'install_dir')
        )

    def get_outputs(self):
        return self.outputs

    def run(self):
        msc = 'mercurial/shell_completion'
        for src, dir_path, dest in (
            (
                'bash',
                ('share', 'bash-completion', 'completions'),
                'hg',
            ),
            ('zsh', ('share', 'zsh', 'site-functions'), '_hg'),
        ):
            dir = os.path.join(self.install_dir, *dir_path)
            self.mkpath(dir)

            dest = os.path.join(dir, dest)
            self.outputs.append(dest)
            self.copy_file(os.path.join(msc, src), dest)


cmdclass = {
    'build': hgbuild,
    'build_doc': hgbuilddoc,
    'build_mo': hgbuildmo,
    'build_ext': hgbuildext,
    'build_py': hgbuildpy,
    'build_scripts': hgbuildscripts,
    'build_hgextindex': buildhgextindex,
    'install': hginstall,
    'install_completion': hginstallcompletion,
    'install_lib': hginstalllib,
    'build_hgexe': buildhgexe,
}

packages = [
    'mercurial',
    'mercurial.admin',
    'mercurial.cext',
    'mercurial.cffi',
    'mercurial.cmd_impls',
    'mercurial.configuration',
    'mercurial.branching',
    'mercurial.defaultrc',
    'mercurial.dirstateutils',
    'mercurial.exchanges',
    'mercurial.helptext',
    'mercurial.helptext.internals',
    'mercurial.hgweb',
    'mercurial.interfaces',
    'mercurial.main_script',
    'mercurial.merge_utils',
    'mercurial.narrow',
    'mercurial.pure',
    'mercurial.stabletailgraph',
    'mercurial.store_utils',
    'mercurial.shell_completion',
    'mercurial.templates',
    'mercurial.thirdparty',
    'mercurial.thirdparty.attr',
    'mercurial.thirdparty.tomli',
    'mercurial.upgrade_utils',
    'mercurial.utils',
    'mercurial.repo',
    'mercurial.revlogutils',
    'mercurial.testing',
    'hgext',
    'hgext.convert',
    'hgext.fsmonitor',
    'hgext.fastannotate',
    'hgext.fsmonitor.pywatchman',
    'hgext.git',
    'hgext.highlight',
    'hgext.hooklib',
    'hgext.largefiles',
    'hgext.lfs',
    'hgext.narrow',
    'hgext.remotefilelog',
    'hgext.zeroconf',
    'hgext3rd',
    'hgdemandimport',
]

for name in os.listdir(os.path.join('mercurial', 'templates')):
    if name != '__pycache__' and os.path.isdir(
        os.path.join('mercurial', 'templates', name)
    ):
        packages.append('mercurial.templates.%s' % name)

if 'HG_PY2EXE_EXTRA_INSTALL_PACKAGES' in os.environ:
    # py2exe can't cope with namespace packages very well, so we have to
    # install any hgext3rd.* extensions that we want in the final py2exe
    # image here. This is gross, but you gotta do what you gotta do.
    packages.extend(os.environ['HG_PY2EXE_EXTRA_INSTALL_PACKAGES'].split(' '))

common_depends = [
    'mercurial/bitmanipulation.h',
    'mercurial/compat.h',
    'mercurial/cext/util.h',
]
common_include_dirs = ['mercurial']

common_cflags = []

# MSVC 2008 still needs declarations at the top of the scope, but Python 3.9
# makes declarations not at the top of a scope in the headers.
if os.name != 'nt' and sys.version_info[1] < 9:
    common_cflags = ['-Werror=declaration-after-statement']

osutil_cflags = []
osutil_ldflags = []

# platform specific macros
for plat, func in [('bsd', 'setproctitle')]:
    if re.search(plat, sys.platform) and hasfunction(new_compiler(), func):
        osutil_cflags.append('-DHAVE_%s' % func.upper())

for plat, macro, code in [
    (
        'bsd|darwin',
        'BSD_STATFS',
        '''
     #include <sys/param.h>
     #include <sys/mount.h>
     int main() { struct statfs s; return sizeof(s.f_fstypename); }
     ''',
    ),
    (
        'linux',
        'LINUX_STATFS',
        '''
     #include <linux/magic.h>
     #include <sys/vfs.h>
     int main() { struct statfs s; return sizeof(s.f_type); }
     ''',
    ),
    (
        'gnu0',
        'GNU_STATFS',
        '''
     #include <hurd/hurd_types.h>
     #include <sys/vfs.h>
     int main() { struct statfs s; return sizeof(s.f_type); }
     ''',
    ),
]:
    if re.search(plat, sys.platform) and cancompile(new_compiler(), code):
        osutil_cflags.append('-DHAVE_%s' % macro)

if sys.platform == 'darwin':
    osutil_ldflags += ['-framework', 'ApplicationServices']

if sys.platform == 'sunos5':
    osutil_ldflags += ['-lsocket']

xdiff_srcs = [
    'mercurial/thirdparty/xdiff/xdiffi.c',
    'mercurial/thirdparty/xdiff/xprepare.c',
    'mercurial/thirdparty/xdiff/xutils.c',
]

xdiff_headers = [
    'mercurial/thirdparty/xdiff/xdiff.h',
    'mercurial/thirdparty/xdiff/xdiffi.h',
    'mercurial/thirdparty/xdiff/xinclude.h',
    'mercurial/thirdparty/xdiff/xmacros.h',
    'mercurial/thirdparty/xdiff/xprepare.h',
    'mercurial/thirdparty/xdiff/xtypes.h',
    'mercurial/thirdparty/xdiff/xutils.h',
]


extmodules = [
    Extension(
        'mercurial.cext.base85',
        ['mercurial/cext/base85.c'],
        include_dirs=common_include_dirs,
        extra_compile_args=common_cflags,
        depends=common_depends,
    ),
    Extension(
        'mercurial.cext.bdiff',
        ['mercurial/bdiff.c', 'mercurial/cext/bdiff.c'] + xdiff_srcs,
        include_dirs=common_include_dirs,
        extra_compile_args=common_cflags,
        depends=common_depends + ['mercurial/bdiff.h'] + xdiff_headers,
    ),
    Extension(
        'mercurial.cext.mpatch',
        ['mercurial/mpatch.c', 'mercurial/cext/mpatch.c'],
        include_dirs=common_include_dirs,
        extra_compile_args=common_cflags,
        depends=common_depends,
    ),
    Extension(
        'mercurial.cext.parsers',
        [
            'mercurial/cext/charencode.c',
            'mercurial/cext/dirs.c',
            'mercurial/cext/manifest.c',
            'mercurial/cext/parsers.c',
            'mercurial/cext/pathencode.c',
            'mercurial/cext/revlog.c',
        ],
        include_dirs=common_include_dirs,
        extra_compile_args=common_cflags,
        depends=common_depends
        + [
            'mercurial/cext/charencode.h',
            'mercurial/cext/revlog.h',
        ],
    ),
    Extension(
        'mercurial.cext.osutil',
        ['mercurial/cext/osutil.c'],
        include_dirs=common_include_dirs,
        extra_compile_args=common_cflags + osutil_cflags,
        extra_link_args=osutil_ldflags,
        depends=common_depends,
    ),
    Extension(
        'mercurial.thirdparty.sha1dc',
        [
            'mercurial/thirdparty/sha1dc/cext.c',
            'mercurial/thirdparty/sha1dc/lib/sha1.c',
            'mercurial/thirdparty/sha1dc/lib/ubc_check.c',
        ],
        extra_compile_args=common_cflags,
    ),
    Extension(
        'hgext.fsmonitor.pywatchman.bser',
        ['hgext/fsmonitor/pywatchman/bser.c'],
        extra_compile_args=common_cflags,
    ),
]

# The Rust extension module, built by setuptools-rust.
#
# `hgdist` parses `--rust` and `--rust-ready` only after `setup()` got the
# extensions, so peek at them here: the other builds then do not need
# setuptools-rust. `hgbuildext` takes the module out if it is not to be built.
RUST_EXT_MODULE = 'mercurial.pyo3_rustext'
with_rust = read_flag('rust', keep=True) or read_flag('rust-ready', keep=True)
if os.name != 'nt' and with_rust:
    from setuptools_rust import RustExtension

    # setuptools-rust runs Cargo with this environment
    rust_ext_env = os.environ.copy()
    # PyO3 uses this environment variable as a re-compile trigger
    # It only concerns itself with compile-time info to get information
    # about the Python it's building against (like compilation flags, etc..
    # None of this information can change in a virtualenv, so use the base
    # interpreter path, otherwise we re-build PyO3 every single time, which
    # can add tens of seconds to the build time for no reason.
    rust_ext_env['PYO3_PYTHON'] = os.path.realpath(sys._base_executable)

    rust_extensions.append(
        RustExtension(
            RUST_EXT_MODULE,
            path='rust/hg-pyo3/Cargo.toml',
            features=os.environ.get('HG_RUST_FEATURES', '').split(),
            # setuptools-rust would make in-place builds (like editable
            # installs) debug ones, too slow for the test suite
            debug=False,
            env=rust_ext_env,
        )
    )

sys.path.insert(0, 'contrib/python-zstandard')
import setup_zstd

# Configuring the zstd extension looks up the C compiler, which fails when
# there is none (MSVC on Windows). A --pure build does not need it, but
# setup() parses --pure too late for this, so look for it in the arguments.
if '--pure' not in sys.argv:
    zstd = setup_zstd.get_c_extension(
        name='mercurial.zstd', root=os.path.abspath(os.path.dirname(__file__))
    )
    zstd.extra_compile_args += common_cflags
    # The bundled zstd library is not among the extension's sources: it is
    # compiled through `#include <zstd.c>` in `c-ext/python-zstandard.h`.
    # Declare it so that updating it rebuilds the extension.
    zstd_library_dir = os.path.join('contrib', 'python-zstandard', 'zstd')
    zstd_library_files = sorted(
        os.path.join(zstd_library_dir, name)
        for name in os.listdir(zstd_library_dir)
        if name.endswith(('.c', '.h'))
    )
    zstd.depends += zstd_library_files
    extmodules.append(zstd)

try:
    from distutils import cygwinccompiler

    # the -mno-cygwin option has been deprecated for years
    mingw32compilerclass = cygwinccompiler.Mingw32CCompiler

    class HackedMingw32CCompiler(cygwinccompiler.Mingw32CCompiler):
        def __init__(self, *args, **kwargs):
            mingw32compilerclass.__init__(self, *args, **kwargs)
            for i in 'compiler compiler_so linker_exe linker_so'.split():
                try:
                    getattr(self, i).remove('-mno-cygwin')
                except ValueError:
                    pass

    cygwinccompiler.Mingw32CCompiler = HackedMingw32CCompiler
except ImportError:
    # the cygwinccompiler package is not available on some Python
    # distributions like the ones from the optware project for Synology
    # DiskStation boxes
    class HackedMingw32CCompiler:
        pass


packagedata = {
    'mercurial': [
        'configitems.toml',
        'locale/*/LC_MESSAGES/hg.mo',
        'dummycert.pem',
    ],
    'mercurial.defaultrc': [
        '*.rc',
    ],
    'mercurial.helptext': [
        '*.txt',
    ],
    'mercurial.helptext.internals': [
        '*.txt',
    ],
    'mercurial.shell_completion': [
        'bash',
        'zsh',
        'tcsh',
    ],
    'mercurial.thirdparty.attr': [
        '*.pyi',
        'py.typed',
    ],
    'mercurial.cext': [
        '*.pyi',
        'py.typed',
    ],
}


def ordinarypath(p):
    return p and p[0] != '.' and p[-1] != '~'


for root in ('templates',):
    for curdir, dirs, files in os.walk(os.path.join('mercurial', root)):
        packagename = curdir.replace(os.sep, '.')
        packagedata[packagename] = list(filter(ordinarypath, files))

extra = {}

py2exepackages = [
    'hgdemandimport',
    'hgext3rd',
    'hgext',
    'email',
    # implicitly imported per module policy
    # (cffi wouldn't be used as a frozen exe)
    'mercurial.cext',
    #'mercurial.cffi',
    'mercurial.pure',
]

py2exe_includes = []

py2exeexcludes = []
py2exedllexcludes = ['crypt32.dll']

if py2exeloaded:
    extra['console'] = [
        {
            'script': 'hg',
            'copyright': 'Copyright (C) 2005-2026 Olivia Mackall and others',
            'product_version': version,
        }
    ]
    # Sub command of 'build' because 'py2exe' does not handle sub_commands.
    # Need to override hgbuild because it has a private copy of
    # build.sub_commands.
    hgbuild.sub_commands.insert(0, ('build_hgextindex', None))
    # put dlls in sub directory so that they won't pollute PATH
    extra['zipfile'] = 'lib/library.zip'

    # We allow some configuration to be supplemented via environment
    # variables. This is better than setup.cfg files because it allows
    # supplementing configs instead of replacing them.
    extrapackages = os.environ.get('HG_PY2EXE_EXTRA_PACKAGES')
    if extrapackages:
        py2exepackages.extend(extrapackages.split(' '))

    extra_includes = os.environ.get('HG_PY2EXE_EXTRA_INCLUDES')
    if extra_includes:
        py2exe_includes.extend(extra_includes.split(' '))

    excludes = os.environ.get('HG_PY2EXE_EXTRA_EXCLUDES')
    if excludes:
        py2exeexcludes.extend(excludes.split(' '))

    dllexcludes = os.environ.get('HG_PY2EXE_EXTRA_DLL_EXCLUDES')
    if dllexcludes:
        py2exedllexcludes.extend(dllexcludes.split(' '))

if os.environ.get('PYOXIDIZER'):
    hgbuild.sub_commands.insert(0, ('build_hgextindex', None))

setup(
    long_description=(
        'Mercurial is a distributed SCM tool written in Python.'
        ' It is used by a number of large projects that require'
        ' fast, reliable distributed revision control, such as '
        'Mozilla.'
    ),
    long_description_content_type='text/x-rst',
    scripts=scripts,
    entry_points=entry_points,
    rust_extensions=rust_extensions,
    packages=packages,
    ext_modules=extmodules,
    package_data=packagedata,
    cmdclass=cmdclass,
    distclass=hgdist,
    options={
        'py2exe': {
            'bundle_files': 3,
            'dll_excludes': py2exedllexcludes,
            'includes': py2exe_includes,
            'excludes': py2exeexcludes,
            'packages': py2exepackages,
        },
        'bdist_mpkg': {
            'zipdist': False,
            'license': 'COPYING',
            'readme': 'contrib/packaging/macosx/Readme.html',
            'welcome': 'contrib/packaging/macosx/Welcome.html',
        },
    },
    **extra,
)
