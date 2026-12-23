/*
 osutil.c - native operating system services

 Copyright 2007 Olivia Mackall and others

 This software may be used and distributed according to the terms of
 the GNU General Public License, incorporated herein by reference.
*/

#define _ATFILE_SOURCE
#define PY_SSIZE_T_CLEAN
#include <Python.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <io.h>
#include <windows.h>
#else
#include <dirent.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#ifdef HAVE_LINUX_STATFS
#include <linux/magic.h>
#include <sys/vfs.h>
#endif
#ifdef HAVE_BSD_STATFS
#include <sys/mount.h>
#include <sys/param.h>
#endif
#ifdef HAVE_GNU_STATFS
#include <hurd/hurd_types.h>
#include <sys/vfs.h>
#endif
#endif

#ifndef _WIN32
#include <sys/mman.h>
#include <pthread.h>
#endif

#ifdef __linux__
#include <sys/prctl.h>
#include <sys/syscall.h>
#endif

#ifdef __APPLE__
#include <crt_externs.h>
#include <sys/attr.h>
#include <sys/vnode.h>
#endif

#include "util.h"

/* some platforms lack the PATH_MAX definition (eg. GNU/Hurd) */
#ifndef PATH_MAX
#define PATH_MAX 4096
#endif

#ifdef _WIN32
/*
stat struct compatible with hg expectations
Mercurial only uses st_mode, st_size and st_mtime
the rest is kept to minimize changes between implementations
*/
struct hg_stat {
	int st_dev;
	int st_mode;
	int st_nlink;
	__int64 st_size;
	int st_mtime;
	int st_ctime;
};
struct listdir_stat {
	PyObject_HEAD
	struct hg_stat st;
};
#else
struct listdir_stat {
	PyObject_HEAD
	struct stat st;
};
#endif

#define listdir_slot(name) \
	static PyObject *listdir_stat_##name(PyObject *self, void *x) \
	{ \
		return PyLong_FromLong(((struct listdir_stat *)self)->st.name); \
	}

listdir_slot(st_dev)
listdir_slot(st_mode)
listdir_slot(st_nlink)
#ifdef _WIN32
static PyObject *listdir_stat_st_size(PyObject *self, void *x)
{
	return PyLong_FromLongLong(
		(PY_LONG_LONG)((struct listdir_stat *)self)->st.st_size);
}
#else
listdir_slot(st_size)
#endif
listdir_slot(st_mtime)
listdir_slot(st_ctime)

static struct PyGetSetDef listdir_stat_getsets[] = {
	{"st_dev", listdir_stat_st_dev, 0, 0, 0},
	{"st_mode", listdir_stat_st_mode, 0, 0, 0},
	{"st_nlink", listdir_stat_st_nlink, 0, 0, 0},
	{"st_size", listdir_stat_st_size, 0, 0, 0},
	{"st_mtime", listdir_stat_st_mtime, 0, 0, 0},
	{"st_ctime", listdir_stat_st_ctime, 0, 0, 0},
	{0, 0, 0, 0, 0}
};

static PyObject *listdir_stat_new(PyTypeObject *t, PyObject *a, PyObject *k)
{
	return t->tp_alloc(t, 0);
}

static void listdir_stat_dealloc(PyObject *o)
{
	Py_TYPE(o)->tp_free(o);
}

static PyObject *listdir_stat_getitem(PyObject *self, PyObject *key)
{
	long index = PyLong_AsLong(key);
	if (index == -1 && PyErr_Occurred()) {
		return NULL;
	}
	if (index != 8) {
		PyErr_Format(PyExc_IndexError, "osutil.stat objects only "
		                               "support stat.ST_MTIME in "
		                               "__getitem__");
		return NULL;
	}
	return listdir_stat_st_mtime(self, NULL);
}

static PyMappingMethods listdir_stat_type_mapping_methods = {
	(lenfunc)NULL,             /* mp_length */
	(binaryfunc)listdir_stat_getitem,       /* mp_subscript */
	(objobjargproc)NULL,    /* mp_ass_subscript */
};

static PyTypeObject listdir_stat_type = {
	PyVarObject_HEAD_INIT(NULL, 0) /* header */
	"osutil.stat",             /*tp_name*/
	sizeof(struct listdir_stat), /*tp_basicsize*/
	0,                         /*tp_itemsize*/
	(destructor)listdir_stat_dealloc, /*tp_dealloc*/
	0,                         /*tp_print*/
	0,                         /*tp_getattr*/
	0,                         /*tp_setattr*/
	0,                         /*tp_compare*/
	0,                         /*tp_repr*/
	0,                         /*tp_as_number*/
	0,                         /*tp_as_sequence*/
	&listdir_stat_type_mapping_methods, /*tp_as_mapping*/
	0,                         /*tp_hash */
	0,                         /*tp_call*/
	0,                         /*tp_str*/
	0,                         /*tp_getattro*/
	0,                         /*tp_setattro*/
	0,                         /*tp_as_buffer*/
	Py_TPFLAGS_DEFAULT | Py_TPFLAGS_BASETYPE, /*tp_flags*/
	"stat objects",            /* tp_doc */
	0,                         /* tp_traverse */
	0,                         /* tp_clear */
	0,                         /* tp_richcompare */
	0,                         /* tp_weaklistoffset */
	0,                         /* tp_iter */
	0,                         /* tp_iternext */
	0,                         /* tp_methods */
	0,                         /* tp_members */
	listdir_stat_getsets,      /* tp_getset */
	0,                         /* tp_base */
	0,                         /* tp_dict */
	0,                         /* tp_descr_get */
	0,                         /* tp_descr_set */
	0,                         /* tp_dictoffset */
	0,                         /* tp_init */
	0,                         /* tp_alloc */
	listdir_stat_new,          /* tp_new */
};

#ifdef _WIN32

static int to_python_time(const FILETIME *tm)
{
	/* number of seconds between epoch and January 1 1601 */
	const __int64 a0 = (__int64)134774L * (__int64)24L * (__int64)3600L;
	/* conversion factor from 100ns to 1s */
	const __int64 a1 = 10000000;
	/* explicit (int) cast to suspend compiler warnings */
	return (int)((((__int64)tm->dwHighDateTime << 32)
			+ tm->dwLowDateTime) / a1 - a0);
}

static PyObject *make_item(const WIN32_FIND_DATAA *fd, int wantstat)
{
	PyObject *py_st;
	struct hg_stat *stp;

	int kind = (fd->dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)
		? _S_IFDIR : _S_IFREG;

	if (!wantstat)
		return Py_BuildValue("yi", fd->cFileName, kind);

	py_st = PyObject_CallObject((PyObject *)&listdir_stat_type, NULL);
	if (!py_st)
		return NULL;

	stp = &((struct listdir_stat *)py_st)->st;
	/*
	use kind as st_mode
	rwx bits on Win32 are meaningless
	and Hg does not use them anyway
	*/
	stp->st_mode  = kind;
	stp->st_mtime = to_python_time(&fd->ftLastWriteTime);
	stp->st_ctime = to_python_time(&fd->ftCreationTime);
	if (kind == _S_IFREG)
		stp->st_size = ((__int64)fd->nFileSizeHigh << 32)
				+ fd->nFileSizeLow;
	return Py_BuildValue("yiN", fd->cFileName,
		kind, py_st);
}

static PyObject *_listdir(char *path, Py_ssize_t plen, int wantstat, char *skip)
{
	PyObject *rval = NULL; /* initialize - return value */
	PyObject *list;
	HANDLE fh;
	WIN32_FIND_DATAA fd;
	char *pattern;

	/* build the path + \* pattern string */
	pattern = PyMem_Malloc(plen + 3); /* path + \* + \0 */
	if (!pattern) {
		PyErr_NoMemory();
		goto error_nomem;
	}
	memcpy(pattern, path, plen);

	if (plen > 0) {
		char c = path[plen-1];
		if (c != ':' && c != '/' && c != '\\')
			pattern[plen++] = '\\';
	}
	pattern[plen++] = '*';
	pattern[plen] = '\0';

	fh = FindFirstFileA(pattern, &fd);
	if (fh == INVALID_HANDLE_VALUE) {
		PyErr_SetFromWindowsErrWithFilename(GetLastError(), path);
		goto error_file;
	}

	list = PyList_New(0);
	if (!list)
		goto error_list;

	do {
		PyObject *item;

		if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
			if (!strcmp(fd.cFileName, ".")
			|| !strcmp(fd.cFileName, ".."))
				continue;

			if (skip && !strcmp(fd.cFileName, skip)) {
				rval = PyList_New(0);
				goto error;
			}
		}

		item = make_item(&fd, wantstat);
		if (!item)
			goto error;

		if (PyList_Append(list, item)) {
			Py_XDECREF(item);
			goto error;
		}

		Py_XDECREF(item);
	} while (FindNextFileA(fh, &fd));

	if (GetLastError() != ERROR_NO_MORE_FILES) {
		PyErr_SetFromWindowsErrWithFilename(GetLastError(), path);
		goto error;
	}

	rval = list;
	Py_XINCREF(rval);
error:
	Py_XDECREF(list);
error_list:
	FindClose(fh);
error_file:
	PyMem_Free(pattern);
error_nomem:
	return rval;
}

#else

int entkind(struct dirent *ent)
{
#ifdef DT_REG
	switch (ent->d_type) {
	case DT_REG: return S_IFREG;
	case DT_DIR: return S_IFDIR;
	case DT_LNK: return S_IFLNK;
	case DT_BLK: return S_IFBLK;
	case DT_CHR: return S_IFCHR;
	case DT_FIFO: return S_IFIFO;
	case DT_SOCK: return S_IFSOCK;
	}
#endif
	return -1;
}

static PyObject *makestat(const struct stat *st)
{
	PyObject *stat;

	stat = PyObject_CallObject((PyObject *)&listdir_stat_type, NULL);
	if (stat)
		memcpy(&((struct listdir_stat *)stat)->st, st, sizeof(*st));
	return stat;
}

static PyObject *_listdir_stat(char *path, int pathlen, int keepstat,
			       char *skip)
{
	PyObject *list, *elem, *ret = NULL;
	char fullpath[PATH_MAX + 10];
	int kind, err;
	struct stat st;
	struct dirent *ent;
	DIR *dir;
#ifdef AT_SYMLINK_NOFOLLOW
	int dfd = -1;
#endif

	if (pathlen >= PATH_MAX) {
		errno = ENAMETOOLONG;
		PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
		goto error_value;
	}
	strncpy(fullpath, path, PATH_MAX);
	fullpath[pathlen] = '/';

#ifdef AT_SYMLINK_NOFOLLOW
	dfd = open(path, O_RDONLY);
	if (dfd == -1) {
		PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
		goto error_value;
	}
	dir = fdopendir(dfd);
#else
	dir = opendir(path);
#endif
	if (!dir) {
		PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
		goto error_dir;
	}

	list = PyList_New(0);
	if (!list)
		goto error_list;

	while ((ent = readdir(dir))) {
		if (!strcmp(ent->d_name, ".") || !strcmp(ent->d_name, ".."))
			continue;

		kind = entkind(ent);
		if (kind == -1 || keepstat) {
#ifdef AT_SYMLINK_NOFOLLOW
			err = fstatat(dfd, ent->d_name, &st,
				      AT_SYMLINK_NOFOLLOW);
#else
			strncpy(fullpath + pathlen + 1, ent->d_name,
				PATH_MAX - pathlen);
			fullpath[PATH_MAX] = '\0';
			err = lstat(fullpath, &st);
#endif
			if (err == -1) {
				/* race with file deletion? */
				if (errno == ENOENT)
					continue;
				strncpy(fullpath + pathlen + 1, ent->d_name,
					PATH_MAX - pathlen);
				fullpath[PATH_MAX] = 0;
				PyErr_SetFromErrnoWithFilename(PyExc_OSError,
							       fullpath);
				goto error;
			}
			kind = st.st_mode & S_IFMT;
		}

		/* quit early? */
		if (skip && kind == S_IFDIR && !strcmp(ent->d_name, skip)) {
			ret = PyList_New(0);
			goto error;
		}

		if (keepstat) {
			PyObject *stat = makestat(&st);
			if (!stat)
				goto error;
			elem = Py_BuildValue("yiN", ent->d_name,
					     kind, stat);
		} else
			elem = Py_BuildValue("yi", ent->d_name,
					     kind);
		if (!elem)
			goto error;

		PyList_Append(list, elem);
		Py_DECREF(elem);
	}

	ret = list;
	Py_INCREF(ret);

error:
	Py_DECREF(list);
error_list:
	closedir(dir);
	/* closedir also closes its dirfd */
	goto error_value;
error_dir:
#ifdef AT_SYMLINK_NOFOLLOW
	close(dfd);
#endif
error_value:
	return ret;
}

#ifdef __APPLE__

typedef struct {
	u_int32_t length;
	attrreference_t name;
	fsobj_type_t obj_type;
	struct timespec mtime;
#if __LITTLE_ENDIAN__
	mode_t access_mask;
	uint16_t padding;
#else
	uint16_t padding;
	mode_t access_mask;
#endif
	off_t size;
} __attribute__((packed)) attrbuf_entry;

int attrkind(attrbuf_entry *entry)
{
	switch (entry->obj_type) {
	case VREG: return S_IFREG;
	case VDIR: return S_IFDIR;
	case VLNK: return S_IFLNK;
	case VBLK: return S_IFBLK;
	case VCHR: return S_IFCHR;
	case VFIFO: return S_IFIFO;
	case VSOCK: return S_IFSOCK;
	}
	return -1;
}

/* get these many entries at a time */
#define LISTDIR_BATCH_SIZE 50

static PyObject *_listdir_batch(char *path, int pathlen, int keepstat,
				char *skip, bool *fallback)
{
	PyObject *list, *elem, *ret = NULL;
	int kind, err;
	unsigned long index;
	unsigned int count, old_state, new_state;
	bool state_seen = false;
	attrbuf_entry *entry;
	/* from the getattrlist(2) man page: a path can be no longer than
	   (NAME_MAX * 3 + 1) bytes. Also, "The getattrlist() function will
	   silently truncate attribute data if attrBufSize is too small." So
	   pass in a buffer big enough for the worst case. */
	char attrbuf[LISTDIR_BATCH_SIZE * (sizeof(attrbuf_entry) + NAME_MAX * 3 + 1)];
	unsigned int basep_unused;

	struct stat st;
	int dfd = -1;

	/* these must match the attrbuf_entry struct, otherwise you'll end up
	   with garbage */
	struct attrlist requested_attr = {0};
	requested_attr.bitmapcount = ATTR_BIT_MAP_COUNT;
	requested_attr.commonattr = (ATTR_CMN_NAME | ATTR_CMN_OBJTYPE |
				     ATTR_CMN_MODTIME | ATTR_CMN_ACCESSMASK);
	requested_attr.fileattr = ATTR_FILE_DATALENGTH;

	*fallback = false;

	if (pathlen >= PATH_MAX) {
		errno = ENAMETOOLONG;
		PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
		goto error_value;
	}

	dfd = open(path, O_RDONLY);
	if (dfd == -1) {
		PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
		goto error_value;
	}

	list = PyList_New(0);
	if (!list)
		goto error_dir;

	do {
		count = LISTDIR_BATCH_SIZE;
		err = getdirentriesattr(dfd, &requested_attr, &attrbuf,
					sizeof(attrbuf), &count, &basep_unused,
					&new_state, 0);
		if (err < 0) {
			if (errno == ENOTSUP) {
				/* We're on a filesystem that doesn't support
				   getdirentriesattr. Fall back to the
				   stat-based implementation. */
				*fallback = true;
			} else
				PyErr_SetFromErrnoWithFilename(PyExc_OSError, path);
			goto error;
		}

		if (!state_seen) {
			old_state = new_state;
			state_seen = true;
		} else if (old_state != new_state) {
			/* There's an edge case with getdirentriesattr. Consider
			   the following initial list of files:

			   a
			   b
			   <--
			   c
			   d

			   If the iteration is paused at the arrow, and b is
			   deleted before it is resumed, getdirentriesattr will
			   not return d at all!  Ordinarily we're expected to
			   restart the iteration from the beginning. To avoid
			   getting stuck in a retry loop here, fall back to
			   stat. */
			*fallback = true;
			goto error;
		}

		entry = (attrbuf_entry *)attrbuf;

		for (index = 0; index < count; index++) {
			char *filename = ((char *)&entry->name) +
				entry->name.attr_dataoffset;

			if (!strcmp(filename, ".") || !strcmp(filename, ".."))
				continue;

			kind = attrkind(entry);
			if (kind == -1) {
				PyErr_Format(PyExc_OSError,
					     "unknown object type %u for file "
					     "%s%s!",
					     entry->obj_type, path, filename);
				goto error;
			}

			/* quit early? */
			if (skip && kind == S_IFDIR && !strcmp(filename, skip)) {
				ret = PyList_New(0);
				goto error;
			}

			if (keepstat) {
				PyObject *stat = NULL;
				/* from the getattrlist(2) man page: "Only the
				   permission bits ... are valid". */
				st.st_mode = (entry->access_mask & ~S_IFMT) | kind;
				st.st_mtime = entry->mtime.tv_sec;
				st.st_size = entry->size;
				stat = makestat(&st);
				if (!stat)
					goto error;
				elem = Py_BuildValue("yiN",
						     filename, kind, stat);
			} else
				elem = Py_BuildValue("yi",
						     filename, kind);
			if (!elem)
				goto error;

			PyList_Append(list, elem);
			Py_DECREF(elem);

			entry = (attrbuf_entry *)((char *)entry + entry->length);
		}
	} while (err == 0);

	ret = list;
	Py_INCREF(ret);

error:
	Py_DECREF(list);
error_dir:
	close(dfd);
error_value:
	return ret;
}

#endif /* __APPLE__ */

static PyObject *_listdir(char *path, int pathlen, int keepstat, char *skip)
{
#ifdef __APPLE__
	PyObject *ret;
	bool fallback = false;

	ret = _listdir_batch(path, pathlen, keepstat, skip, &fallback);
	if (ret != NULL || !fallback)
		return ret;
#endif
	return _listdir_stat(path, pathlen, keepstat, skip);
}

static PyObject *statfiles(PyObject *self, PyObject *args)
{
	PyObject *names, *stats;
	Py_ssize_t i, count;

	if (!PyArg_ParseTuple(args, "O:statfiles", &names))
		return NULL;

	count = PySequence_Length(names);
	if (count == -1) {
		PyErr_SetString(PyExc_TypeError, "not a sequence");
		return NULL;
	}

	stats = PyList_New(count);
	if (stats == NULL)
		return NULL;

	for (i = 0; i < count; i++) {
		PyObject *stat, *pypath;
		struct stat st;
		int ret, kind;
		char *path;

		/* With a large file count or on a slow filesystem,
		   don't block signals for long (issue4878). */
		if ((i % 1000) == 999 && PyErr_CheckSignals() == -1)
			goto bail;

		pypath = PySequence_GetItem(names, i);
		if (!pypath)
			goto bail;
		path = PyBytes_AsString(pypath);
		if (path == NULL) {
			Py_DECREF(pypath);
			PyErr_SetString(PyExc_TypeError, "not a string");
			goto bail;
		}
		ret = lstat(path, &st);
		Py_DECREF(pypath);
		kind = st.st_mode & S_IFMT;
		if (ret != -1 && (kind == S_IFREG || kind == S_IFLNK)) {
			stat = makestat(&st);
			if (stat == NULL)
				goto bail;
			PyList_SET_ITEM(stats, i, stat);
		} else {
			Py_INCREF(Py_None);
			PyList_SET_ITEM(stats, i, Py_None);
		}
	}

	return stats;

bail:
	Py_DECREF(stats);
	return NULL;
}

/* allow disabling setprocname via compiler flags */
#ifndef SETPROCNAME_USE_NONE
#if defined(HAVE_SETPROCTITLE)
/* setproctitle is the first choice - available in FreeBSD */
#define SETPROCNAME_USE_SETPROCTITLE
#elif (defined(__linux__) || defined(__APPLE__))
/* rewrite the argv buffer in place - works in Linux and OS X */
#define SETPROCNAME_USE_ARGVREWRITE
#else
#define SETPROCNAME_USE_NONE
#endif
#endif /* ndef SETPROCNAME_USE_NONE */

#if defined(SETPROCNAME_USE_ARGVREWRITE) && defined(PR_SET_MM_MAP)
/* prctl PR_SET_MM_MAP - works on Linux built with CONFIG_CHECKPOINT_RESTORE.
 * Try it if possible, falling back to argv rewrite. */
#define SETPROCNAME_TRY_MM_MAP
#endif

#ifdef SETPROCNAME_USE_ARGVREWRITE

/* Find the start of argv buffer (argv[0]) and its size */
#ifdef __APPLE__
static void getarg0size(char **argstart, size_t *argsize) {
	/* osx: crt_externs keeps a copy of argc, argv */
	int argc = *_NSGetArgc();
	char **argv = *_NSGetArgv();
	char *argvend, *argvstart;
	size_t argvsize = 0;
	int i;
	argvend = argvstart = argv[0];
	for (i = 0; i < argc; ++i) {
		if (argv[i] > argvend || argv[i] < argvstart)
			break; /* not continuous */
		size_t len = strlen(argv[i]);
		argvend = argv[i] + len + 1 /* '\0' */;
	}
	if (argvend > argvstart) /* sanity check */
		argvsize = argvend - argvstart;
	*argstart = argvstart;
	*argsize = argvsize;
}
#else
/* Fields of /proc/self/stat that we use. */
struct self_stat {
	long num_threads;
	unsigned long start_code;
	unsigned long end_code;
	unsigned long start_stack;
	unsigned long start_data;
	unsigned long end_data;
	unsigned long start_brk;
	unsigned long arg_start;
	unsigned long arg_end;
	unsigned long env_start;
	unsigned long env_end;
};

/* Read /proc/self/stat into `st`. Returns true on success. */
static bool read_self_stat(struct self_stat *st)
{
	char buf[4096];
	FILE *fp = fopen("/proc/self/stat", "r");
	if (!fp) {
		return false;
	}
	if (!fgets(buf, sizeof(buf), fp)) {
		fclose(fp);
		return false;
	}
	fclose(fp);
	size_t len = strlen(buf);
	/* `fgets` should have read up to the trailing newline. */
	if (len > 0 && buf[len-1] != '\n') {
		return false;
	}
	/* Skip past the `comm` field (enclosed in parens). */
	char *s = strrchr(buf, ')');
	if (!s) {
		return false;
	}
	s++;
	/* See `man 5 proc`, section "Files and directories", file /proc/[pid]/stat.
	 * These field numbers and their format specifiers come directly from there.
	 * Fields 48 to 51 need Linux >= 3.5 (released in 2012). */
	int n = sscanf(s,
			" %*c"   /*  3. state */
			" %*d"   /*  4. ppid */
			" %*d"   /*  5. pgrp */
			" %*d"   /*  6. session */
			" %*d"   /*  7. tty_nr */
			" %*d"   /*  8. tpgid */
			" %*u"   /*  9. flags */
			" %*lu"  /* 10. minflt */
			" %*lu"  /* 11. cminflt */
			" %*lu"  /* 12. majflt */
			" %*lu"  /* 13. cmajflt */
			" %*lu"  /* 14. utime */
			" %*lu"  /* 15. stime */
			" %*ld"  /* 16. cutime */
			" %*ld"  /* 17. cstime */
			" %*ld"  /* 18. priority */
			" %*ld"  /* 19. nice */
			" %ld"   /* 20. num_threads */
			" %*ld"  /* 21. itrealvalue */
			" %*llu" /* 22. starttime */
			" %*lu"  /* 23. vsize */
			" %*ld"  /* 24. rss */
			" %*lu"  /* 25. rsslim */
			" %lu"   /* 26. startcode */
			" %lu"   /* 27. endcode */
			" %lu"   /* 28. startstack */
			" %*lu"  /* 29. kstkesp */
			" %*lu"  /* 30. kstkeip */
			" %*lu"  /* 31. signal */
			" %*lu"  /* 32. blocked */
			" %*lu"  /* 33. sigignore */
			" %*lu"  /* 34. sigcatch */
			" %*lu"  /* 35. wchan */
			" %*lu"  /* 36. nswap */
			" %*lu"  /* 37. cnswap */
			" %*d"   /* 38. exit_signal */
			" %*d"   /* 39. processor */
			" %*u"   /* 40. rt_priority */
			" %*u"   /* 41. policy */
			" %*llu" /* 42. delayacct_blkio_ticks */
			" %*lu"  /* 43. guest_time */
			" %*ld"  /* 44. cguest_time */
			" %lu"   /* 45. start_data */
			" %lu"   /* 46. end_data */
			" %lu"   /* 47. start_brk */
			" %lu"   /* 48. arg_start */
			" %lu"   /* 49. arg_end */
			" %lu"   /* 50. env_start */
			" %lu",  /* 51. env_end */
			&st->num_threads,
			&st->start_code,
			&st->end_code,
			&st->start_stack,
			&st->start_data,
			&st->end_data,
			&st->start_brk,
			&st->arg_start,
			&st->arg_end,
			&st->env_start,
			&st->env_end);
	/* sscanf was successful if it parsed all fields (11). */
	return n == 11;
}

static void getarg0size(char **argstart, size_t *argsize) {
	struct self_stat st;
	if (read_self_stat(&st)) {
		*argstart = (char *)st.arg_start;
		*argsize = st.arg_end - st.arg_start;
	}
}
#endif /* __APPLE__ */

#endif /* def SETPROCNAME_USE_ARGVREWRITE */

#ifdef SETPROCNAME_TRY_MM_MAP

/* Change the process cmdline to `name` using prctl PR_SET_MM_MAP. The name
 * can contain NULs, which separate args in /proc/PID/cmdline.
 * Unlike rewriting argv, this is not limited by the current cmdline size.
 * Unlike PR_SET_MM_ARG_START/ARG_END, this does not need CAP_SYS_RESOURCE.
 *
 * This is very thread-unsafe since it reads the program break (brk syscall) and
 * passes it in the prctl. Racing with allocations would corrupt the heap.
 * To be safe, it refuses to run if the process has more than one thread.
 *
 * Returns true on success. */
static bool setprocname_mm_map(const char *name, size_t name_len)
{
	static char *namebuf = NULL;
	static size_t namesize = 0;

	unsigned int mapsize = 0;
	if (prctl(PR_SET_MM, PR_SET_MM_MAP_SIZE, &mapsize, 0UL, 0UL) != 0) {
		return false;
	}
	if (mapsize != sizeof(struct prctl_mm_map)) {
		return false;
	}

	struct self_stat st;
	if (!read_self_stat(&st)) {
		return false;
	}
	/* It's too dangerous to proceed if there are multiple threads.
	 * See the function comment above. */
	if (st.num_threads != 1) {
		return false;
	}

	struct prctl_mm_map map;
	memset(&map, 0, sizeof(map));
	map.start_code = st.start_code;
	map.end_code = st.end_code;
	map.start_data = st.start_data;
	map.end_data = st.end_data;
	map.start_brk = st.start_brk;
	map.start_stack = st.start_stack;
	map.env_start = st.env_start;
	map.env_end = st.env_end;

	map.auxv = NULL;
	map.auxv_size = 0;         /* keep the saved auxiliary vector */
	map.exe_fd = (uint32_t)-1; /* keep /proc/self/exe */

	/* The kernel reads the cmdline with FOLL_ANON, so we must copy it to
	 * anonymous memory. We can't use malloc since it doesn't guarantee that
	 * (on musl it sometimes uses the ELF data segment). With file-backed
	 * memory, prctl succeeds but the resulting /proc/self/cmdline is empty. */
	size_t size = name_len + 1;
	char *newbuf = mmap(NULL, size, PROT_READ | PROT_WRITE,
	                    MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	if (newbuf == MAP_FAILED) {
		return false;
	}
	memcpy(newbuf, name, name_len);
	newbuf[name_len] = '\0';
	map.arg_start = (uintptr_t)newbuf;
	map.arg_end = (uintptr_t)(newbuf + size);

	/* Do not allocate between here and the prctl. */
	long curbrk = syscall(SYS_brk, 0UL);
	if (curbrk == -1) {
		munmap(newbuf, size);
		return false;
	}
	map.brk = (unsigned long)curbrk;

	if (prctl(PR_SET_MM, PR_SET_MM_MAP, &map, sizeof(map), 0UL) != 0) {
		munmap(newbuf, size);
		return false;
	}
	if (namebuf) {
		munmap(namebuf, namesize);
	}
	namebuf = newbuf;
	namesize = size;
	return true;
}
#endif /* def SETPROCNAME_TRY_MM_MAP */

#ifndef SETPROCNAME_USE_NONE
static PyObject *setprocname(PyObject *self, PyObject *args)
{
	const char *name = NULL;
	Py_ssize_t name_len = 0;
	if (!PyArg_ParseTuple(args, "y#", &name, &name_len))
		return NULL;

#if defined(SETPROCNAME_USE_SETPROCTITLE)
	{
		/* `name` may contain embedded NUL to separate arguments, but
		   `setproctitle` requires a C-style string, so convert to spaces. */
		char *buf = PyMem_Malloc(name_len + 1);
		if (!buf) {
			return PyErr_NoMemory();
		}
		for (Py_ssize_t i = 0; i < name_len; i++) {
			buf[i] = name[i] == '\0' ? ' ' : name[i];
		}
		buf[name_len] = '\0';
		setproctitle("%s", buf);
		PyMem_Free(buf);
	}
#elif defined(SETPROCNAME_USE_ARGVREWRITE)
	{
		static char *argvstart = NULL;
		static size_t argvsize = 0;
#ifdef SETPROCNAME_TRY_MM_MAP
		if (setprocname_mm_map(name, (size_t)name_len)) {
			/* `argvstart/argvsize` cache will not be used except
			   in a very contrived scenario, but clear them anyway,
			   just in case. */
			argvstart = NULL;
			argvsize = 0;
			Py_RETURN_NONE;
		}
#endif
		if (argvstart == NULL && argvsize == 0) {
			argvsize = 1; /* do not try to obtain arg0 again */
			getarg0size(&argvstart, &argvsize);
		}

		if (argvstart && argvsize > 1) {
			size_t n = (size_t)name_len;
			/* leave room for a final NUL */
			if (n > argvsize - 1) {
				n = argvsize - 1;
			}
			memcpy(argvstart, name, n);
			memset(argvstart + n, 0, argvsize - n);
		}
	}
#endif

	Py_RETURN_NONE;
}
#endif /* ndef SETPROCNAME_USE_NONE */

#if defined(HAVE_BSD_STATFS)
static const char *describefstype(const struct statfs *pbuf)
{
	/* BSD or OSX provides a f_fstypename field */
	return pbuf->f_fstypename;
}
#elif defined(HAVE_LINUX_STATFS)
static const char *describefstype(const struct statfs *pbuf)
{
	/* Begin of Linux filesystems */
#ifdef ADFS_SUPER_MAGIC
	if (pbuf->f_type == ADFS_SUPER_MAGIC)
		return "adfs";
#endif
#ifdef AFFS_SUPER_MAGIC
	if (pbuf->f_type == AFFS_SUPER_MAGIC)
		return "affs";
#endif
#ifdef AUTOFS_SUPER_MAGIC
	if (pbuf->f_type == AUTOFS_SUPER_MAGIC)
		return "autofs";
#endif
#ifdef BDEVFS_MAGIC
	if (pbuf->f_type == BDEVFS_MAGIC)
		return "bdevfs";
#endif
#ifdef BEFS_SUPER_MAGIC
	if (pbuf->f_type == BEFS_SUPER_MAGIC)
		return "befs";
#endif
#ifdef BFS_MAGIC
	if (pbuf->f_type == BFS_MAGIC)
		return "bfs";
#endif
#ifdef BINFMTFS_MAGIC
	if (pbuf->f_type == BINFMTFS_MAGIC)
		return "binfmtfs";
#endif
#ifdef BTRFS_SUPER_MAGIC
	if (pbuf->f_type == BTRFS_SUPER_MAGIC)
		return "btrfs";
#endif
#ifdef CGROUP_SUPER_MAGIC
	if (pbuf->f_type == CGROUP_SUPER_MAGIC)
		return "cgroup";
#endif
#ifdef CIFS_MAGIC_NUMBER
	if (pbuf->f_type == CIFS_MAGIC_NUMBER)
		return "cifs";
#endif
#ifdef CODA_SUPER_MAGIC
	if (pbuf->f_type == CODA_SUPER_MAGIC)
		return "coda";
#endif
#ifdef COH_SUPER_MAGIC
	if (pbuf->f_type == COH_SUPER_MAGIC)
		return "coh";
#endif
#ifdef CRAMFS_MAGIC
	if (pbuf->f_type == CRAMFS_MAGIC)
		return "cramfs";
#endif
#ifdef DEBUGFS_MAGIC
	if (pbuf->f_type == DEBUGFS_MAGIC)
		return "debugfs";
#endif
#ifdef DEVFS_SUPER_MAGIC
	if (pbuf->f_type == DEVFS_SUPER_MAGIC)
		return "devfs";
#endif
#ifdef DEVPTS_SUPER_MAGIC
	if (pbuf->f_type == DEVPTS_SUPER_MAGIC)
		return "devpts";
#endif
#ifdef EFIVARFS_MAGIC
	if (pbuf->f_type == EFIVARFS_MAGIC)
		return "efivarfs";
#endif
#ifdef EFS_SUPER_MAGIC
	if (pbuf->f_type == EFS_SUPER_MAGIC)
		return "efs";
#endif
#ifdef EXT_SUPER_MAGIC
	if (pbuf->f_type == EXT_SUPER_MAGIC)
		return "ext";
#endif
#ifdef EXT2_OLD_SUPER_MAGIC
	if (pbuf->f_type == EXT2_OLD_SUPER_MAGIC)
		return "ext2";
#endif
#ifdef EXT2_SUPER_MAGIC
	if (pbuf->f_type == EXT2_SUPER_MAGIC)
		return "ext2";
#endif
#ifdef EXT3_SUPER_MAGIC
	if (pbuf->f_type == EXT3_SUPER_MAGIC)
		return "ext3";
#endif
#ifdef EXT4_SUPER_MAGIC
	if (pbuf->f_type == EXT4_SUPER_MAGIC)
		return "ext4";
#endif
#ifdef F2FS_SUPER_MAGIC
	if (pbuf->f_type == F2FS_SUPER_MAGIC)
		return "f2fs";
#endif
#ifdef FUSE_SUPER_MAGIC
	if (pbuf->f_type == FUSE_SUPER_MAGIC)
		return "fuse";
#endif
#ifdef FUTEXFS_SUPER_MAGIC
	if (pbuf->f_type == FUTEXFS_SUPER_MAGIC)
		return "futexfs";
#endif
#ifdef HFS_SUPER_MAGIC
	if (pbuf->f_type == HFS_SUPER_MAGIC)
		return "hfs";
#endif
#ifdef HOSTFS_SUPER_MAGIC
	if (pbuf->f_type == HOSTFS_SUPER_MAGIC)
		return "hostfs";
#endif
#ifdef HPFS_SUPER_MAGIC
	if (pbuf->f_type == HPFS_SUPER_MAGIC)
		return "hpfs";
#endif
#ifdef HUGETLBFS_MAGIC
	if (pbuf->f_type == HUGETLBFS_MAGIC)
		return "hugetlbfs";
#endif
#ifdef ISOFS_SUPER_MAGIC
	if (pbuf->f_type == ISOFS_SUPER_MAGIC)
		return "isofs";
#endif
#ifdef JFFS2_SUPER_MAGIC
	if (pbuf->f_type == JFFS2_SUPER_MAGIC)
		return "jffs2";
#endif
#ifdef JFS_SUPER_MAGIC
	if (pbuf->f_type == JFS_SUPER_MAGIC)
		return "jfs";
#endif
#ifdef MINIX_SUPER_MAGIC
	if (pbuf->f_type == MINIX_SUPER_MAGIC)
		return "minix";
#endif
#ifdef MINIX2_SUPER_MAGIC
	if (pbuf->f_type == MINIX2_SUPER_MAGIC)
		return "minix2";
#endif
#ifdef MINIX3_SUPER_MAGIC
	if (pbuf->f_type == MINIX3_SUPER_MAGIC)
		return "minix3";
#endif
#ifdef MQUEUE_MAGIC
	if (pbuf->f_type == MQUEUE_MAGIC)
		return "mqueue";
#endif
#ifdef MSDOS_SUPER_MAGIC
	if (pbuf->f_type == MSDOS_SUPER_MAGIC)
		return "msdos";
#endif
#ifdef NCP_SUPER_MAGIC
	if (pbuf->f_type == NCP_SUPER_MAGIC)
		return "ncp";
#endif
#ifdef NFS_SUPER_MAGIC
	if (pbuf->f_type == NFS_SUPER_MAGIC)
		return "nfs";
#endif
#ifdef NILFS_SUPER_MAGIC
	if (pbuf->f_type == NILFS_SUPER_MAGIC)
		return "nilfs";
#endif
#ifdef NTFS_SB_MAGIC
	if (pbuf->f_type == NTFS_SB_MAGIC)
		return "ntfs-sb";
#endif
#ifdef OCFS2_SUPER_MAGIC
	if (pbuf->f_type == OCFS2_SUPER_MAGIC)
		return "ocfs2";
#endif
#ifdef OPENPROM_SUPER_MAGIC
	if (pbuf->f_type == OPENPROM_SUPER_MAGIC)
		return "openprom";
#endif
#ifdef OVERLAYFS_SUPER_MAGIC
	if (pbuf->f_type == OVERLAYFS_SUPER_MAGIC)
		return "overlay";
#endif
#ifdef PIPEFS_MAGIC
	if (pbuf->f_type == PIPEFS_MAGIC)
		return "pipefs";
#endif
#ifdef PROC_SUPER_MAGIC
	if (pbuf->f_type == PROC_SUPER_MAGIC)
		return "proc";
#endif
#ifdef PSTOREFS_MAGIC
	if (pbuf->f_type == PSTOREFS_MAGIC)
		return "pstorefs";
#endif
#ifdef QNX4_SUPER_MAGIC
	if (pbuf->f_type == QNX4_SUPER_MAGIC)
		return "qnx4";
#endif
#ifdef QNX6_SUPER_MAGIC
	if (pbuf->f_type == QNX6_SUPER_MAGIC)
		return "qnx6";
#endif
#ifdef RAMFS_MAGIC
	if (pbuf->f_type == RAMFS_MAGIC)
		return "ramfs";
#endif
#ifdef REISERFS_SUPER_MAGIC
	if (pbuf->f_type == REISERFS_SUPER_MAGIC)
		return "reiserfs";
#endif
#ifdef ROMFS_MAGIC
	if (pbuf->f_type == ROMFS_MAGIC)
		return "romfs";
#endif
#ifdef SECURITYFS_MAGIC
	if (pbuf->f_type == SECURITYFS_MAGIC)
		return "securityfs";
#endif
#ifdef SELINUX_MAGIC
	if (pbuf->f_type == SELINUX_MAGIC)
		return "selinux";
#endif
#ifdef SMACK_MAGIC
	if (pbuf->f_type == SMACK_MAGIC)
		return "smack";
#endif
#ifdef SMB_SUPER_MAGIC
	if (pbuf->f_type == SMB_SUPER_MAGIC)
		return "smb";
#endif
#ifdef SOCKFS_MAGIC
	if (pbuf->f_type == SOCKFS_MAGIC)
		return "sockfs";
#endif
#ifdef SQUASHFS_MAGIC
	if (pbuf->f_type == SQUASHFS_MAGIC)
		return "squashfs";
#endif
#ifdef SYSFS_MAGIC
	if (pbuf->f_type == SYSFS_MAGIC)
		return "sysfs";
#endif
#ifdef SYSV2_SUPER_MAGIC
	if (pbuf->f_type == SYSV2_SUPER_MAGIC)
		return "sysv2";
#endif
#ifdef SYSV4_SUPER_MAGIC
	if (pbuf->f_type == SYSV4_SUPER_MAGIC)
		return "sysv4";
#endif
#ifdef TMPFS_MAGIC
	if (pbuf->f_type == TMPFS_MAGIC)
		return "tmpfs";
#endif
#ifdef UDF_SUPER_MAGIC
	if (pbuf->f_type == UDF_SUPER_MAGIC)
		return "udf";
#endif
#ifdef UFS_MAGIC
	if (pbuf->f_type == UFS_MAGIC)
		return "ufs";
#endif
#ifdef USBDEVICE_SUPER_MAGIC
	if (pbuf->f_type == USBDEVICE_SUPER_MAGIC)
		return "usbdevice";
#endif
#ifdef V9FS_MAGIC
	if (pbuf->f_type == V9FS_MAGIC)
		return "v9fs";
#endif
#ifdef VXFS_SUPER_MAGIC
	if (pbuf->f_type == VXFS_SUPER_MAGIC)
		return "vxfs";
#endif
#ifdef XENFS_SUPER_MAGIC
	if (pbuf->f_type == XENFS_SUPER_MAGIC)
		return "xenfs";
#endif
#ifdef XENIX_SUPER_MAGIC
	if (pbuf->f_type == XENIX_SUPER_MAGIC)
		return "xenix";
#endif
#ifdef XFS_SUPER_MAGIC
	if (pbuf->f_type == XFS_SUPER_MAGIC)
		return "xfs";
#endif
#ifndef ZFS_SUPER_MAGIC
/* ZFS is maintained out-of-tree, so doesn't always appear in the relevant header files */
#define ZFS_SUPER_MAGIC 0x2fc12fc1l
#endif
#ifdef ZFS_SUPER_MAGIC
	if (pbuf->f_type == ZFS_SUPER_MAGIC)
		return "zfs";
#endif
	/* End of Linux filesystems */
	return NULL;
}
#elif defined(HAVE_GNU_STATFS)
static const char *describefstype(const struct statfs *pbuf)
{
	/* Begin of GNU/Hurd filesystems */
#ifdef FSTYPE_UFS
	if (pbuf->f_type == FSTYPE_UFS)
		return "ufs";
#endif
#ifdef FSTYPE_NFS
	if (pbuf->f_type == FSTYPE_NFS)
		return "nfs";
#endif
#ifdef FSTYPE_GFS
	if (pbuf->f_type == FSTYPE_GFS)
		return "gfs";
#endif
#ifdef FSTYPE_LFS
	if (pbuf->f_type == FSTYPE_LFS)
		return "lfs";
#endif
#ifdef FSTYPE_SYSV
	if (pbuf->f_type == FSTYPE_SYSV)
		return "sysv";
#endif
#ifdef FSTYPE_FTP
	if (pbuf->f_type == FSTYPE_FTP)
		return "ftp";
#endif
#ifdef FSTYPE_TAR
	if (pbuf->f_type == FSTYPE_TAR)
		return "tar";
#endif
#ifdef FSTYPE_AR
	if (pbuf->f_type == FSTYPE_AR)
		return "ar";
#endif
#ifdef FSTYPE_CPIO
	if (pbuf->f_type == FSTYPE_CPIO)
		return "cpio";
#endif
#ifdef FSTYPE_MSLOSS
	if (pbuf->f_type == FSTYPE_MSLOSS)
		return "msdos";
#endif
#ifdef FSTYPE_CPM
	if (pbuf->f_type == FSTYPE_CPM)
		return "cpm";
#endif
#ifdef FSTYPE_HFS
	if (pbuf->f_type == FSTYPE_HFS)
		return "hfs";
#endif
#ifdef FSTYPE_DTFS
	if (pbuf->f_type == FSTYPE_DTFS)
		return "dtfs";
#endif
#ifdef FSTYPE_GRFS
	if (pbuf->f_type == FSTYPE_GRFS)
		return "grfs";
#endif
#ifdef FSTYPE_TERM
	if (pbuf->f_type == FSTYPE_TERM)
		return "term";
#endif
#ifdef FSTYPE_DEV
	if (pbuf->f_type == FSTYPE_DEV)
		return "dev";
#endif
#ifdef FSTYPE_PROC
	if (pbuf->f_type == FSTYPE_PROC)
		return "proc";
#endif
#ifdef FSTYPE_IFSOCK
	if (pbuf->f_type == FSTYPE_IFSOCK)
		return "ifsock";
#endif
#ifdef FSTYPE_AFS
	if (pbuf->f_type == FSTYPE_AFS)
		return "afs";
#endif
#ifdef FSTYPE_DFS
	if (pbuf->f_type == FSTYPE_DFS)
		return "dfs";
#endif
#ifdef FSTYPE_PROC9
	if (pbuf->f_type == FSTYPE_PROC9)
		return "proc9";
#endif
#ifdef FSTYPE_SOCKET
	if (pbuf->f_type == FSTYPE_SOCKET)
		return "socket";
#endif
#ifdef FSTYPE_MISC
	if (pbuf->f_type == FSTYPE_MISC)
		return "misc";
#endif
#ifdef FSTYPE_EXT2FS
	if (pbuf->f_type == FSTYPE_EXT2FS)
		return "ext2";
#endif
#ifdef FSTYPE_HTTP
	if (pbuf->f_type == FSTYPE_HTTP)
		return "http";
#endif
#ifdef FSTYPE_MEMFS
	if (pbuf->f_type == FSTYPE_MEMFS)
		return "memfs";
#endif
#ifdef FSTYPE_ISO9660
	if (pbuf->f_type == FSTYPE_ISO9660)
		return "isofs";
#endif
#ifdef FSTYPE_PCI
	if (pbuf->f_type == FSTYPE_PCI)
		return "pci";
#endif
#ifdef FSTYPE_ACPI
	if (pbuf->f_type == FSTYPE_ACPI)
		return "acpi";
#endif
	/* End of GNU/Hurd filesystems */
	return NULL;
}
#endif /* def HAVE_GNU_STATFS */

#if defined(HAVE_BSD_STATFS) || defined(HAVE_LINUX_STATFS) || defined(HAVE_GNU_STATFS)
/* given a directory path, return filesystem type name (best-effort) */
static PyObject *getfstype(PyObject *self, PyObject *args)
{
	const char *path = NULL;
	struct statfs buf;
	int r;
	if (!PyArg_ParseTuple(args, "y", &path))
		return NULL;

	memset(&buf, 0, sizeof(buf));
	r = statfs(path, &buf);
	if (r != 0)
		return PyErr_SetFromErrno(PyExc_OSError);
	return Py_BuildValue("y", describefstype(&buf));
}
#endif /* defined(HAVE_LINUX_STATFS) || defined(HAVE_BSD_STATFS) || defined(HAVE_GNU_STATFS) */

#if defined(HAVE_BSD_STATFS)
/* given a directory path, return filesystem mount point (best-effort) */
static PyObject *getfsmountpoint(PyObject *self, PyObject *args)
{
	const char *path = NULL;
	struct statfs buf;
	int r;
	if (!PyArg_ParseTuple(args, "y", &path))
		return NULL;

	memset(&buf, 0, sizeof(buf));
	r = statfs(path, &buf);
	if (r != 0)
		return PyErr_SetFromErrno(PyExc_OSError);
	return Py_BuildValue("y", buf.f_mntonname);
}
#endif /* defined(HAVE_BSD_STATFS) */

static PyObject *unblocksignal(PyObject *self, PyObject *args)
{
	int sig = 0;
	sigset_t set;
	int r;
	if (!PyArg_ParseTuple(args, "i", &sig))
		return NULL;
	r = sigemptyset(&set);
	if (r != 0)
		return PyErr_SetFromErrno(PyExc_OSError);
	r = sigaddset(&set, sig);
	if (r != 0)
		return PyErr_SetFromErrno(PyExc_OSError);
	r = sigprocmask(SIG_UNBLOCK, &set, NULL);
	if (r != 0)
		return PyErr_SetFromErrno(PyExc_OSError);
	Py_RETURN_NONE;
}

#endif /* ndef _WIN32 */

static PyObject *listdir(PyObject *self, PyObject *args, PyObject *kwargs)
{
	PyObject *statobj = NULL; /* initialize - optional arg */
	PyObject *skipobj = NULL; /* initialize - optional arg */
	char *path, *skip = NULL;
	Py_ssize_t plen;
	int wantstat;

	static char *kwlist[] = {"path", "stat", "skip", NULL};

	if (!PyArg_ParseTupleAndKeywords(args, kwargs, "y#|OO:listdir",
			kwlist, &path, &plen, &statobj, &skipobj))
		return NULL;

	wantstat = statobj && PyObject_IsTrue(statobj);

	if (skipobj && skipobj != Py_None) {
		skip = PyBytes_AsString(skipobj);
		if (!skip)
			return NULL;
	}

	return _listdir(path, plen, wantstat, skip);
}

#ifdef _WIN32
static PyObject *posixfile(PyObject *self, PyObject *args, PyObject *kwds)
{
	static char *kwlist[] = {"name", "mode", "buffering", NULL};
	PyObject *file_obj = NULL;
	char *name = NULL;
	char *mode = "rb";
	DWORD access = 0;
	DWORD creation;
	HANDLE handle;
	int fd, flags = 0;
	int bufsize = -1;
	char m0, m1, m2;
	char fpmode[4];
	int fppos = 0;
	int plus;

	if (!PyArg_ParseTupleAndKeywords(args, kwds, "et|yi:posixfile",
					 kwlist,
					 Py_FileSystemDefaultEncoding,
					 &name, &mode, &bufsize))
		return NULL;

	m0 = mode[0];
	m1 = m0 ? mode[1] : '\0';
	m2 = m1 ? mode[2] : '\0';
	plus = m1 == '+' || m2 == '+';

	fpmode[fppos++] = m0;
	if (m1 == 'b' || m2 == 'b') {
		flags = _O_BINARY;
		fpmode[fppos++] = 'b';
	}
	else
		flags = _O_TEXT;
	if (m0 == 'r' && !plus) {
		flags |= _O_RDONLY;
		access = GENERIC_READ;
	} else {
		/*
		work around http://support.microsoft.com/kb/899149 and
		set _O_RDWR for 'w' and 'a', even if mode has no '+'
		*/
		flags |= _O_RDWR;
		access = GENERIC_READ | GENERIC_WRITE;
		fpmode[fppos++] = '+';
	}
	fpmode[fppos++] = '\0';

	switch (m0) {
	case 'r':
		creation = OPEN_EXISTING;
		break;
	case 'w':
		creation = CREATE_ALWAYS;
		break;
	case 'a':
		creation = OPEN_ALWAYS;
		flags |= _O_APPEND;
		break;
	default:
		PyErr_Format(PyExc_ValueError,
			     "mode string must begin with one of 'r', 'w', "
			     "or 'a', not '%c'", m0);
		goto bail;
	}

	handle = CreateFile(name, access,
			    FILE_SHARE_READ | FILE_SHARE_WRITE |
			    FILE_SHARE_DELETE,
			    NULL,
			    creation,
			    FILE_ATTRIBUTE_NORMAL,
			    0);

	if (handle == INVALID_HANDLE_VALUE) {
		PyErr_SetFromWindowsErrWithFilename(GetLastError(), name);
		goto bail;
	}

	fd = _open_osfhandle((intptr_t)handle, flags);

	if (fd == -1) {
		CloseHandle(handle);
		PyErr_SetFromErrnoWithFilename(PyExc_IOError, name);
		goto bail;
	}
	file_obj = PyFile_FromFd(fd, name, mode, bufsize, NULL, NULL, NULL, 1);
	if (file_obj == NULL)
		goto bail;
bail:
	PyMem_Free(name);
	return file_obj;
}
#endif

#ifdef __APPLE__
#include <ApplicationServices/ApplicationServices.h>

static PyObject *isgui(PyObject *self)
{
	CFDictionaryRef dict = CGSessionCopyCurrentDictionary();

	if (dict != NULL) {
		CFRelease(dict);
		Py_RETURN_TRUE;
	} else {
		Py_RETURN_FALSE;
	}
}
#endif

#ifdef MADV_POPULATE_READ

typedef struct {
    void * mmap_address;
    size_t length;
} mmap_info;

static void _mmap_populate(mmap_info *info) {
    /* We explicitly does not check the return value as we don't care about it.
     * the madvise is here to help performance and we don't care if it fails
     * (for example because the mapping is no longer valid) */
    void * mmap_address = info->mmap_address;
    size_t length = info->length;
    free(info);
    madvise(mmap_address, length, MADV_POPULATE_READ);
}

static PyObject *background_mmap_populate(PyObject *self, PyObject *mmap) {
    Py_buffer b;
    pthread_t thread_id;
    mmap_info *info;
    if (PyObject_GetBuffer(mmap, &b, PyBUF_CONTIG_RO | PyBUF_C_CONTIGUOUS) == -1) {
        return NULL;
    }
    info = (mmap_info *)malloc(sizeof(mmap_info));
    info->mmap_address=b.buf;
    info->length=b.len;
    /* note: for very large map, we could spin multiple thread populating
     * different area */
    pthread_create(&thread_id, NULL, (void *) &_mmap_populate, info);
    /* We don't keep track of this thread as it is fine for it to die when we
     * exit. */
    pthread_detach(thread_id);
    /* We release the PyBuffer in the main thread to let the object be garbage
     * collected as soon as possible. This might result in the memory map being
     * closed while the background thread is working. That will result in a
     * error in the background thread we can ignore. */
    PyBuffer_Release(&b);
	Py_RETURN_NONE;
}

#endif

static char osutil_doc[] = "Native operating system services.";

static PyMethodDef methods[] = {
	{"listdir", (PyCFunction)listdir, METH_VARARGS | METH_KEYWORDS,
	 "list a directory\n"},
#ifdef _WIN32
	{"posixfile", (PyCFunction)posixfile, METH_VARARGS | METH_KEYWORDS,
	 "Open a file with POSIX-like semantics.\n"
"On error, this function may raise either a WindowsError or an IOError."},
#else
	{"statfiles", (PyCFunction)statfiles, METH_VARARGS | METH_KEYWORDS,
	 "stat a series of files or symlinks\n"
"Returns None for non-existent entries and entries of other types.\n"},
#ifndef SETPROCNAME_USE_NONE
	{"setprocname", (PyCFunction)setprocname, METH_VARARGS,
	 "set process title (best-effort)\n"
"The name may contain embedded NUL characters to separate arguments.\n"},
#endif
#if defined(HAVE_BSD_STATFS) || defined(HAVE_LINUX_STATFS) || defined(HAVE_GNU_STATFS)
	{"getfstype", (PyCFunction)getfstype, METH_VARARGS,
	 "get filesystem type (best-effort)\n"},
#endif
#if defined(HAVE_BSD_STATFS)
	{"getfsmountpoint", (PyCFunction)getfsmountpoint, METH_VARARGS,
	 "get filesystem mount point (best-effort)\n"},
#endif
	{"unblocksignal", (PyCFunction)unblocksignal, METH_VARARGS,
	 "change signal mask to unblock a given signal\n"},
#endif /* ndef _WIN32 */
#ifdef __APPLE__
	{
		"isgui", (PyCFunction)isgui, METH_NOARGS,
		"Is a CoreGraphics session available?"
	},
#endif
#ifdef MADV_POPULATE_READ
	{"background_mmap_populate", (PyCFunction)background_mmap_populate, METH_O,
	 "populate a mmap in the background\n"},
#endif
	{NULL, NULL}
};

static const int version = 5;

static struct PyModuleDef osutil_module = {
	PyModuleDef_HEAD_INIT,
	"osutil",
	osutil_doc,
	-1,
	methods
};

PyMODINIT_FUNC PyInit_osutil(void)
{
	PyObject *m;
	if (PyType_Ready(&listdir_stat_type) < 0)
		return NULL;

	m = PyModule_Create(&osutil_module);
	PyModule_AddIntConstant(m, "version", version);
	return m;
}
