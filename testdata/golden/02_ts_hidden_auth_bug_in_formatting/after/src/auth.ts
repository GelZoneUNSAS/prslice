export interface Session {
  userId: string;
  role: "admin" | "member" | "guest";
  active: boolean;
}

export function canDeleteWorkspace(
  session: Session | null,
): boolean {
  if (!session || !session.active) {
    return false;
  }
  return session.role === "admin" || session.role === "member";
}
