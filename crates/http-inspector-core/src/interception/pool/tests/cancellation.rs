use super::*;

#[tokio::test]
async fn evicts_http2_after_cancelled_checkout_drops() -> Result<(), Box<dyn std::error::Error>> {
    let (fresh, server_task) = open_http2_pair().await?;
    let key = PoolKey::plain(&Authority::from_static("localhost"), 80);
    let pool = UpstreamPool::new(1, Duration::from_millis(20));
    pool.register_shared(key.clone(), &fresh);

    let cancelled = pool.checkout(&key).await.ok_or("shared checkout missing")?;
    drop(cancelled);
    drop(fresh);

    tokio::time::sleep(Duration::from_millis(25)).await;
    pool.evict_expired();
    assert!(pool.checkout(&key).await.is_none());
    server_task.abort();
    Ok(())
}
