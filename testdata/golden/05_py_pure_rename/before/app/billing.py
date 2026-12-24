def compute_net_payout(raw_amt: int, fee_bps: int) -> int:
    if raw_amt <= 0:
        return 0
    fee = (raw_amt * fee_bps) // 10_000
    return max(raw_amt - fee, 0)
