//! Mirrors `src/types/repo.ts` from the Vantage React app, field for field.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use vantage_core::git::lfs::LfsInfo;
use vantage_core::git::refs::TagInfo;
use vantage_core::git::submodule::SubmoduleEntry;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileChangeStatus {
    Modified,
    Added,
    Deleted,
    Untracked,
    Conflicted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RepoSyncState {
    Clean,
    Modified,
    Ahead,
    Behind,
    Conflict,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NavSection {
    Overview,
    Attention,
    Changes,
}

impl NavSection {
    /// The primary destinations, in sidebar order.
    pub const ALL: [Self; 3] = [Self::Overview, Self::Attention, Self::Changes];

    /// `SECTION_LABELS` in App.tsx
    pub fn label(self) -> &'static str {
        match self {
            NavSection::Overview => "All Repositories",
            NavSection::Attention => "Needs Attention",
            NavSection::Changes => "Pending Changes",
        }
    }

    /// Stable fragment for element ids.
    pub fn key(self) -> &'static str {
        match self {
            NavSection::Overview => "overview",
            NavSection::Attention => "attention",
            NavSection::Changes => "changes",
        }
    }

    /// The Lucide glyph shown beside the destination in the sidebar rail.
    pub fn icon(self) -> &'static str {
        match self {
            NavSection::Overview => "folder-git-2",
            NavSection::Attention => "alert-triangle",
            NavSection::Changes => "file-diff",
        }
    }
}

/// How many repositories a destination lists.
///
/// Derived from the current rows on every render, so a rescan that replaces
/// `repos` updates the sidebar without a second counter to keep in sync.
pub fn section_repo_count(section: NavSection, repos: &[Repository]) -> usize {
    match section {
        NavSection::Overview => repos.len(),
        NavSection::Attention => repos.iter().filter(|repo| repo.needs_attention()).count(),
        NavSection::Changes => repos
            .iter()
            .filter(|repo| !repo.uncommitted_files.is_empty())
            .count(),
    }
}

/// One sidebar destination with its live count and whether it is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavItem {
    pub section: NavSection,
    pub count: usize,
    pub active: bool,
}

/// The three primary destinations for the current repository list.
pub fn nav_items(repos: &[Repository], active: NavSection) -> [NavItem; 3] {
    NavSection::ALL.map(|section| NavItem {
        section,
        count: section_repo_count(section, repos),
        active: section == active,
    })
}

/// One file changed by a commit, with its patch lines ready to render.
#[derive(Clone, Debug)]
pub struct CommitFile {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub lines: Vec<PreviewLine>,
    pub truncated: bool,
}

/// What one line of a patch does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreviewKind {
    /// Unchanged line shown around a change.
    Context,
    Added,
    Removed,
    /// `@@ -a,b +c,d @@` boundary between hunks.
    Hunk,
}

/// One rendered line of a diff preview.
///
/// Line numbers are resolved while parsing so the view can print a gutter
/// instead of re-reading the patch: `None` means the line does not exist on
/// that side (an addition has no old line, a deletion no new line).
#[derive(Clone, Debug)]
pub struct PreviewLine {
    pub kind: PreviewKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

/// How much unchanged context a file's diff keeps around each hunk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffContext {
    /// Git's default three lines.
    #[default]
    Standard,
    Expanded,
    /// Every unchanged line (`-U` effectively unbounded, bounded by the caps).
    WholeFile,
}

impl DiffContext {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Expanded, Self::WholeFile];

    /// The `-U<n>` value passed to `git diff`.
    pub fn git_u(self) -> u32 {
        match self {
            Self::Standard => 3,
            Self::Expanded => 10,
            Self::WholeFile => vantage_core::git::diff::FULL_CONTEXT_LINES,
        }
    }

    /// Cap on preview lines for this context size. Whole-file diffs are allowed
    /// to be much longer, but still bounded.
    pub fn preview_line_cap(self) -> usize {
        match self {
            Self::Standard | Self::Expanded => 200,
            Self::WholeFile => 2000,
        }
    }

    /// Short label for the context chips.
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "3",
            Self::Expanded => "10",
            Self::WholeFile => "All",
        }
    }
}

/// Whether the diff canvas shows one column or side-by-side pairs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffView {
    #[default]
    Unified,
    Split,
}

/// How one file's patch is read: whitespace handling and context size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiffOptions {
    pub ignore_whitespace: bool,
    pub context: DiffContext,
}

#[derive(Clone, Debug)]
pub struct ChangedFile {
    pub path: String,
    pub status: FileChangeStatus,
    pub additions: u32,
    pub deletions: u32,
    pub staged: bool,
    /// Path before a rename/copy, used to load its patch on demand.
    pub orig_path: Option<String>,
    pub diff_preview: Vec<PreviewLine>,
    /// The preview stopped at the line cap; the view says so.
    pub preview_truncated: bool,
    /// The file is a Git LFS pointer (content is stored outside the repo).
    pub lfs: bool,
    /// The path is a submodule mount or lives inside one.
    pub submodule: bool,
}

#[derive(Clone, Debug)]
pub struct BranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_default: bool,
    /// The remote-tracking branch this branch pushes to and pulls from.
    ///
    /// `None` is a real answer: a local-only branch has nothing to compare
    /// against, so its row must not show invented ahead/behind counts.
    pub upstream: Option<String>,
    /// Commits on this branch that the upstream does not have.
    pub ahead: Option<u32>,
    /// Commits on the upstream that this branch does not have.
    pub behind: Option<u32>,
    /// How long ago the branch last moved, for the row's timestamp.
    pub last_commit_time: String,
}

#[derive(Clone, Debug)]
pub struct CommitEntry {
    /// Short object name shown in the row.
    pub sha: String,
    /// Full object name, used to match the row against the commits a remote
    /// actually has. Short SHAs are ambiguous and not safe for that lookup.
    pub full_sha: String,
    pub message: String,
    /// The rest of the commit message, used to pre-fill an amend.
    pub body: String,
    pub author: String,
    /// The author's email, used to look up their GitHub photo for the row icon.
    pub author_email: String,
    pub relative_time: String,
    /// True when the commit has more than one parent (a merge commit).
    pub is_merge: bool,
    /// False only for the root commit, which has no parent to move past.
    pub has_parent: bool,
}

/// Who git will attribute the next commit to in a repository.
///
/// This is the *effective* `user.name` / `user.email`, so a repository that
/// overrides the global config reports its own identity — the one a commit made
/// from here will actually carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitIdentity {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug)]
pub struct Repository {
    pub id: String,
    /// Display name: the user's alias when one is set, the folder name
    /// otherwise.
    pub name: String,
    /// The alias behind `name`, kept so the rename prompt can prefill it and
    /// clearing it can fall back to the folder name.
    pub alias: Option<String>,
    pub workspace: String,
    pub local_path: String,
    /// Commit at HEAD when the overview was read. Inspector details are cached
    /// against it, so moving HEAD is the cheap signal that they are stale.
    pub head_sha: Option<String>,
    /// Whether an `origin` exists, which gates fetch/pull/push. Loaded with the
    /// selected repository's details, not during the overview scan.
    pub has_remote: bool,
    /// Number of stashes kept in the repository. Loaded with the selected
    /// repository's details, not during the overview scan.
    pub stash_count: usize,
    pub current_branch: String,
    /// Number of local branches. Loaded during the overview scan so the tile
    /// chip never depends on opening the details drawer.
    pub branch_count: usize,
    /// Total checkouts sharing this repository (main plus linked worktrees).
    /// Loaded during the overview scan so the tile chip never depends on the
    /// details drawer.
    pub worktree_count: usize,
    /// `None` when git has no usable `user.name` / `user.email` here, which
    /// also means a commit would fail. Loaded with the selected repository's
    /// details.
    pub author: Option<CommitIdentity>,
    pub sync_state: RepoSyncState,
    /// In-progress merge/rebase/cherry-pick/revert, if any. The operation
    /// banner offers Continue and Abort for it.
    pub operation: Option<vantage_core::state::OperationKind>,
    pub ahead_count: i32,
    pub behind_count: i32,
    /// The checked-out branch tracks a remote branch, so `Push` needs no
    /// `--set-upstream` and `Pull` has something to pull from.
    pub has_upstream: bool,
    /// HEAD is not on a branch (`git checkout <sha>`), so there is no branch
    /// name to push or publish.
    pub is_detached: bool,
    pub last_activity_label: String,
    pub last_activity_minutes: i64,
    /// Whole minutes since the user last opened this repository, if ever.
    /// `None` sorts by commit activity instead.
    pub last_opened_minutes: Option<i64>,
    pub uncommitted_files: Vec<ChangedFile>,
    /// Lazily loaded for the selected repository; empty in overview snapshots.
    pub branches: Vec<BranchInfo>,
    /// Lazily loaded for the selected repository; empty in overview snapshots.
    pub recent_commits: Vec<CommitEntry>,
    /// Every local tag of the selected repository. Loaded with its details.
    pub tags: Vec<TagInfo>,
    /// Worktrees sharing this repository, primary checkout first. Loaded with
    /// the selected repository's details, not during the overview scan.
    pub worktrees: Vec<vantage_core::git::worktrees::WorktreeInfo>,
    /// True when the repository's attributes or LFS metadata mention LFS.
    pub uses_lfs: bool,
    /// Lazily loaded LFS status for the selected repository.
    pub lfs: Option<LfsInfo>,
    /// Lazily loaded submodule entries for the selected repository.
    pub submodules: Vec<SubmoduleEntry>,
    /// Full SHAs of commits reachable from HEAD that the upstream does not
    /// have — or, when the branch tracks nothing, that no remote has.
    ///
    /// This is the actual range (`@{upstream}..HEAD` / `HEAD --not --remotes`),
    /// not the newest N rows: on a diverged branch an upstream commit can sit
    /// between two local ones in the log. A repository with no remote has
    /// nothing to push to, so the set is empty.
    pub local_only_commits: HashSet<String>,
}

impl Repository {
    /// Paths git reports as unmerged in this working tree.
    pub fn conflict_files(&self) -> impl Iterator<Item = &ChangedFile> {
        self.uncommitted_files
            .iter()
            .filter(|file| file.status == FileChangeStatus::Conflicted)
    }

    /// Number of unmerged paths blocking a commit or the operation's Continue.
    pub fn conflict_count(&self) -> usize {
        self.conflict_files().count()
    }

    /// Whether this commit has not reached the upstream (or, on a branch that
    /// tracks nothing, any remote). A repository with no remote has nothing to
    /// push to, so it gets no badges.
    pub fn commit_is_local_only(&self, commit: &CommitEntry) -> bool {
        self.has_remote && self.local_only_commits.contains(&commit.full_sha)
    }

    /// Number of local-only commits at the top of the newest-first list.
    ///
    /// The divider belongs after this run. It is deliberately not the size of
    /// [`Self::local_only_commits`]: history can interleave a pushed commit
    /// between two local ones, and positioning by the total count would label
    /// that pushed commit as local. The per-row badge remains the source of
    /// truth for every commit.
    pub fn local_only_prefix_len(&self) -> usize {
        self.recent_commits
            .iter()
            .take_while(|commit| self.commit_is_local_only(commit))
            .count()
    }

    /// Whether the tip commit can be undone safely: HEAD is on a branch, there
    /// is a parent to reset to, and the commit has not reached a remote.
    ///
    /// A repository with no remote has nothing published, so its tip is
    /// undoable. The engine re-checks the pushed state under the repository
    /// lock; this is only the menu's gate.
    pub fn can_undo_tip(&self) -> bool {
        if self.is_detached || self.recent_commits.len() < 2 {
            return false;
        }
        let Some(tip) = self.recent_commits.first() else {
            return false;
        };
        !self.has_remote || self.commit_is_local_only(tip)
    }

    /// Why `Push`/`Publish` cannot run, beyond the busy and remote checks.
    ///
    /// A detached HEAD has no branch to send, and `git push -u origin HEAD`
    /// would create or target a remote branch literally named `HEAD` instead
    /// of publishing the user's work.
    pub fn push_blocked_reason(&self) -> Option<&'static str> {
        self.is_detached
            .then_some("HEAD is detached. Check out a branch before pushing.")
    }

    /// `RepoSyncState` drives the Working Tree cell (see StatusText.tsx).
    pub fn needs_attention(&self) -> bool {
        matches!(
            self.sync_state,
            RepoSyncState::Conflict | RepoSyncState::Behind
        ) || !self.uncommitted_files.is_empty()
    }

    /// Tags that point at this commit, in tag-list order.
    ///
    /// [`TagInfo::target`] is the peeled commit SHA, so an annotated tag matches
    /// the commit row it decorates rather than the tag object.
    pub fn tags_for_commit(&self, full_sha: &str) -> Vec<&TagInfo> {
        self.tags
            .iter()
            .filter(|tag| tag.target == full_sha)
            .collect()
    }

    /// Whether a tag with this exact name exists locally.
    ///
    /// Part of the tag model API; the Tags UI currently matches tags through
    /// [`Self::tags_for_commit`].
    #[allow(dead_code)]
    pub fn has_tag(&self, name: &str) -> bool {
        self.tags.iter().any(|tag| tag.name == name)
    }
}

/// Helpers used by the status cell and the pending-changes list.
pub fn file_status_code(status: FileChangeStatus) -> &'static str {
    match status {
        FileChangeStatus::Modified => "M",
        FileChangeStatus::Added => "A",
        FileChangeStatus::Deleted => "D",
        FileChangeStatus::Untracked => "?",
        FileChangeStatus::Conflicted => "!",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str) -> CommitEntry {
        CommitEntry {
            sha: sha.chars().take(7).collect(),
            full_sha: sha.to_string(),
            message: format!("subject of {sha}"),
            body: format!("body of {sha}"),
            author: "QA".to_string(),
            author_email: "qa@example.com".to_string(),
            relative_time: "just now".to_string(),
            is_merge: false,
            has_parent: true,
        }
    }

    fn repo(has_remote: bool, has_upstream: bool) -> Repository {
        Repository {
            id: "repo-1".to_string(),
            name: "fixture".to_string(),
            alias: None,
            workspace: "Ungrouped".to_string(),
            local_path: "/tmp/fixture".to_string(),
            head_sha: Some("abc123".to_string()),
            has_remote,
            stash_count: 0,
            current_branch: "main".to_string(),
            branch_count: 0,
            worktree_count: 0,
            author: None,
            sync_state: RepoSyncState::Ahead,
            operation: None,
            ahead_count: 0,
            behind_count: 0,
            has_upstream,
            is_detached: false,
            last_activity_label: "just now".to_string(),
            last_activity_minutes: 0,
            last_opened_minutes: None,
            uncommitted_files: Vec::new(),
            branches: Vec::new(),
            recent_commits: Vec::new(),
            tags: Vec::new(),
            worktrees: Vec::new(),
            uses_lfs: false,
            lfs: None,
            submodules: Vec::new(),
            local_only_commits: HashSet::new(),
        }
    }

    #[test]
    fn ahead_only_commits_are_marked_by_sha() {
        let mut repo = repo(true, true);
        repo.recent_commits = vec![
            commit("cccccccccccccccccccccccccccccccccccccccc"),
            commit("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ];
        repo.local_only_commits = repo.recent_commits[..2]
            .iter()
            .map(|commit| commit.full_sha.clone())
            .collect();

        assert!(repo.commit_is_local_only(&repo.recent_commits[0]));
        assert!(repo.commit_is_local_only(&repo.recent_commits[1]));
        assert!(
            !repo.commit_is_local_only(&repo.recent_commits[2]),
            "everything older is on the upstream"
        );
        assert_eq!(
            repo.local_only_prefix_len(),
            2,
            "the divider follows the leading run"
        );
    }

    #[test]
    fn diverged_history_marks_only_the_commits_absent_from_upstream() {
        // Local:   aaaaaaa - bbbbbbb - ddddddd (HEAD, merge)
        // Upstream: aaaaaaa - ccccccc
        // `ddddddd` and `bbbbbbb` are local; `ccccccc` is already upstream but
        // sorts between them in the newest-first log.
        let mut repo = repo(true, true);
        repo.recent_commits = vec![
            commit("dddddddddddddddddddddddddddddddddddddddd"),
            commit("cccccccccccccccccccccccccccccccccccccccc"),
            commit("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ];
        repo.local_only_commits = [
            "dddddddddddddddddddddddddddddddddddddddd",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ]
        .iter()
        .map(|sha| sha.to_string())
        .collect();

        assert!(repo.commit_is_local_only(&repo.recent_commits[0]));
        assert!(
            !repo.commit_is_local_only(&repo.recent_commits[1]),
            "an upstream commit between two local ones must not be marked"
        );
        assert!(repo.commit_is_local_only(&repo.recent_commits[2]));
        assert!(!repo.commit_is_local_only(&repo.recent_commits[3]));
        assert_eq!(
            repo.local_only_prefix_len(),
            1,
            "the divider stops at the first pushed commit; badges mark the rest"
        );
    }

    #[test]
    fn a_fully_pushed_branch_has_no_local_commits() {
        let mut repo = repo(true, true);
        repo.recent_commits = vec![commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")];
        assert!(!repo.commit_is_local_only(&repo.recent_commits[0]));
        assert_eq!(repo.local_only_prefix_len(), 0);
    }

    #[test]
    fn a_branch_without_an_upstream_uses_the_all_remotes_set() {
        let mut repo = repo(true, false);
        repo.recent_commits = vec![
            commit("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ];
        // `HEAD --not --remotes`: neither commit is on any remote yet, so both
        // are local even though the branch tracks nothing.
        repo.local_only_commits = repo
            .recent_commits
            .iter()
            .map(|commit| commit.full_sha.clone())
            .collect();

        assert!(repo.commit_is_local_only(&repo.recent_commits[0]));
        assert!(repo.commit_is_local_only(&repo.recent_commits[1]));
        assert_eq!(repo.local_only_prefix_len(), 2);
    }

    #[test]
    fn a_repository_without_a_remote_has_nothing_to_push() {
        let mut repo = repo(false, false);
        repo.recent_commits = vec![
            commit("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ];
        // Even a stale/hand-built set must not produce badges without a push
        // target.
        repo.local_only_commits = repo
            .recent_commits
            .iter()
            .map(|commit| commit.full_sha.clone())
            .collect();

        assert!(!repo.commit_is_local_only(&repo.recent_commits[0]));
        assert!(!repo.commit_is_local_only(&repo.recent_commits[1]));
        assert_eq!(repo.local_only_prefix_len(), 0);
    }

    fn repo_with_history(has_remote: bool) -> Repository {
        let mut repo = repo(has_remote, has_remote);
        repo.recent_commits = vec![
            commit("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            commit("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ];
        repo
    }

    #[test]
    fn a_repository_without_a_remote_can_undo_its_tip() {
        assert!(repo_with_history(false).can_undo_tip());
    }

    #[test]
    fn an_unpushed_tip_can_be_undone() {
        let mut repo = repo_with_history(true);
        repo.local_only_commits
            .insert(repo.recent_commits[0].full_sha.clone());
        assert!(repo.can_undo_tip());
    }

    #[test]
    fn a_pushed_tip_cannot_be_undone() {
        assert!(!repo_with_history(true).can_undo_tip());
    }

    #[test]
    fn a_detached_head_or_single_commit_cannot_be_undone() {
        let mut detached = repo_with_history(false);
        detached.is_detached = true;
        assert!(!detached.can_undo_tip(), "detached HEAD has no branch tip");

        let mut single = repo_with_history(false);
        single.recent_commits.truncate(1);
        assert!(!single.can_undo_tip(), "the root commit has no parent");
    }

    #[test]
    fn a_detached_head_blocks_push_with_an_actionable_reason() {
        let mut repo = repo(true, true);
        repo.is_detached = true;
        assert_eq!(
            repo.push_blocked_reason(),
            Some("HEAD is detached. Check out a branch before pushing.")
        );
    }

    #[test]
    fn an_attached_branch_has_no_push_blocker() {
        let repo = repo(true, true);
        assert_eq!(repo.push_blocked_reason(), None);
    }

    fn tag(name: &str, target: &str, annotated: bool) -> TagInfo {
        TagInfo {
            name: name.to_string(),
            target: target.to_string(),
            annotated,
            message: annotated.then(|| format!("{name} message")),
            date: None,
        }
    }

    #[test]
    fn tags_match_a_commit_by_their_peeled_target() {
        let mut repo = repo(true, true);
        repo.tags = vec![
            tag("v1.0", "aaaaaaaa", false),
            tag("release/1.0", "aaaaaaaa", true),
            tag("v2.0", "bbbbbbbb", false),
        ];

        let at_first = repo.tags_for_commit("aaaaaaaa");
        assert_eq!(
            at_first
                .iter()
                .map(|tag| tag.name.as_str())
                .collect::<Vec<_>>(),
            vec!["v1.0", "release/1.0"],
            "annotated tags match the commit they peel to"
        );
        assert!(repo.tags_for_commit("cccccccc").is_empty());

        assert!(repo.has_tag("v2.0"));
        assert!(!repo.has_tag("v2"));
    }

    fn changed_file(path: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_string(),
            status: FileChangeStatus::Modified,
            additions: 1,
            deletions: 0,
            orig_path: None,
            staged: false,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        }
    }

    #[test]
    fn conflict_count_only_counts_unmerged_files() {
        let mut repo = repo(true, true);
        repo.uncommitted_files = vec![
            changed_file("a.rs"),
            ChangedFile {
                status: FileChangeStatus::Conflicted,
                ..changed_file("b.rs")
            },
            ChangedFile {
                status: FileChangeStatus::Conflicted,
                ..changed_file("c.rs")
            },
        ];
        assert_eq!(repo.conflict_count(), 2);
        assert_eq!(
            repo.conflict_files()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["b.rs", "c.rs"]
        );
    }

    fn repo_with_status(id: &str, state: RepoSyncState) -> Repository {
        let mut repo = repo(true, true);
        repo.id = id.to_string();
        repo.sync_state = state;
        repo
    }

    #[test]
    fn nav_counts_match_the_current_repository_list() {
        let clean = repo_with_status("clean", RepoSyncState::Clean);
        let mut dirty = repo_with_status("dirty", RepoSyncState::Modified);
        dirty.uncommitted_files = vec![changed_file("src/app.rs")];
        let mut behind = repo_with_status("behind", RepoSyncState::Behind);
        behind.behind_count = 2;
        let conflict = repo_with_status("conflict", RepoSyncState::Conflict);
        let mut ahead = repo_with_status("ahead", RepoSyncState::Ahead);
        ahead.ahead_count = 2;
        let repos = vec![clean, dirty, behind, conflict, ahead];

        assert_eq!(section_repo_count(NavSection::Overview, &repos), 5);
        assert_eq!(
            section_repo_count(NavSection::Attention, &repos),
            3,
            "conflict, behind and uncommitted rows need attention; unpushed work does not"
        );
        assert_eq!(
            section_repo_count(NavSection::Changes, &repos),
            1,
            "only uncommitted files count as pending changes"
        );
    }

    #[test]
    fn only_the_selected_destination_has_the_active_state() {
        let repos = vec![repo_with_status("clean", RepoSyncState::Clean)];
        let items = nav_items(&repos, NavSection::Changes);

        assert_eq!(
            items.map(|item| item.active),
            [false, false, true],
            "one active destination, in sidebar order"
        );
        assert_eq!(items.map(|item| item.section), NavSection::ALL);
    }

    #[test]
    fn nav_counts_follow_a_rescan() {
        let repos = vec![repo_with_status("clean", RepoSyncState::Clean)];
        assert_eq!(section_repo_count(NavSection::Overview, &repos), 1);
        assert_eq!(section_repo_count(NavSection::Attention, &repos), 0);
        assert_eq!(section_repo_count(NavSection::Changes, &repos), 0);

        // The engine scan replaces the rows wholesale; counts are derived from
        // this new list rather than stored.
        let mut rescanned = repo_with_status("dirty", RepoSyncState::Modified);
        rescanned.uncommitted_files = vec![changed_file("README.md")];
        let repos = vec![rescanned];

        assert_eq!(section_repo_count(NavSection::Overview, &repos), 1);
        assert_eq!(section_repo_count(NavSection::Attention, &repos), 1);
        assert_eq!(section_repo_count(NavSection::Changes, &repos), 1);
    }
}
