use std::path::Path;
use std::path::PathBuf;

use bytes_cast::BytesCast;
use bytes_cast::unaligned;
use memmap2::Mmap;

use super::Node;
use super::UncheckedRevision;
use crate::BaseRevision;
use crate::errors::HgResultExt;
use crate::revlog::RevlogError;
use crate::utils::docket::DocketError;
use crate::utils::docket::DocketErrorKind;
use crate::vfs::VfsImpl;

const ONDISK_VERSION: u8 = 1;

pub(super) struct NodeMapDocket {
    pub data_length: usize,
    /// This is [`UncheckedRevision`] and not [`Revision`] because the nodemap
    /// can be out-of-date (because of strip for example)
    pub tip_rev: UncheckedRevision,
    pub tip_node: Node,
    // TODO: keep here more of the data from `parse()` when we need it
}

#[derive(BytesCast)]
#[repr(C)]
struct DocketHeader {
    uid_size: u8,
    tip_rev: unaligned::U64Be,
    data_length: unaligned::U64Be,
    _data_unused: unaligned::U64Be,
    tip_node_size: unaligned::U64Be,
}

/// The data of a persistent nodemap, mapped or read in memory
type NodeMapData = Box<dyn std::ops::Deref<Target = [u8]> + Send + Sync>;

impl NodeMapDocket {
    /// Return `Ok(None)` when the caller should proceed without a persistent
    /// nodemap:
    ///
    /// * This revlog does not have a `.n` docket file (it is not generated for
    ///   small revlogs), or
    /// * The docket has an unsupported version number (repositories created by
    ///   later hg, maybe that should be a requirement instead?), or
    /// * The docket file points to a missing (likely deleted) data file (this
    ///   can happen in a rare race condition).
    pub fn read_from_file(
        store_vfs: &VfsImpl,
        index_path: &Path,
    ) -> Result<Option<(Self, NodeMapData)>, RevlogError> {
        let docket_path = index_path.with_extension("n");
        let docket_bytes = if let Some(bytes) =
            store_vfs.read(&docket_path).io_not_found_as_none()?
        {
            bytes
        } else {
            return Ok(None);
        };

        let input =
            if let Some((&ONDISK_VERSION, rest)) = docket_bytes.split_first() {
                rest
            } else {
                return Ok(None);
            };

        /// Treat any error as a parse error
        fn parse<T, E>(
            docket_path: &Path,
            result: Result<T, E>,
        ) -> Result<T, RevlogError> {
            result.map_err(|_| {
                DocketError::new(docket_path, DocketErrorKind::Corrupted).into()
            })
        }

        let (header, rest) =
            parse(&docket_path, DocketHeader::from_bytes(input))?;
        let uid_size = header.uid_size as usize;
        // TODO: do we care about overflow for 4 GB+ nodemap files on 32-bit
        // systems?
        let tip_node_size = header.tip_node_size.get() as usize;
        let data_length = header.data_length.get() as usize;
        let (uid, rest) =
            parse(&docket_path, u8::slice_from_bytes(rest, uid_size))?;
        let (tip_node, _rest) =
            parse(&docket_path, u8::slice_from_bytes(rest, tip_node_size))?;
        let uid = parse(&docket_path, std::str::from_utf8(uid))?;
        let tip_node =
            parse(&docket_path, Node::from_bytes(tip_node))?.0.to_owned();
        let revnum: BaseRevision =
            parse(&docket_path, header.tip_rev.get().try_into())?;
        let docket =
            NodeMapDocket { data_length, tip_rev: revnum.into(), tip_node };

        let data_path = rawdata_path(&docket_path, uid);
        // TODO: use `vfs.read()` here when the `persistent-nodemap.mmap`
        // config is false?
        let data: Option<NodeMapData> =
            if crate::vfs::is_on_nfs_mount(store_vfs.join(&data_path)) {
                // Don't mmap on NFS to prevent `SIGBUS` error on deletion
                let data = store_vfs.read(&data_path).io_not_found_as_none()?;
                data.map(|data| Box::new(data) as NodeMapData)
            } else {
                let mmap: Option<Mmap> =
                    store_vfs.mmap_open(&data_path).io_not_found_as_none()?;
                mmap.map(|mmap| Box::new(mmap) as NodeMapData)
            };
        if let Some(data) = data {
            if data.len() >= data_length {
                Ok(Some((docket, data)))
            } else {
                Err(DocketError::new(
                    docket_path,
                    DocketErrorKind::DataFileTooSmall { data_path },
                )
                .into())
            }
        } else {
            // Even if .hg/requires opted in, some revlogs are deemed small
            // enough to not need a persistent nodemap.
            Ok(None)
        }
    }
}

fn rawdata_path(docket_path: &Path, uid: &str) -> PathBuf {
    let docket_name = docket_path
        .file_name()
        .expect("expected a base name")
        .to_str()
        .expect("expected an ASCII file name in the store");
    let prefix = docket_name
        .strip_suffix(".n.a")
        .or_else(|| docket_name.strip_suffix(".n"))
        .expect("expected docket path in .n or .n.a");
    let name = format!("{}-{}.nd", prefix, uid);
    docket_path.parent().expect("expected a non-root path").join(name)
}
