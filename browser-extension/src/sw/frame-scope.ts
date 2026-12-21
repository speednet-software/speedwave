import { MAX_FRAME_ORIGINS, type SkipReason } from "./protocol.ts";

export class FrameScope {
  readonly origins: string[] = [];
  private readonly pageOrigin: string;
  private readonly ads: ReadonlySet<string>;
  private readonly allowsFrame: (origin: string) => boolean;

  constructor(pageOrigin: string, ads: ReadonlySet<string>, allowsFrame: (origin: string) => boolean) {
    this.pageOrigin = pageOrigin;
    this.ads = ads;
    this.allowsFrame = allowsFrame;
  }

  refusal(frameId: string, origin: string | null): SkipReason | null {
    if (this.ads.has(frameId)) {
      return "ad";
    }
    const allowed =
      origin === this.pageOrigin ||
      (origin !== null && this.allowsFrame(origin) && (this.origins.includes(origin) || this.origins.length < MAX_FRAME_ORIGINS));
    return allowed ? null : "origin_not_allowed";
  }

  admit(origin: string | null): void {
    if (origin !== null && origin !== this.pageOrigin && !this.origins.includes(origin)) {
      this.origins.push(origin);
    }
  }
}
