import { base64urlDecode } from "../sw/bytes.ts";
import type { ShownCrop } from "../shared/types.ts";

const RING_RADIUS = 8;
const CENTER_RADIUS = 2;
const RING_COLOR = "#e5484d";
const HALO_COLOR = "#ffffff";

export async function paintCrop(canvas: HTMLCanvasElement, crop: ShownCrop): Promise<boolean> {
  const bytes = base64urlDecode(crop.image);
  const context = canvas.getContext("2d");
  let painted = false;
  if (bytes !== null && context !== null) {
    try {
      const bitmap = await createImageBitmap(new Blob([bytes as Uint8Array<ArrayBuffer>], { type: "image/jpeg" }));
      context.drawImage(bitmap, 0, 0, crop.width, crop.height);
      bitmap.close();
      markDot(context, crop.dot);
      painted = true;
    } catch {
      painted = false;
    }
  }
  return painted;
}

function markDot(context: CanvasRenderingContext2D, dot: { x: number; y: number }): void {
  context.beginPath();
  context.arc(dot.x, dot.y, RING_RADIUS, 0, 2 * Math.PI);
  context.lineWidth = 4;
  context.strokeStyle = HALO_COLOR;
  context.stroke();
  context.lineWidth = 2;
  context.strokeStyle = RING_COLOR;
  context.stroke();
  context.beginPath();
  context.arc(dot.x, dot.y, CENTER_RADIUS, 0, 2 * Math.PI);
  context.fillStyle = RING_COLOR;
  context.fill();
}
