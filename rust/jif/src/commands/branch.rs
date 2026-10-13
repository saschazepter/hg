//! Show the current branch name
//! Also displays the current topic's name if applicable, i.e. if current
//! revision is not public

use hg::errors::IoResultExt;

use crate::error::CommandError;
use crate::output::Output;
use crate::record;
use crate::utils::RepoInvocation;

#[derive(clap::Args)]
#[command(about = "Show the current branch name.", long_about = None)]
pub struct Args {}

pub fn run(
    invocation: RepoInvocation,
    _args: Args,
    output: &Output,
) -> Result<(), CommandError> {
    let repo = invocation.repo;
    let branch = repo.current_branch();
    let topic = repo.current_topic().unwrap_or_else(|| "".to_string());

    record!(
        output,
        "branch",
        "{branch}//{topic}\n",
        branch = branch.as_bytes(),
        topic = topic.as_bytes()
    )
    .with_context(|| {
        hg::errors::IoErrorContext::WritingFile("error writing out".into())
    })?;

    Ok(())
}
