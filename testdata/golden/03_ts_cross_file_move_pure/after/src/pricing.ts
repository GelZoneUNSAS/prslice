export function applyTax(cents: number, rate: number): number {
  return Math.round(cents * (1 + rate));
}

export function calculateShipping(weightGrams: number, express: boolean): number {
  const base = weightGrams > 1000 ? 1200 : 600;
  return express ? base * 2 : base;
}
