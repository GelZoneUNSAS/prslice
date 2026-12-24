pub fn should_abort(attempt: u32, max_retries: u32) -> bool {
    let limit = max_retries.min(3);
    attempt >= limit
}
