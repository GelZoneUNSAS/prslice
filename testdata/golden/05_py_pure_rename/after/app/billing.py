def compute_net_payout(gross_amount: int, fee_bps: int) -> int:
    if gross_amount <= 0:
        return 0
    fee = (gross_amount * fee_bps) // 10_000
    return max(gross_amount - fee, 0)
