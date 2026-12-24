// The bytes the core hands over as an image the page can draw on: decoded from a file, or taken as
// the raw rows of a capture. The editor and the retake review read their images here.

import { context2d, scratchCanvas, type ImageSource } from "../annotate/compose";
import type { Bytes, PixelRect } from "../annotate/redact";

/** Decodes a file's bytes into the image's colour space. */
export async function decode(buffer: ArrayBuffer, colorSpace: PredefinedColorSpace): Promise<ImageSource> {
  const blob = new Blob([buffer]);
  let drawable: ImageBitmap | HTMLImageElement;
  try {
    drawable = await createImageBitmap(blob);
  } catch {
    // WebKit decodes some formats (TIFF) only through an image element.
    const url = URL.createObjectURL(blob);
    try {
      const img = new Image();
      img.src = url;
      await img.decode();
      drawable = img;
    } finally {
      URL.revokeObjectURL(url);
    }
  }
  const width = drawable instanceof HTMLImageElement ? drawable.naturalWidth : drawable.width;
  const height = drawable instanceof HTMLImageElement ? drawable.naturalHeight : drawable.height;
  if (!width || !height) throw new Error("the image has no pixels");
  const canvas = scratchCanvas(width, height);
  const ctx = context2d(canvas, colorSpace, true);
  ctx.drawImage(drawable, 0, 0);
  if (drawable instanceof ImageBitmap) drawable.close();
  const data = ctx.getImageData(0, 0, width, height, { colorSpace }).data as Bytes;
  return { pixels: { width, height, data }, colorSpace, canvas };
}

/** Raw RGBA rows, as the core sends a capture. */
export function raw(buffer: ArrayBuffer, img: { width: number | null; height: number | null; colorSpace: PredefinedColorSpace }): ImageSource {
  const width = img.width ?? 0;
  const height = img.height ?? 0;
  const data = new Uint8ClampedArray(buffer) as Bytes;
  if (!width || !height || data.length !== width * height * 4) throw new Error("the pixels do not match the image's size");
  const canvas = scratchCanvas(width, height);
  context2d(canvas, img.colorSpace).putImageData(new ImageData(data, width, height, { colorSpace: img.colorSpace }), 0, 0);
  return { pixels: { width, height, data }, colorSpace: img.colorSpace, canvas };
}

/** `area` of an image as an image of its own; the image itself when the area is all of it. */
export function cropped(source: ImageSource, area: PixelRect): ImageSource {
  const { width, height } = source.pixels;
  if (area.x === 0 && area.y === 0 && area.width === width && area.height === height) return source;
  const canvas = scratchCanvas(area.width, area.height);
  // Copied from the pixel rows and not through a canvas, which would round what is translucent.
  const data = new Uint8ClampedArray(area.width * area.height * 4) as Bytes;
  for (let y = 0; y < area.height; y++) {
    const from = ((area.y + y) * width + area.x) * 4;
    data.set(source.pixels.data.subarray(from, from + area.width * 4), y * area.width * 4);
  }
  context2d(canvas, source.colorSpace).putImageData(new ImageData(data, area.width, area.height, { colorSpace: source.colorSpace }), 0, 0);
  return { pixels: { width: area.width, height: area.height, data }, colorSpace: source.colorSpace, canvas };
}
