//! jif root command
use hg::errors::IoErrorContext;
use hg::errors::IoResultExt;
use hg::repo::Repo;
use hg::utils::files::get_bytes_from_path;

use crate::error::CommandError;
use crate::output::Output;
use crate::record;
use crate::utils::RepoInvocation;

#[derive(clap::Args)]
#[command(about = "Print the root directory of the current repository.", long_about = None)]
pub struct Args {
    #[arg(long, help = "print the source root instead of the share's")]
    share_source: bool,
}

pub fn run(
    invocation: RepoInvocation,
    _args: Args,
    output: &Output,
) -> Result<(), CommandError> {
    let repo = invocation.repo;
    let shared_repo;

    let source_repo = if _args.share_source {
        let store_path = repo.store_path();
        let shared_path = Repo::find_repo_root_from(store_path)?;
        shared_repo = Repo::find(repo.config(), Some(shared_path))?;
        &shared_repo
    } else {
        &repo
    };
    let path = source_repo.working_directory_path();
    let working_directory = std::fs::canonicalize(path)
        .with_context(|| IoErrorContext::CanonicalizingPath(path.to_owned()))?;

    record!(
        output,
        "root",
        "{root}\n",
        root = get_bytes_from_path(working_directory)
    )
    .with_context(|| {
        hg::errors::IoErrorContext::WritingFile("error writing out".into())
    })?;

    Ok(())
}
