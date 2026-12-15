import type { Rect } from "./mask.ts";

export interface RasterImage {
  readonly width: number;
  readonly height: number;
  paint(rects: readonly Rect[]): void;
  encodeJpeg(quality: number): Promise<Uint8Array>;
}

export interface CanvasPort {
  decode(png: Uint8Array): Promise<RasterImage>;
}

export const offscreenCanvas: CanvasPort = {
  async decode(png) {
    const bitmap = await createImageBitmap(new Blob([png as Uint8Array<ArrayBuffer>], { type: "image/png" }));
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = canvas.getContext("2d");
    if (context === null) {
      bitmap.close();
      throw new Error("no 2d context");
    }
    context.drawImage(bitmap, 0, 0);
    bitmap.close();
    return {
      width: canvas.width,
      height: canvas.height,
      paint(rects) {
        context.fillStyle = "#000000";
        for (const rect of rects) {
          context.fillRect(rect.x, rect.y, rect.width, rect.height);
        }
      },
      async encodeJpeg(quality) {
        const blob = await canvas.convertToBlob({ type: "image/jpeg", quality });
        return new Uint8Array(await blob.arrayBuffer());
      },
    };
  },
};
