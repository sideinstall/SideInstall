// A Picture-in-Picture status board: a canvas shown through a <video>.
//
// While the user is in Settings, the PiP window keeps Safari treating the
// page as visible, so it keeps running (tested on iOS 27.2, tools/bg-test),
// and the window shows the pairing code over Settings.

export interface BoardText {
  title: string;
  big?: string;
  small?: string;
  /** A path to follow (e.g. Settings › … › our entry): one step lights up per second, in place of big/small. */
  steps?: string[];
}

const WIDTH = 640;
const HEIGHT = 360;

type WebkitVideo = HTMLVideoElement & {
  webkitSupportsPresentationMode?: (mode: string) => boolean;
  webkitSetPresentationMode?: (mode: string) => void;
  webkitPresentationMode?: string;
};

export class PipBoard {
  private canvas = document.createElement("canvas");
  private ctx: CanvasRenderingContext2D;
  private text: BoardText = { title: "" };
  private timer: ReturnType<typeof setInterval> | undefined;
  private since = Date.now();

  constructor(private video: HTMLVideoElement) {
    this.canvas.width = WIDTH;
    this.canvas.height = HEIGHT;
    this.ctx = this.canvas.getContext("2d")!;
    video.muted = true;
    video.playsInline = true;
    video.srcObject = this.canvas.captureStream();
    this.paint();
    video.play().catch(() => {});
  }

  /** Whether this browser can put the board in a PiP window. */
  get supported(): boolean {
    const v = this.video as WebkitVideo;
    return (
      (typeof v.webkitSupportsPresentationMode === "function" && v.webkitSupportsPresentationMode("picture-in-picture")) ||
      (typeof v.requestPictureInPicture === "function" && document.pictureInPictureEnabled)
    );
  }

  get active(): boolean {
    const v = this.video as WebkitVideo;
    return document.pictureInPictureElement === v || v.webkitPresentationMode === "picture-in-picture";
  }

  show(text: BoardText) {
    this.text = text;
    this.since = Date.now();
    this.paint();
  }

  /**
   * Opens the PiP window. Call straight from a tap handler, before any
   * await: Safari allows it only during the user's gesture.
   */
  enter(): boolean {
    const v = this.video as WebkitVideo;
    v.play().catch(() => {});
    // Repaint every second: a live clock shows the page is still running, and
    // the stream keeps producing frames.
    clearInterval(this.timer);
    this.timer = setInterval(() => this.paint(), 1000);
    try {
      if (typeof v.webkitSupportsPresentationMode === "function" && v.webkitSupportsPresentationMode("picture-in-picture")) {
        v.webkitSetPresentationMode!("picture-in-picture");
        return true;
      }
      if (typeof v.requestPictureInPicture === "function") {
        v.requestPictureInPicture().catch(() => {});
        return true;
      }
    } catch {
      // Not allowed here; the page still works while Safari stays in front.
    }
    return false;
  }

  exit() {
    clearInterval(this.timer);
    this.timer = undefined;
    const v = this.video as WebkitVideo;
    try {
      if (document.pictureInPictureElement) document.exitPictureInPicture().catch(() => {});
      else if (v.webkitPresentationMode === "picture-in-picture") v.webkitSetPresentationMode!("inline");
    } catch {
      // Already closed.
    }
  }

  private paint() {
    const { ctx } = this;
    const { title, big, small, steps } = this.text;
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, WIDTH, HEIGHT);
    ctx.fillStyle = "#fff";
    ctx.textAlign = "center";
    ctx.textBaseline = "alphabetic";
    const font = (weight: number, size: number, mono = false) =>
      `${weight} ${size}px ${mono ? 'ui-monospace, "SF Mono", Menlo, monospace' : '-apple-system, "PingFang TC", sans-serif'}`;

    ctx.font = font(600, 34);
    ctx.fillText(title, WIDTH / 2, 70, WIDTH - 40);
    const secs = Math.floor((Date.now() - this.since) / 1000);
    if (steps?.length) {
      // Walk the path: the current step bright, the ones before it dimmer.
      const lit = secs % (steps.length + 1);
      const top = 130;
      const gap = Math.min(52, (HEIGHT - top - 30) / steps.length);
      steps.forEach((step, i) => {
        const on = i === lit;
        ctx.font = font(on ? 700 : 500, on ? 34 : 30);
        ctx.fillStyle = on ? "#fff" : i < lit ? "#a1a1a6" : "#636366";
        ctx.fillText(`${i ? "› " : ""}${step}`, WIDTH / 2, top + i * gap, WIDTH - 40);
      });
    }
    if (big && !steps?.length) {
      const digits = /^\d{3} \d{3}$/.test(big);
      ctx.font = font(700, digits ? 124 : 64, digits);
      ctx.fillText(big, WIDTH / 2, digits ? 215 : 200, WIDTH - 40);
    }
    if (small && !steps?.length) {
      ctx.font = font(500, 30);
      ctx.fillStyle = "#d1d1d6";
      ctx.fillText(small, WIDTH / 2, 290, WIDTH - 40);
    }
    // A clock in the corner: it keeps moving while the page runs.
    ctx.font = font(500, 22);
    ctx.fillStyle = "#8e8e93";
    ctx.textAlign = "right";
    ctx.fillText(`${secs}s`, WIDTH - 16, HEIGHT - 16);
  }
}
