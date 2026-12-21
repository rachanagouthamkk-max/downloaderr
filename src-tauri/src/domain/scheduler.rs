//! Pure queue planning.
//!
//! The engine describes the queue (tasks in priority order, their files and
//! the current network/storage/drive conditions) and `plan` answers two
//! questions:
//!
//! * which files should be transferring right now, and
//! * which tasks need a new status (e.g. "Paused by priority").
//!
//! The engine then starts/stops workers to match. Keeping this logic free of
//! I/O makes priority behaviour easy to test exhaustively.

use std::collections::{HashMap, HashSet};

use super::status::{FileStatus, ProviderKind, TaskStatus};

/// A downloading task may dip this far into its storage budget before it is
/// paused, so filesystem overhead does not make running tasks flap.
pub const RUNNING_STORAGE_SLACK: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(std_only), derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(not(std_only), serde(rename_all = "lowercase"))]
pub enum Mode {
    Sequential,
    Parallel,
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub mode: Mode,
    /// Parallel mode only: how many tasks may transfer at once.
    pub max_tasks: usize,
    pub max_files_per_task: usize,
    pub max_total_files: usize,
}

#[derive(Clone, Debug)]
pub struct PlanFile {
    pub id: i64,
    pub status: FileStatus,
    /// A worker is currently attached to this file.
    pub running: bool,
    /// False while a retry back-off is still pending.
    pub retry_ready: bool,
}

#[derive(Clone, Debug)]
pub struct PlanTask {
    pub id: i64,
    pub status: TaskStatus,
    pub provider: ProviderKind,
    /// Stable volume identifier of the destination drive.
    pub volume: String,
    /// Bytes still to download for all non-terminal files of this task.
    pub remaining_bytes: u64,
    /// Files in their download order.
    pub files: Vec<PlanFile>,
}

#[derive(Clone, Debug)]
pub struct Conditions {
    pub network_online: bool,
    pub offline_providers: HashSet<ProviderKind>,
    pub missing_volumes: HashSet<String>,
    /// Free bytes per volume. Volumes without an entry are not limited.
    pub free_bytes: HashMap<String, u64>,
    /// Minimum free space to keep on every drive.
    pub reserve_bytes: u64,
    /// When false, tasks paused by a condition become "Paused manually" once
    /// the condition clears instead of resuming on their own.
    pub auto_resume: bool,
}

impl Default for Conditions {
    fn default() -> Self {
        Conditions {
            network_online: true,
            offline_providers: HashSet::new(),
            missing_volumes: HashSet::new(),
            free_bytes: HashMap::new(),
            reserve_bytes: 0,
            auto_resume: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// (task id, file id) pairs that should be transferring.
    pub run: Vec<(i64, i64)>,
    /// Tasks whose status must change.
    pub status_changes: Vec<(i64, TaskStatus)>,
}

impl Plan {
    pub fn status_of(&self, task_id: i64) -> Option<TaskStatus> {
        self.status_changes
            .iter()
            .find(|(id, _)| *id == task_id)
            .map(|(_, s)| *s)
    }

    pub fn running_files_of(&self, task_id: i64) -> Vec<i64> {
        self.run
            .iter()
            .filter(|(t, _)| *t == task_id)
            .map(|(_, f)| *f)
            .collect()
    }
}

/// Tasks that do not fit on their destination drive, in priority order.
///
/// Space is handed out greedily from the highest-priority task down, so a
/// large low-priority task cannot starve a smaller urgent one, and every
/// queued task's remaining bytes are accounted for.
pub fn storage_blocked(tasks: &[PlanTask], cond: &Conditions) -> HashSet<i64> {
    let mut budgets: HashMap<&str, u64> = HashMap::new();
    let mut blocked = HashSet::new();
    for t in tasks {
        if t.status.is_terminal() || t.status == TaskStatus::PausedManual {
            continue;
        }
        if cond.missing_volumes.contains(&t.volume) {
            continue;
        }
        let Some(free) = cond.free_bytes.get(&t.volume) else {
            continue;
        };
        let budget = budgets
            .entry(t.volume.as_str())
            .or_insert_with(|| free.saturating_sub(cond.reserve_bytes));
        let slack = if t.status == TaskStatus::Downloading {
            RUNNING_STORAGE_SLACK
        } else {
            0
        };
        if t.remaining_bytes <= budget.saturating_add(slack) {
            *budget = budget.saturating_sub(t.remaining_bytes);
        } else {
            blocked.insert(t.id);
        }
    }
    blocked
}

fn block_reason(t: &PlanTask, cond: &Conditions, storage: &HashSet<i64>) -> Option<TaskStatus> {
    if cond.missing_volumes.contains(&t.volume) {
        return Some(TaskStatus::PausedDrive);
    }
    if !cond.network_online || cond.offline_providers.contains(&t.provider) {
        return Some(TaskStatus::PausedNetwork);
    }
    if storage.contains(&t.id) {
        return Some(TaskStatus::PausedStorage);
    }
    None
}

pub fn plan(tasks: &[PlanTask], limits: &Limits, cond: &Conditions) -> Plan {
    let storage = storage_blocked(tasks, cond);
    let task_slots = match limits.mode {
        Mode::Sequential => 1,
        Mode::Parallel => limits.max_tasks.max(1),
    };
    let per_task = limits.max_files_per_task.max(1);
    let total_cap = limits.max_total_files.max(1);

    let mut used_task_slots = 0usize;
    let mut used_files = 0usize;
    let mut out = Plan::default();

    for t in tasks {
        if t.status.is_terminal() || t.status == TaskStatus::PausedManual {
            continue;
        }

        let new_status = if let Some(reason) = block_reason(t, cond, &storage) {
            if reason == TaskStatus::PausedNetwork {
                // Only tasks that were actually transferring show the network
                // pause; waiting tasks simply keep waiting.
                match t.status {
                    TaskStatus::Downloading | TaskStatus::PausedNetwork => TaskStatus::PausedNetwork,
                    TaskStatus::PausedDrive | TaskStatus::PausedStorage => TaskStatus::Queued,
                    other => other,
                }
            } else {
                reason
            }
        } else if t.status.is_condition_pause() && !cond.auto_resume {
            TaskStatus::PausedManual
        } else {
            let pending: Vec<&PlanFile> = t.files.iter().filter(|f| f.status.is_pending()).collect();
            if pending.is_empty() {
                let waiting_on_user = t.files.iter().any(|f| {
                    matches!(f.status, FileStatus::PausedManual | FileStatus::NeedsPermission)
                });
                if waiting_on_user {
                    TaskStatus::PausedManual
                } else {
                    // Every file is terminal: the engine finalises the task.
                    t.status
                }
            } else {
                // Running files first (avoid churn), then queue order.
                let mut runnable: Vec<&PlanFile> = pending
                    .iter()
                    .copied()
                    .filter(|f| f.running || f.retry_ready)
                    .collect();
                runnable.sort_by_key(|f| if f.running { 0 } else { 1 });

                let room = per_task.min(total_cap.saturating_sub(used_files));
                let can_take_slot = used_task_slots < task_slots && (room > 0 || runnable.is_empty());
                if can_take_slot {
                    used_task_slots += 1;
                    for f in runnable.into_iter().take(room) {
                        out.run.push((t.id, f.id));
                        used_files += 1;
                    }
                    TaskStatus::Downloading
                } else {
                    match t.status {
                        TaskStatus::Downloading | TaskStatus::PausedPriority => TaskStatus::PausedPriority,
                        _ => TaskStatus::Queued,
                    }
                }
            }
        };

        if new_status != t.status {
            out.status_changes.push((t.id, new_status));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: ProviderKind = ProviderKind::Google;
    const O: ProviderKind = ProviderKind::OneDrive;

    fn file(id: i64, status: FileStatus) -> PlanFile {
        PlanFile {
            id,
            status,
            running: status == FileStatus::Downloading,
            retry_ready: true,
        }
    }

    fn task(id: i64, provider: ProviderKind, status: TaskStatus, files: Vec<PlanFile>) -> PlanTask {
        PlanTask {
            id,
            status,
            provider,
            volume: "vol-a".into(),
            remaining_bytes: 0,
            files,
        }
    }

    fn queued_files(base: i64, n: i64) -> Vec<PlanFile> {
        (0..n).map(|i| file(base + i, FileStatus::Queued)).collect()
    }

    fn seq(files_per_task: usize) -> Limits {
        Limits {
            mode: Mode::Sequential,
            max_tasks: 1,
            max_files_per_task: files_per_task,
            max_total_files: 8,
        }
    }

    fn par(max_tasks: usize, per_task: usize, total: usize) -> Limits {
        Limits {
            mode: Mode::Parallel,
            max_tasks,
            max_files_per_task: per_task,
            max_total_files: total,
        }
    }

    #[test]
    fn sequential_runs_only_first_task() {
        let tasks = vec![
            task(1, G, TaskStatus::Queued, queued_files(10, 5)),
            task(2, O, TaskStatus::Queued, queued_files(20, 5)),
        ];
        let p = plan(&tasks, &seq(3), &Conditions::default());
        assert_eq!(p.running_files_of(1), vec![10, 11, 12]);
        assert!(p.running_files_of(2).is_empty());
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
        assert_eq!(p.status_of(2), None, "task 2 keeps waiting in queue");
    }

    #[test]
    fn dragging_task_above_pauses_lower_by_priority() {
        // G1 is downloading; the user drags O2 above it.
        let g1 = task(
            1,
            G,
            TaskStatus::Downloading,
            vec![file(10, FileStatus::Downloading), file(11, FileStatus::Queued)],
        );
        let o2 = task(2, O, TaskStatus::Queued, queued_files(20, 2));
        let g3 = task(3, G, TaskStatus::Queued, queued_files(30, 2));
        let p = plan(&[o2, g1, g3], &seq(2), &Conditions::default());
        assert_eq!(p.status_of(2), Some(TaskStatus::Downloading));
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedPriority));
        assert_eq!(p.status_of(3), None);
        assert_eq!(p.running_files_of(2), vec![20, 21]);
        assert!(p.running_files_of(1).is_empty());
    }

    #[test]
    fn priority_paused_task_resumes_when_higher_finishes() {
        let o2 = task(2, O, TaskStatus::Completed, vec![file(20, FileStatus::Completed)]);
        let g1 = task(1, G, TaskStatus::PausedPriority, queued_files(10, 2));
        let p = plan(&[o2, g1], &seq(2), &Conditions::default());
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
        assert_eq!(p.running_files_of(1), vec![10, 11]);
    }

    #[test]
    fn manually_paused_task_stays_paused() {
        let g1 = task(1, G, TaskStatus::PausedManual, queued_files(10, 2));
        let g3 = task(3, G, TaskStatus::Queued, queued_files(30, 2));
        let p = plan(&[g1, g3], &seq(2), &Conditions::default());
        assert_eq!(p.status_of(1), None);
        assert!(p.running_files_of(1).is_empty());
        assert_eq!(p.status_of(3), Some(TaskStatus::Downloading));
    }

    #[test]
    fn reordering_never_touches_progress_or_terminal_tasks() {
        let done = task(5, G, TaskStatus::Completed, vec![file(50, FileStatus::Completed)]);
        let cancelled = task(6, O, TaskStatus::Cancelled, vec![file(60, FileStatus::Cancelled)]);
        let p = plan(&[done, cancelled], &seq(2), &Conditions::default());
        assert_eq!(p, Plan::default());
    }

    #[test]
    fn parallel_mode_respects_task_and_file_limits() {
        let tasks = vec![
            task(1, G, TaskStatus::Queued, queued_files(10, 5)),
            task(2, O, TaskStatus::Queued, queued_files(20, 5)),
            task(3, G, TaskStatus::Queued, queued_files(30, 5)),
        ];
        let p = plan(&tasks, &par(2, 3, 5), &Conditions::default());
        assert_eq!(p.running_files_of(1), vec![10, 11, 12]);
        assert_eq!(p.running_files_of(2), vec![20, 21], "total cap of 5 leaves 2");
        assert!(p.running_files_of(3).is_empty());
        assert_eq!(p.status_of(3), None);
    }

    #[test]
    fn parallel_mode_does_not_grant_slot_without_file_capacity() {
        let tasks = vec![
            task(1, G, TaskStatus::Queued, queued_files(10, 5)),
            task(2, O, TaskStatus::Downloading, vec![file(20, FileStatus::Downloading)]),
        ];
        let p = plan(&tasks, &par(3, 4, 4), &Conditions::default());
        assert_eq!(p.running_files_of(1).len(), 4);
        assert_eq!(p.status_of(2), Some(TaskStatus::PausedPriority));
    }

    #[test]
    fn parallel_higher_priority_gets_capacity_first() {
        let low = task(1, G, TaskStatus::Downloading, vec![
            file(10, FileStatus::Downloading),
            file(11, FileStatus::Downloading),
        ]);
        let high = task(2, O, TaskStatus::Queued, queued_files(20, 3));
        let p = plan(&[high, low], &par(2, 3, 4), &Conditions::default());
        assert_eq!(p.running_files_of(2), vec![20, 21, 22]);
        assert_eq!(p.running_files_of(1), vec![10], "only one total slot left");
        assert_eq!(p.status_of(1), None, "still downloading");
    }

    #[test]
    fn running_files_are_kept_before_new_ones() {
        let t = task(1, G, TaskStatus::Downloading, vec![
            file(10, FileStatus::Queued),
            file(11, FileStatus::Downloading),
            file(12, FileStatus::Queued),
        ]);
        let p = plan(&[t], &seq(1), &Conditions::default());
        assert_eq!(p.running_files_of(1), vec![11]);
    }

    #[test]
    fn files_waiting_for_retry_are_not_started() {
        let mut f = file(10, FileStatus::Queued);
        f.retry_ready = false;
        let t = task(1, G, TaskStatus::Queued, vec![f, file(11, FileStatus::Queued)]);
        let p = plan(&[t], &seq(3), &Conditions::default());
        assert_eq!(p.running_files_of(1), vec![11]);
    }

    #[test]
    fn manually_paused_files_are_skipped() {
        let t = task(1, G, TaskStatus::Queued, vec![
            file(10, FileStatus::PausedManual),
            file(11, FileStatus::Queued),
        ]);
        let p = plan(&[t], &seq(3), &Conditions::default());
        assert_eq!(p.running_files_of(1), vec![11]);
    }

    #[test]
    fn task_with_only_user_paused_files_becomes_paused_manual() {
        let t = task(1, G, TaskStatus::Downloading, vec![
            file(10, FileStatus::Completed),
            file(11, FileStatus::PausedManual),
        ]);
        let p = plan(&[t], &seq(3), &Conditions::default());
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedManual));
    }

    #[test]
    fn network_loss_pauses_active_tasks_and_starts_nothing() {
        let tasks = vec![
            task(1, G, TaskStatus::Downloading, vec![file(10, FileStatus::Downloading)]),
            task(2, O, TaskStatus::Queued, queued_files(20, 1)),
        ];
        let cond = Conditions {
            network_online: false,
            ..Conditions::default()
        };
        let p = plan(&tasks, &par(2, 2, 4), &cond);
        assert!(p.run.is_empty());
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedNetwork));
        assert_eq!(p.status_of(2), None);
    }

    #[test]
    fn network_restore_resumes_network_paused_tasks() {
        let tasks = vec![task(1, G, TaskStatus::PausedNetwork, queued_files(10, 1))];
        let p = plan(&tasks, &seq(2), &Conditions::default());
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
        assert_eq!(p.running_files_of(1), vec![10]);
    }

    #[test]
    fn provider_outage_only_affects_that_provider() {
        let tasks = vec![
            task(1, G, TaskStatus::Downloading, vec![file(10, FileStatus::Downloading)]),
            task(2, O, TaskStatus::Queued, queued_files(20, 1)),
        ];
        let mut cond = Conditions::default();
        cond.offline_providers.insert(G);
        let p = plan(&tasks, &seq(2), &cond);
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedNetwork));
        assert_eq!(p.status_of(2), Some(TaskStatus::Downloading));
    }

    #[test]
    fn auto_resume_off_turns_cleared_condition_into_manual_pause() {
        let tasks = vec![task(1, G, TaskStatus::PausedNetwork, queued_files(10, 1))];
        let cond = Conditions {
            auto_resume: false,
            ..Conditions::default()
        };
        let p = plan(&tasks, &seq(2), &cond);
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedManual));
        assert!(p.run.is_empty());
    }

    #[test]
    fn priority_pause_always_auto_resumes() {
        let tasks = vec![task(1, G, TaskStatus::PausedPriority, queued_files(10, 1))];
        let cond = Conditions {
            auto_resume: false,
            ..Conditions::default()
        };
        let p = plan(&tasks, &seq(2), &cond);
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
    }

    #[test]
    fn insufficient_storage_blocks_lower_priority_tasks_on_same_drive() {
        let mut a = task(1, G, TaskStatus::Queued, queued_files(10, 1));
        a.remaining_bytes = 60;
        let mut b = task(2, O, TaskStatus::Queued, queued_files(20, 1));
        b.remaining_bytes = 50;
        let mut c = task(3, G, TaskStatus::Queued, queued_files(30, 1));
        c.remaining_bytes = 20;
        c.volume = "vol-b".into();
        let mut cond = Conditions::default();
        cond.free_bytes.insert("vol-a".into(), 100);
        cond.free_bytes.insert("vol-b".into(), 30);
        cond.reserve_bytes = 10;
        let p = plan(&[a, b, c], &par(3, 1, 3), &cond);
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
        assert_eq!(p.status_of(2), Some(TaskStatus::PausedStorage));
        assert_eq!(p.status_of(3), Some(TaskStatus::Downloading));
    }

    #[test]
    fn storage_budget_skips_blocked_task_and_fits_smaller_ones() {
        let mut big = task(1, G, TaskStatus::Queued, queued_files(10, 1));
        big.remaining_bytes = 500;
        let mut small = task(2, G, TaskStatus::Queued, queued_files(20, 1));
        small.remaining_bytes = 40;
        let mut cond = Conditions::default();
        cond.free_bytes.insert("vol-a".into(), 100);
        let blocked = storage_blocked(&[big, small], &cond);
        assert!(blocked.contains(&1));
        assert!(!blocked.contains(&2));
    }

    #[test]
    fn storage_restored_resumes_task() {
        let mut a = task(1, G, TaskStatus::PausedStorage, queued_files(10, 1));
        a.remaining_bytes = 60;
        let mut cond = Conditions::default();
        cond.free_bytes.insert("vol-a".into(), 1000);
        let p = plan(&[a], &seq(1), &cond);
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
    }

    #[test]
    fn running_task_gets_slack_against_flapping() {
        let mut a = task(1, G, TaskStatus::Downloading, vec![file(10, FileStatus::Downloading)]);
        a.remaining_bytes = 100 + 1024;
        let mut cond = Conditions::default();
        cond.free_bytes.insert("vol-a".into(), 100);
        let p = plan(&[a], &seq(1), &cond);
        assert_eq!(p.status_of(1), None);
    }

    #[test]
    fn manual_pause_tasks_do_not_reserve_space() {
        let mut paused = task(1, G, TaskStatus::PausedManual, queued_files(10, 1));
        paused.remaining_bytes = 90;
        let mut next = task(2, G, TaskStatus::Queued, queued_files(20, 1));
        next.remaining_bytes = 90;
        let mut cond = Conditions::default();
        cond.free_bytes.insert("vol-a".into(), 100);
        let p = plan(&[paused, next], &seq(1), &cond);
        assert_eq!(p.status_of(2), Some(TaskStatus::Downloading));
    }

    #[test]
    fn disconnected_drive_pauses_tasks_targeting_it() {
        let tasks = vec![
            task(1, G, TaskStatus::Downloading, vec![file(10, FileStatus::Downloading)]),
            task(2, O, TaskStatus::Queued, queued_files(20, 1)),
        ];
        let mut cond = Conditions::default();
        cond.missing_volumes.insert("vol-a".into());
        let p = plan(&tasks, &par(2, 1, 2), &cond);
        assert!(p.run.is_empty());
        assert_eq!(p.status_of(1), Some(TaskStatus::PausedDrive));
        assert_eq!(p.status_of(2), Some(TaskStatus::PausedDrive));
    }

    #[test]
    fn reconnected_drive_resumes_tasks() {
        let tasks = vec![task(1, G, TaskStatus::PausedDrive, queued_files(10, 1))];
        let p = plan(&tasks, &seq(1), &Conditions::default());
        assert_eq!(p.status_of(1), Some(TaskStatus::Downloading));
    }

    #[test]
    fn retry_waiting_task_holds_its_slot_in_sequential_mode() {
        let mut f = file(10, FileStatus::Queued);
        f.retry_ready = false;
        let a = task(1, G, TaskStatus::Downloading, vec![f]);
        let b = task(2, G, TaskStatus::Queued, queued_files(20, 1));
        let p = plan(&[a, b], &seq(1), &Conditions::default());
        assert!(p.run.is_empty());
        assert_eq!(p.status_of(1), None);
        assert_eq!(p.status_of(2), None);
    }
}
