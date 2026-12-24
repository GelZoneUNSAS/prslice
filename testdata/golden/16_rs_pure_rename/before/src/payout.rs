pub fn net_payout(raw_cents: i64, fee_bps: i64) -> i64 {
    if raw_cents <= 0 {
        return 0;
    }
    let fee = (raw_cents * fee_bps) / 10_000;
    (raw_cents - fee).max(0)
}
