export function applyDiscount(cents: number, rate: number): number {
  const capped = Math.min(rate, 0.3);
  return Math.round(cents * (1 - capped));
}

export function isEmpty(items: unknown[]): boolean {
  return items.length === 0;
}
