export const CURRENCY = "USD";

export function applyDiscount(cents: number, rate: number): number {
  const capped = Math.min(rate, 0.8);
  return Math.round(cents * (1 - capped));
}
