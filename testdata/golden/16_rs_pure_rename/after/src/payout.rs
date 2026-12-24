pub fn net_payout(gross_cents: i64, fee_bps: i64) -> i64 {
    if gross_cents <= 0 {
        return 0;
    }
    let fee = (gross_cents * fee_bps) / 10_000;
    (gross_cents - fee).max(0)
}
