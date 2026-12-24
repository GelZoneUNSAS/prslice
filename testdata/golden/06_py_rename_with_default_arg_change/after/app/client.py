def fetch_orders(endpoint: str, request_timeout: int = 300) -> dict:
    if request_timeout <= 0:
        raise ValueError("timeout must be positive")
    return {"endpoint": endpoint, "timeout": request_timeout}
