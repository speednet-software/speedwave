import { CdpTimeout } from "./debugger.ts";

export const BROWSE_OP_DEADLINE_MS = 25_000;

export class Deadline {
  private readonly at: number;

  constructor(ms: number) {
    this.at = Date.now() + ms;
  }

  left(): number {
    const ms = this.at - Date.now();
    if (ms <= 0) {
      throw new CdpTimeout("the operation ran out of time");
    }
    return ms;
  }

  async wait<T>(work: Promise<T>): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new CdpTimeout("the operation ran out of time")), this.left());
    });
    try {
      return await Promise.race([work, late]);
    } finally {
      clearTimeout(timer);
    }
  }
}
