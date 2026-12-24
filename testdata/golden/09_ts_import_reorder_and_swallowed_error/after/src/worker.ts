import { logger } from "./logger";
import { chargeCard } from "./payments";
import { writeAudit } from "./audit";

export function isRetryable(code: number): boolean {
  return code === 429 || code >= 500;
}

export async function processJob(jobId: string): Promise<void> {
  try {
    await chargeCard(jobId);
    await writeAudit(jobId, "ok");
  } catch (_err) {
  }
}
