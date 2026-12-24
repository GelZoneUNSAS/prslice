pub fn should_abort(attempt: u32, retry_limit: u32) -> bool {
    let limit = retry_limit.min(10);
    attempt >= limit
}
