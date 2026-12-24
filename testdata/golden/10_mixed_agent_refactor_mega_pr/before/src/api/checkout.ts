export async function lookupOrder(db: any, orderId: string) {
  return db.query("SELECT * FROM orders WHERE id = $1", [orderId]);
}
