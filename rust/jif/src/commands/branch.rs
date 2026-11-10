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
pub struct Args {
    #[arg(long, short = 'r', help = "show branch for revision")]
    rev: Option<String>,
}

pub fn run(
    invocation: RepoInvocation,
    args: Args,
    output: &Output,
) -> Result<(), CommandError> {
    let repo = invocation.repo;

    let (branch, topic) = match &args.rev {
        None => (repo.current_branch(), repo.current_topic()),
        Some(rev) => {
            (repo.branch_from_revset(rev)?, repo.topic_from_revset(rev)?)
        }
    };

    let topic = topic.unwrap_or_else(|| "".to_string());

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
