/// A drop of the returned future aborts the tasks.
pub async fn parallel<T: Send + 'static>(tasks: Vec<impl Future<Output = T> + Send + 'static>) -> Vec<T> {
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

/// Runs all tasks to their end, then gives the first error in the order of `tasks`.
pub async fn try_parallel<T: Send + 'static, E: Send + 'static>(
    tasks: Vec<impl Future<Output = Result<T, E>> + Send + 'static>,
) -> Result<Vec<T>, E> {
    parallel(tasks).await.into_iter().collect()
}
