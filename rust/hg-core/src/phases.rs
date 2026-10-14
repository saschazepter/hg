// Copyright 2026 Georges Racinet <georges.racinet@cloudcrane.io>
//
// This software may be used and distributed according to the terms of the
// GNU General Public License version 2 or any later version.
// SPDX-License-Identifier: GPL-2.0-or-later
//! Handling of Mercurial phases
use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::BufRead;
use std::io::BufReader;
use std::iter::FusedIterator;
use std::str::FromStr;

use crate::AncestorsIterator;
use crate::Revision;
use crate::errors::HgBacktrace;
use crate::errors::HgResultExt;
use crate::errors::IoResultExt;
use crate::repo::Repo;
use crate::revlog::RevlogError;
use crate::revlog::changelog::Changelog;
use crate::revlog::index::Phase;
use crate::revlog::node::Node;
use crate::vfs::Vfs;
use crate::vfs::VfsFile;

const ROOTS_FILE_NAME: &str = "phaseroots";

/// Spacing to accommodate any line of the roots file
/// Node ID hex (40 chars) + space + 2 digits + EOL (2 chars if CRLF)
const ROOTS_MAX_LINE_LENGTH: usize = 45;

pub struct RootsIterator<'a> {
    roots_file: Option<BufReader<VfsFile>>,
    current: String,
    changelog: &'a Changelog,
}

fn roots_file_io_result<T>(res: std::io::Result<T>) -> Result<T, RevlogError> {
    // hopefully this is zero cost, but it isn't const
    let path: &OsStr = ROOTS_FILE_NAME.as_ref();
    Ok(res.when_reading_file(path)?)
}

/// Singled out to ease error treatment thanks to question mark operator
fn parse_phase_roots_line(
    cl: &Changelog,
    line: &str,
) -> Result<(Phase, Revision), RevlogError> {
    match line.split_once(' ') {
        None => Err(RevlogError::CorruptedPhaseRoot {
            backtrace: HgBacktrace::capture(),
        })?,
        Some((phase_str, node_str)) => {
            let phase_int = usize::from_str(phase_str).map_err(|_| {
                RevlogError::CorruptedPhaseRoot {
                    backtrace: HgBacktrace::capture(),
                }
            })?;
            let phase = Phase::try_from(phase_int)?;
            let node =
                Node::from_hex_for_repo(node_str.trim_end_matches('\n'))?;
            let rev = cl.rev_from_node(node.into())?;
            Ok((phase, rev))
        }
    }
}

impl Iterator for RootsIterator<'_> {
    type Item = Result<(Phase, Revision), RevlogError>;

    fn next(&mut self) -> Option<Self::Item> {
        // drop, hence close file if we don't put it back
        let optf = self.roots_file.take();

        if let Some(mut f) = optf {
            let r = match roots_file_io_result(f.read_line(&mut self.current)) {
                Ok(n) => n,
                Err(e) => return Some(Err(e)),
            };
            if r == 0 {
                return None;
            }
            let res = parse_phase_roots_line(self.changelog, &self.current);
            self.current.clear();
            self.roots_file = Some(f);

            Some(res)
        } else {
            None
        }
    }
}

impl FusedIterator for RootsIterator<'_> {}

/// Read the phase roots from storage as an iterator
///
/// For each phase, these are the sets of a minimal changeset having the given
/// phase (minimal according to the partial order defined by the DAG).
fn iter_roots<'a>(
    repo: &Repo,
    cl: &'a Changelog,
) -> Result<RootsIterator<'a>, RevlogError> {
    let rpath: &OsStr = ROOTS_FILE_NAME.as_ref();
    let roots_file = repo
        .store_vfs()
        .open(rpath.as_ref())
        .io_not_found_as_none()?
        .map(BufReader::new);
    Ok(RootsIterator {
        roots_file,
        current: String::with_capacity(ROOTS_MAX_LINE_LENGTH),
        changelog: cl,
    })
}

/// Reads the phase roots and decide whether the given revison is public.
///
/// This is intended for isolated requests, do not use repeatedly: for many
/// many revisions, it will be more efficient to compute the phases sets, and
/// the odds that they would be useful are greater.
pub fn is_rev_public(
    repo: &Repo,
    changelog: &Changelog,
    revision: Revision,
) -> Result<bool, RevlogError> {
    let roots: Result<HashSet<Revision>, RevlogError> =
        iter_roots(repo, changelog)?
            .map(|res| res.map(|(_p, rev)| rev))
            .collect();
    let roots = roots?;

    if let Some(min_rev) = roots.iter().min() {
        let ancestors =
            AncestorsIterator::new(&changelog, vec![revision], *min_rev, true)?;
        for anc_res in ancestors {
            let anc = anc_res?;
            if roots.contains(&anc) {
                return Ok(false);
            }
        }
    }
    Ok(true) // in particular, empty roots means that all changesets are public
}
