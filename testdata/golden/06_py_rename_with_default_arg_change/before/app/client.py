def fetch_orders(endpoint: str, timeout_sec: int = 30) -> dict:
    if timeout_sec <= 0:
        raise ValueError("timeout must be positive")
    return {"endpoint": endpoint, "timeout": timeout_sec}
