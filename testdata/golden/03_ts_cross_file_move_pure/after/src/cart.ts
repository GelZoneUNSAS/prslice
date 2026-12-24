export function cartCount(items: { qty: number }[]): number {
  return items.reduce((acc, item) => acc + item.qty, 0);
}
