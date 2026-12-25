import type { CanvasPort, RasterImage, Size } from "../../src/sw/canvas.ts";
import type { Rect } from "../../src/sw/mask.ts";

export const FAKE_JPEG = Uint8Array.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46]);

export class RecordingCanvas implements CanvasPort {
  readonly events: string[] = [];
  readonly decoded: Uint8Array[] = [];
  readonly painted: Rect[][] = [];
  readonly qualities: number[] = [];
  readonly encoded: { from: Rect; to: Size }[] = [];
  width = 100;
  height = 50;
  fail: "decode" | "paint" | "encode" | null = null;
  output: Uint8Array = FAKE_JPEG;

  async decode(png: Uint8Array): Promise<RasterImage> {
    this.events.push("decode");
    if (this.fail === "decode") {
      throw new Error("decode failed");
    }
    this.decoded.push(png);
    return {
      width: this.width,
      height: this.height,
      paint: (rects) => {
        this.events.push("paint");
        if (this.fail === "paint") {
          throw new Error("paint failed");
        }
        this.painted.push(rects);
      },
      encodeJpeg: async (quality, from, to) => {
        this.events.push("encode");
        if (this.fail === "encode") {
          throw new Error("encode failed");
        }
        this.qualities.push(quality);
        this.encoded.push({ from, to });
        return this.output;
      },
    };
  }
}
