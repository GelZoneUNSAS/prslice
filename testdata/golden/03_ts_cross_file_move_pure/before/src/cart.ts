export function calculateShipping(weightGrams: number, express: boolean): number {
  const base = weightGrams > 1000 ? 1200 : 600;
  return express ? base * 2 : base;
}

export function cartCount(items: { qty: number }[]): number {
  return items.reduce((acc, item) => acc + item.qty, 0);
}
