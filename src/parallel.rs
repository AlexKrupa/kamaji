pub type Task<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>;

/// A drop of the returned future aborts the tasks.
pub async fn parallel<T: Send + 'static>(tasks: Vec<Task<T>>) -> Vec<T> {
    let mut set = tokio::task::JoinSet::new();
    let count = tasks.len();
    for (index, task) in tasks.into_iter().enumerate() {
        set.spawn(async move { (index, task.await) });
    }
    let mut results: Vec<Option<T>> = (0..count).map(|_| None).collect();
    while let Some(joined) = set.join_next().await {
        let (index, result) = joined.expect("a check task does not panic");
        results[index] = Some(result);
    }
    results
        .into_iter()
        .map(|result| result.expect("each task gives a result"))
        .collect()
}
