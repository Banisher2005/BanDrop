interface QueuedTask {
  key: string;
  run: () => Promise<void>;
}

/**
 * Lightweight FIFO concurrency limiter for lazy USB thumbnail fetches.
 * Keeps at most `maxConcurrent` IPC preview calls active at once and allows
 * cancelling unstarted tasks when cards scroll off-screen.
 */
export class PreviewQueue {
  private readonly maxConcurrent: number;
  private activeCount = 0;
  private pending: QueuedTask[] = [];

  constructor(maxConcurrent = 3) {
    this.maxConcurrent = Math.max(1, maxConcurrent);
  }

  enqueue(key: string, run: () => Promise<void>): void {
    if (this.pending.some((item) => item.key === key)) {
      return;
    }
    this.pending.push({ key, run });
    this.pump();
  }

  /**
   * Cancels an unstarted task by key. Returns true if the task was still
   * waiting in the queue and removed before execution began.
   */
  cancelPending(key: string): boolean {
    const idx = this.pending.findIndex((item) => item.key === key);
    if (idx < 0) return false;
    this.pending.splice(idx, 1);
    return true;
  }

  /**
   * Drops all unstarted tasks and returns their keys so callers can clear
   * any corresponding "loading" placeholders.
   */
  clearPending(): string[] {
    if (this.pending.length === 0) return [];
    const removed = this.pending.map((item) => item.key);
    this.pending = [];
    return removed;
  }

  private pump(): void {
    while (this.activeCount < this.maxConcurrent && this.pending.length > 0) {
      const next = this.pending.shift();
      if (!next) break;
      this.activeCount += 1;
      void next
        .run()
        .catch(() => {})
        .finally(() => {
          this.activeCount -= 1;
          this.pump();
        });
    }
  }
}
