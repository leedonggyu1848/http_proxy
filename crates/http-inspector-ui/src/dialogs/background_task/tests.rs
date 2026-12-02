use std::sync::Arc;
use std::time::{Duration, Instant};

use http_inspector_app::Wake;

use super::{BackgroundTask, TaskPoll};

#[tokio::test]
#[expect(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "test polls the GUI background task adapter asynchronously"
)]
async fn polls_the_result_of_a_worker() -> std::io::Result<()> {
    let wake: Wake = Arc::new(|| {});
    let task = BackgroundTask::start_with_wake("test-background-task", &wake, || Ok(42));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match task.poll() {
            TaskPoll::Ready(result) => {
                assert_eq!(result?, 42);
                return Ok(());
            }
            TaskPoll::Pending if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            TaskPoll::Pending => return Err(std::io::Error::other("test worker timed out")),
            TaskPoll::Disconnected => {
                return Err(std::io::Error::other("test worker disconnected"));
            }
        }
    }
}

#[test]
fn polls_a_spawn_failure_as_a_result() {
    let (task, starter) = BackgroundTask::deferred();
    let wake: Wake = Arc::new(|| {});
    starter.start_with(
        &wake,
        |_| Ok(()),
        |_| Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "test")),
    );
    assert!(matches!(
        task.poll(),
        TaskPoll::Ready(Err(error)) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn distinguishes_a_pending_task_from_a_dropped_sender() {
    let (task, starter) = BackgroundTask::<()>::deferred();
    assert!(matches!(task.poll(), TaskPoll::Pending));
    drop(starter);
    assert!(matches!(task.poll(), TaskPoll::Disconnected));
}
