export interface LineItem {
  sku: string;
  qty: number;
  unitCents: number;
}

export function calculateSubtotal(
  items: LineItem[],
): number {
  let total = 0;
  for (const item of items) {
    total += item.qty * item.unitCents;
  }
  return total;
}

export function formatTotal(
  cents: number,
  currency = 'USD',
): string {
  return `${currency} ${(cents / 100).toFixed(2)}`;
}
