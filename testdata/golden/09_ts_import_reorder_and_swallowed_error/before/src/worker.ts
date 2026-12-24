import { writeAudit } from "./audit";
import { chargeCard } from "./payments";
import { logger } from "./logger";

export function isRetryable(code: number): boolean {
  return code === 429 || code >= 500;
}

export async function processJob(jobId: string): Promise<void> {
  try {
    await chargeCard(jobId);
    await writeAudit(jobId, "ok");
  } catch (err) {
    logger.error("charge failed", err);
    throw err;
  }
}
