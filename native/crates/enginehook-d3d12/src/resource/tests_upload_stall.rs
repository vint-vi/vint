use super::*;

#[test]
fn the_report_names_queues_and_batches() {
    let mut e = EngineStall::default();
    e.queues[0] = QueueState { held: true, completed: 800, issued: 900, upload_fence_waited: 4000 };
    e.queues[2] = QueueState { held: true, completed: 5, issued: 7, upload_fence_waited: 1 };
    let mut out = String::new();
    write_queues(&mut out, &e);
    assert_eq!(out, "direct=800/900 up=4000; compute1=5/7 up=1; ");
    let mut out = String::new();
    write_pending(&mut out, &[
        PendingBatch { value: 4064, direct: 1, copy: 3 },
        PendingBatch { value: 4065, direct: 0, copy: 2 },
    ]);
    assert_eq!(out, "4064(1+3) 4065(0+2) ");
}
