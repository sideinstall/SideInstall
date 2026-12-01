// Reading a QR code from the camera or a picture, in the page: the pairing
// helper's link, scanned where it's needed. Opened with the iPhone's Camera
// app, a link opens in Safari, and a Home Screen web app keeps its data apart
// from Safari's: so scanning in the page is the way that always lands here.
//
// The browser's BarcodeDetector when it has one that reads QR codes; else
// the engine (rqrr, crates/siw-engine/src/qr.rs) in the worker.

import { engine } from "../engine-client";

interface DetectedBarcode {
  rawValue: string;
}
interface BarcodeDetectorLike {
  detect(source: CanvasImageSource): Promise<DetectedBarcode[]>;
}
interface BarcodeDetectorClass {
  new (options: { formats: string[] }): BarcodeDetectorLike;
  getSupportedFormats(): Promise<string[]>;
}

let detector: Promise<BarcodeDetectorLike | null> | null = null;

/** The browser's QR reader, or null (then the engine reads them). */
function nativeDetector(): Promise<BarcodeDetectorLike | null> {
  detector ??= (async () => {
    const Detector = (globalThis as { BarcodeDetector?: BarcodeDetectorClass }).BarcodeDetector;
    if (!Detector) return null;
    try {
      return (await Detector.getSupportedFormats()).includes("qr_code") ? new Detector({ formats: ["qr_code"] }) : null;
    } catch {
      return null;
    }
  })();
  return detector;
}

/** Longest side the engine gets: enough for a QR code that fills part of the frame. */
const MAX_SIDE = 800;

/** One byte a pixel, from a picture drawn on `canvas` (scaled down to MAX_SIDE). */
function greyscale(source: CanvasImageSource, width: number, height: number, canvas: HTMLCanvasElement) {
  const scale = Math.min(1, MAX_SIDE / Math.max(width, height));
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.drawImage(source, 0, 0, w, h);
  const rgba = ctx.getImageData(0, 0, w, h).data;
  const luma = new Uint8Array(w * h);
  for (let i = 0, j = 0; j < luma.length; i += 4, j++) {
    luma[j] = (rgba[i] * 77 + rgba[i + 1] * 150 + rgba[i + 2] * 29) >> 8;
  }
  return { w, h, luma };
}

/** The text of a QR code in `source` (a video frame, an image), or null. */
export async function readQr(
  source: CanvasImageSource,
  width: number,
  height: number,
  canvas: HTMLCanvasElement,
): Promise<string | null> {
  if (!width || !height) return null;
  const native = await nativeDetector();
  if (native) {
    try {
      const found = await native.detect(source);
      if (found.length) return found[0].rawValue;
    } catch {
      // Fall through to the engine.
    }
  }
  const frame = greyscale(source, width, height, canvas);
  if (!frame) return null;
  return engine.call("decodeQr", { width: frame.w, height: frame.h, luma: frame.luma }, [frame.luma.buffer]);
}

/** A QR code in a picture file (a photo, a screenshot), or null. */
export async function readQrFile(file: Blob, canvas: HTMLCanvasElement): Promise<string | null> {
  const bitmap = await createImageBitmap(file);
  try {
    return await readQr(bitmap, bitmap.width, bitmap.height, canvas);
  } finally {
    bitmap.close();
  }
}

/** Why the camera didn't open, as an i18n key. */
export function cameraErrorKey(e: unknown): "qr.err.denied" | "qr.err.noCamera" | "qr.err.insecure" | "qr.err.other" {
  if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) return "qr.err.insecure";
  const name = (e as { name?: string })?.name;
  if (name === "NotAllowedError" || name === "SecurityError") return "qr.err.denied";
  if (name === "NotFoundError" || name === "OverconstrainedError" || name === "NotReadableError") return "qr.err.noCamera";
  return "qr.err.other";
}
