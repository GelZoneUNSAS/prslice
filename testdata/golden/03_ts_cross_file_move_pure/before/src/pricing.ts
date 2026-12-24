export function applyTax(cents: number, rate: number): number {
  return Math.round(cents * (1 + rate));
}
