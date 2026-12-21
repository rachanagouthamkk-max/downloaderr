//! End-to-end engine tests against a local HTTP server: downloads, pause and
//! resume, network loss, storage, drives, priority and cancellation cleanup.

mod support;

use std::sync::atomic::Ordering;
use std::time::Duration;

use downloaderr_lib::domain::scheduler::Mode;
use downloaderr_lib::domain::status::{FileStatus, TaskStatus};
use support::*;

const T: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_a_single_file_in_original_format() {
    let data = pattern(300_000, 1);
    let h = harness("single", vec![("clip1", data.clone(), false)]).await;
    let id = h.add(&["clip1"]).await;
    wait_until("task completed", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("clip1")).unwrap(), data);
    assert!(!h.part_path("clip1").exists(), "no partial file left behind");
    let task = h.task(id);
    assert_eq!(task.code, "G1");
    assert_eq!(task.downloaded_bytes, task.total_bytes);
    assert!(h.sink.toast_kinds().contains(&"task_completed".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_multiple_files_without_zipping() {
    let a = pattern(120_000, 2);
    let b = pattern(250_000, 3);
    let c = pattern(10, 4);
    let h = harness("multi", vec![("a", a.clone(), false), ("b", b.clone(), false), ("c", c.clone(), false)]).await;
    let id = h.add(&["a", "b", "c"]).await;
    wait_until("task completed", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("a")).unwrap(), a);
    assert_eq!(std::fs::read(h.final_path("b")).unwrap(), b);
    assert_eq!(std::fs::read(h.final_path("c")).unwrap(), c);
    let zips = std::fs::read_dir(h.dest.join("Shoot"))
        .unwrap()
        .filter(|e| e.as_ref().unwrap().path().extension().map_or(false, |x| x == "zip"))
        .count();
    assert_eq!(zips, 0);
    assert_eq!(h.task(id).completed_files, 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_large_files_to_disk() {
    let data = pattern(24 * 1024 * 1024, 5);
    let h = harness("large", vec![("big", data.clone(), false)]).await;
    let id = h.add(&["big"]).await;
    wait_until("large file completed", Duration::from_secs(60), || h.task(id).status == TaskStatus::Completed).await;
    let got = std::fs::read(h.final_path("big")).unwrap();
    assert_eq!(got.len(), data.len());
    assert!(got == data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_keeps_partial_data_and_resume_uses_range() {
    let data = pattern(3 * 1024 * 1024, 6);
    let h = harness("pause", vec![("slow", data.clone(), true)]).await;
    let id = h.add(&["slow"]).await;
    wait_until("partial bytes on disk", T, || file_len(&h.part_path("slow")) > 64 * 1024).await;
    h.engine.pause_task(id).unwrap();
    wait_until("paused and idle", T, || {
        let t = h.task(id);
        t.status == TaskStatus::PausedManual && t.active_files == 0
    })
    .await;
    let kept = file_len(&h.part_path("slow"));
    assert!(kept > 0 && kept < data.len() as u64, "partial data preserved ({kept})");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.task(id).status, TaskStatus::PausedManual, "manual pause holds");

    h.engine.resume_task(id).unwrap();
    wait_until("completed after resume", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("slow")).unwrap(), data);
    let ranged = h
        .server
        .hits_for("/files/slow")
        .iter()
        .any(|hit| hit.range.as_deref().map_or(false, |r| r != "bytes=0-"));
    assert!(ranged, "resume used an HTTP Range request");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recovers_after_network_interruption() {
    let data = pattern(800_000, 7);
    let h = harness("netdrop", vec![("net", data.clone(), false)]).await;
    h.server.update("/files/net", |s| s.drop_after = Some(300_000));
    let id = h.add(&["net"]).await;
    wait_until("completed after drop", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("net")).unwrap(), data);
    assert!(h.server.hits_for("/files/net").len() >= 2, "a second, resuming request was made");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_loss_pauses_and_restore_resumes() {
    let data = pattern(2 * 1024 * 1024, 8);
    let h = harness("offline", vec![("off", data.clone(), true)]).await;
    let id = h.add(&["off"]).await;
    wait_until("downloading", T, || file_len(&h.part_path("off")) > 0).await;
    h.network.online.store(false, Ordering::SeqCst);
    wait_until("paused for network", T, || h.task(id).status == TaskStatus::PausedNetwork).await;
    assert!(h.part_path("off").exists(), "partial data kept on network pause");
    assert!(h.sink.toast_kinds().contains(&"network_lost".to_string()));
    h.network.online.store(true, Ordering::SeqCst);
    wait_until("completed after restore", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("off")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn insufficient_storage_blocks_then_resumes() {
    let data = pattern(400_000, 9);
    let h = harness("storage", vec![("st", data.clone(), false)]).await;
    h.volumes.available.store(100_000, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let id = h.add(&["st"]).await;
    wait_until("paused for storage", T, || h.task(id).status == TaskStatus::PausedStorage).await;
    assert!(!h.part_path("st").exists(), "nothing started");
    assert!(h.sink.toast_kinds().contains(&"storage_insufficient".to_string()));
    h.volumes.available.store(10 * 1024 * 1024 * 1024, Ordering::SeqCst);
    wait_until("completed with space", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("st")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drive_disconnect_pauses_and_reconnect_resumes() {
    let data = pattern(3 * 1024 * 1024, 10);
    let h = harness("drive", vec![("dr", data.clone(), true)]).await;
    let id = h.add(&["dr"]).await;
    wait_until("downloading", T, || file_len(&h.part_path("dr")) > 0).await;
    h.volumes.connected.store(false, Ordering::SeqCst);
    wait_until("paused for drive", T, || {
        let t = h.task(id);
        t.status == TaskStatus::PausedDrive && t.active_files == 0
    })
    .await;
    assert!(h.part_path("dr").exists(), "partial data preserved");
    assert!(h.sink.toast_kinds().contains(&"drive_disconnected".to_string()));
    h.volumes.connected.store(true, Ordering::SeqCst);
    wait_until("completed after reconnect", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("dr")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_file_deletes_only_its_partial_file() {
    let slow = pattern(4 * 1024 * 1024, 11);
    let quick = pattern(50_000, 12);
    let h = harness("cancelfile", vec![("quick", quick.clone(), false), ("slow", slow, true)]).await;
    std::fs::write(h.dest.join("unrelated.txt"), b"keep me").unwrap();
    let id = h.add(&["quick", "slow"]).await;
    wait_until("quick done, slow partial", T, || {
        h.final_path("quick").exists() && file_len(&h.part_path("slow")) > 0
    })
    .await;
    let slow_file = h.file(id, "slow.MOV");
    h.engine.cancel_file(slow_file.id).await.unwrap();

    assert!(!h.part_path("slow").exists(), "cancelled partial deleted");
    assert_eq!(std::fs::read(h.final_path("quick")).unwrap(), quick, "completed file kept");
    assert_eq!(std::fs::read(h.dest.join("unrelated.txt")).unwrap(), b"keep me");
    assert!(h.dest.exists());
    assert_eq!(h.file(id, "slow.MOV").status, FileStatus::Cancelled);
    wait_until("task finished", T, || h.task(id).status == TaskStatus::Completed).await;
    assert!(h.sink.toast_kinds().contains(&"file_cancelled".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_task_deletes_incomplete_files_and_keeps_completed() {
    let h = harness(
        "canceltask",
        vec![
            ("done", pattern(40_000, 13), false),
            ("s1", pattern(4 * 1024 * 1024, 14), true),
            ("s2", pattern(4 * 1024 * 1024, 15), true),
        ],
    )
    .await;
    let mut s = h.engine.settings();
    s.max_files_per_task = 3;
    s.max_total_files = 3;
    h.engine.update_settings(s).unwrap();
    std::fs::write(h.dest.join("unrelated.txt"), b"keep me").unwrap();
    let id = h.add(&["done", "s1", "s2"]).await;
    wait_until("one done, others writing", T, || {
        h.final_path("done").exists() && file_len(&h.part_path("s1")) > 0 && file_len(&h.part_path("s2")) > 0
    })
    .await;

    h.engine.cancel_task(id).await.unwrap();
    assert_eq!(h.task(id).status, TaskStatus::Cancelled);
    assert!(!h.part_path("s1").exists());
    assert!(!h.part_path("s2").exists());
    assert!(h.final_path("done").exists(), "completed file kept");
    assert!(h.dest.join("unrelated.txt").exists(), "unrelated file kept");
    assert!(h.dest.join("Shoot").exists(), "folder with a completed file kept");
    assert!(h.dest.exists(), "destination kept");
    let deletes = h.server.all_hits().iter().filter(|h| h.method == "DELETE").count();
    assert_eq!(deletes, 0, "no cloud deletion requests");
    assert!(h.sink.toast_kinds().contains(&"task_cancelled".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_while_drive_disconnected_defers_cleanup() {
    let h = harness("pendingclean", vec![("p", pattern(4 * 1024 * 1024, 16), true)]).await;
    let id = h.add(&["p"]).await;
    wait_until("partial", T, || file_len(&h.part_path("p")) > 0).await;
    h.volumes.connected.store(false, Ordering::SeqCst);
    wait_until("drive pause", T, || h.task(id).active_files == 0 && h.task(id).status == TaskStatus::PausedDrive).await;

    let f = h.file(id, "p.MOV");
    h.engine.cancel_file(f.id).await.unwrap();
    assert!(h.part_path("p").exists(), "nothing deleted while the drive is away");
    assert!(h.sink.toast_kinds().contains(&"cleanup_pending".to_string()));

    h.volumes.connected.store(true, Ordering::SeqCst);
    wait_until("cleanup after reconnect", T, || !h.part_path("p").exists()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_never_deletes_partial_data() {
    let h = harness("pausekeep", vec![("k", pattern(4 * 1024 * 1024, 17), true)]).await;
    let id = h.add(&["k"]).await;
    wait_until("partial", T, || file_len(&h.part_path("k")) > 0).await;
    h.engine.pause_all().unwrap();
    wait_until("idle", T, || h.task(id).active_files == 0).await;
    let len = file_len(&h.part_path("k"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(h.part_path("k").exists());
    assert!(file_len(&h.part_path("k")) >= len);
    assert_eq!(h.task(id).status, TaskStatus::PausedManual);
    assert!(h.engine.settings().global_paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn global_pause_blocks_new_tasks_and_resume_all_restarts() {
    let h = harness("global", vec![("g1", pattern(200_000, 18), false), ("g2", pattern(200_000, 19), false)]).await;
    h.engine.pause_all().unwrap();
    let a = h.add(&["g1"]).await;
    let b = h.add(&["g2"]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.task(a).status, TaskStatus::PausedManual);
    assert_eq!(h.task(b).status, TaskStatus::PausedManual);
    assert!(!h.part_path("g1").exists());
    h.engine.resume_all().unwrap();
    wait_until("both done", T, || {
        h.task(a).status == TaskStatus::Completed && h.task(b).status == TaskStatus::Completed
    })
    .await;
    assert!(!h.engine.settings().global_paused);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sequential_mode_runs_one_task_at_a_time() {
    let h = harness("sequential", vec![("q1", pattern(2 * 1024 * 1024, 20), true), ("q2", pattern(2 * 1024 * 1024, 21), true)]).await;
    let mut s = h.engine.settings();
    s.mode = Mode::Sequential;
    h.engine.update_settings(s).unwrap();
    let a = h.add(&["q1"]).await;
    let b = h.add(&["q2"]).await;
    wait_until("first running", T, || h.task(a).status == TaskStatus::Downloading).await;
    assert_eq!(h.task(b).status, TaskStatus::Queued);
    assert!(!h.part_path("q2").exists());
    wait_until("both done", Duration::from_secs(40), || {
        h.task(a).status == TaskStatus::Completed && h.task(b).status == TaskStatus::Completed
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_mode_runs_tasks_together() {
    let h = harness("parallel", vec![("p1", pattern(2 * 1024 * 1024, 22), true), ("p2", pattern(2 * 1024 * 1024, 23), true)]).await;
    let mut s = h.engine.settings();
    s.mode = Mode::Parallel;
    s.max_tasks = 2;
    s.max_total_files = 4;
    h.engine.update_settings(s).unwrap();
    let a = h.add(&["p1"]).await;
    let b = h.add(&["p2"]).await;
    wait_until("both running", T, || {
        h.task(a).status == TaskStatus::Downloading && h.task(b).status == TaskStatus::Downloading
    })
    .await;
    wait_until("both done", T, || {
        h.task(a).status == TaskStatus::Completed && h.task(b).status == TaskStatus::Completed
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dragging_a_task_up_pauses_the_lower_one_by_priority() {
    let h = harness(
        "priority",
        vec![("low", pattern(4 * 1024 * 1024, 24), true), ("high", pattern(1024 * 1024, 25), true)],
    )
    .await;
    let g1 = h.add(&["low"]).await;
    let o2 = h.add(&["high"]).await;
    wait_until("G1 downloading", T, || file_len(&h.part_path("low")) > 0).await;

    h.engine.move_task(o2, 0).unwrap();
    wait_until("priority swap", T, || {
        h.task(o2).status == TaskStatus::Downloading && h.task(g1).status == TaskStatus::PausedPriority
    })
    .await;
    let kept = file_len(&h.part_path("low"));
    assert!(kept > 0, "G1 progress preserved");
    assert_eq!(h.engine.snapshot().tasks[0].id, o2, "order persisted in queue");

    wait_until("O2 done, G1 resumes", Duration::from_secs(40), || {
        h.task(o2).status == TaskStatus::Completed && h.task(g1).status != TaskStatus::PausedPriority
    })
    .await;
    wait_until("G1 done", Duration::from_secs(40), || h.task(g1).status == TaskStatus::Completed).await;
    let resumed_with_range = h
        .server
        .hits_for("/files/low")
        .iter()
        .any(|hit| hit.range.is_some());
    assert!(resumed_with_range, "G1 resumed rather than restarting");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn manual_pause_survives_priority_changes() {
    let h = harness("manualprio", vec![("m1", pattern(1024 * 1024, 26), true), ("m2", pattern(200_000, 27), false)]).await;
    let a = h.add(&["m1"]).await;
    h.engine.pause_task(a).unwrap();
    let b = h.add(&["m2"]).await;
    h.engine.move_task(b, 0).unwrap();
    wait_until("b done", T, || h.task(b).status == TaskStatus::Completed).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.task(a).status, TaskStatus::PausedManual);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_file_can_be_retried_alone() {
    let data = pattern(100_000, 28);
    let h = harness("retry", vec![("ok", pattern(10_000, 29), false), ("bad", data.clone(), false)]).await;
    let mut s = h.engine.settings();
    s.retry_attempts = 0;
    h.engine.update_settings(s).unwrap();
    h.server.update("/files/bad", |s| s.status_once = Some(404));
    let id = h.add(&["ok", "bad"]).await;
    wait_until("task failed", T, || h.task(id).status == TaskStatus::Failed).await;
    let ok = h.file(id, "ok.MOV");
    assert_eq!(ok.status, FileStatus::Completed, "ok.MOV should finish (error: {:?})", ok.error);
    let bad = h.file(id, "bad.MOV");
    assert_eq!(bad.status, FileStatus::Failed);
    h.engine.retry_file(bad.id).unwrap();
    wait_until("retried and done", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("bad")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn existing_files_are_never_overwritten_without_permission() {
    let data = pattern(30_000, 30);
    let h = harness("conflict", vec![("dup", data.clone(), false)]).await;
    std::fs::create_dir_all(h.dest.join("Shoot")).unwrap();
    std::fs::write(h.final_path("dup"), b"original").unwrap();
    let id = h.add(&["dup"]).await;
    wait_until("done", T, || h.task(id).status == TaskStatus::Completed).await;
    assert_eq!(std::fs::read(h.final_path("dup")).unwrap(), b"original");
    assert_eq!(std::fs::read(h.dest.join("Shoot").join("dup (1).MOV")).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_ids_are_sequential_per_provider_and_renames_keep_them() {
    let h = harness("ids", vec![("x", pattern(1000, 31), false), ("y", pattern(1000, 32), false)]).await;
    let a = h.add(&["x"]).await;
    let b = h.add(&["y"]).await;
    assert_eq!(h.task(a).code, "G1");
    assert_eq!(h.task(b).code, "G2");
    h.engine.rename_task(a, "Video project").unwrap();
    assert_eq!(h.task(a).name, "Video project");
    assert_eq!(h.task(a).code, "G1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_completed_task_keeps_its_files() {
    let data = pattern(20_000, 33);
    let h = harness("remove", vec![("r", data.clone(), false)]).await;
    let id = h.add(&["r"]).await;
    wait_until("done", T, || h.task(id).status == TaskStatus::Completed).await;
    h.engine.remove_task(id).unwrap();
    assert!(h.engine.snapshot().tasks.iter().all(|t| t.id != id));
    assert_eq!(std::fs::read(h.final_path("r")).unwrap(), data);
}
