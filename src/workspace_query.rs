use crate::project::{WerxDirectory, Workspace};
use anyhow::{Result, ensure};
use fuzzy_matcher::{FuzzyMatcher, skim::SkimMatcherV2};
use std::path::Path;

#[derive(Clone, Default)]
pub(crate) struct QueryContext(Option<String>);
impl QueryContext {
    pub(crate) fn project_name(&self) -> Option<&str> {
        self.0.as_deref()
    }
    pub(crate) fn discover(directory: &WerxDirectory, cwd: &Path) -> Result<Self> {
        let cwd = cwd.canonicalize()?;
        for project in directory.projects()? {
            if cwd.starts_with(project.root.canonicalize()?) {
                return Ok(Self(Some(project.name()?.into())));
            }
        }
        Ok(Self::default())
    }
}
#[derive(Clone)]
pub(crate) struct WorkspaceQuery {
    text: String,
    context: QueryContext,
}
impl WorkspaceQuery {
    pub(crate) fn new(text: &str, context: QueryContext) -> Result<Self> {
        ensure!(
            text.matches('/').count() <= 1,
            "Workspace query must contain at most one /"
        );
        Ok(Self {
            text: text.into(),
            context,
        })
    }
    // Smaller ranks sort first. Label index provides deterministic lexical tie-breaking in skim.
    pub(crate) fn rank(&self, project: &str, workspace: &str) -> Option<[i32; 2]> {
        let matcher = SkimMatcherV2::default().ignore_case();
        let score = |q: &str, t: &str| matcher.fuzzy_match(&t.to_lowercase(), &q.to_lowercase());
        let (group, score) = if let Some((p, w)) = self.text.split_once('/') {
            (0, score(p, project)?.saturating_add(score(w, workspace)?))
        } else if self.context.0.as_deref() == Some(project)
            && score(&self.text, workspace).is_some()
        {
            (0, score(&self.text, workspace)?)
        } else {
            (
                1,
                score(&self.text, project)
                    .into_iter()
                    .chain(score(&self.text, workspace))
                    .max()?,
            )
        };
        Some([group, -(score.min(i32::MAX as i64) as i32)])
    }
    pub(crate) fn matches<'a>(&self, workspaces: &'a [Workspace]) -> Result<Vec<&'a Workspace>> {
        let mut matches = Vec::new();
        for workspace in workspaces {
            if let Some(rank) = self.rank(workspace.project_name()?, workspace.name()?) {
                matches.push((rank, workspace.label()?, workspace));
            }
        }
        matches.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        Ok(matches.into_iter().map(|(_, _, w)| w).collect())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phases_scores_and_segments() -> Result<()> {
        let q = WorkspaceQuery::new("df", QueryContext(Some("alpha".into())))?;
        assert_eq!(q.rank("alpha", "default").unwrap()[0], 0);
        assert_eq!(q.rank("other", "default").unwrap()[0], 1);
        assert!(q.rank("df-project", "unrelated").is_some());
        assert!(q.rank("other", "unrelated").is_none());
        let q = WorkspaceQuery::new("oth/df", QueryContext(Some("alpha".into())))?;
        assert!(q.rank("alpha", "default").is_none());
        assert!(q.rank("other", "default").is_some());
        for (query, project, workspace) in [
            ("/df", "other", "default"),
            ("oth/", "other", "anything"),
            ("/", "other", "anything"),
            ("É", "Café", "default"),
            ("DF", "other", "default"),
            ("", "other", "anything"),
        ] {
            assert!(
                WorkspaceQuery::new(query, QueryContext::default())?
                    .rank(project, workspace)
                    .is_some()
            );
        }
        assert!(WorkspaceQuery::new("a/b/c", QueryContext::default()).is_err());
        let q = WorkspaceQuery::new("df", QueryContext::default())?;
        assert!(q.rank("p", "df").unwrap() < q.rank("p", "different").unwrap());
        Ok(())
    }
}
