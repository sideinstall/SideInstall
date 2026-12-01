<script lang="ts">
  // A camera view that reads a QR code (lib/qr-scan.ts), over the page.
  // `accept` says whether a code is the one wanted; others are named and
  // scanning goes on. A picture (photo, screenshot) works too, for when
  // there's no camera or no permission for it.
  import { t } from "../lib/i18n";
  import { cameraErrorKey, readQr, readQrFile } from "../lib/qr-scan";

  let {
    title,
    accept = () => true,
    onResult,
    onClose,
  }: {
    title: string;
    /** Whether the text is what's wanted. */
    accept?: (text: string) => boolean;
    onResult: (text: string) => void;
    onClose: () => void;
  } = $props();

  let video = $state<HTMLVideoElement>();
  let failure = $state<string | null>(null);
  let wrong = $state(false);
  let starting = $state(true);
  const canvas = document.createElement("canvas");
  let stream: MediaStream | null = null;
  let done = false;

  function finish(text: string) {
    if (done) return;
    done = true;
    stop();
    onResult(text);
  }

  function check(text: string | null): boolean {
    if (!text) return false;
    if (accept(text)) {
      finish(text);
      return true;
    }
    wrong = true;
    return false;
  }

  function stop() {
    stream?.getTracks().forEach((track) => track.stop());
    stream = null;
  }

  $effect(() => {
    if (!video) return;
    const el = video;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let closed = false;
    (async () => {
      try {
        if (!navigator.mediaDevices?.getUserMedia) throw new Error("no camera API");
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: "environment" } }, audio: false });
        if (closed) return stop();
        el.srcObject = stream;
        await el.play().catch(() => {});
      } catch (e) {
        failure = t(cameraErrorKey(e));
        return;
      } finally {
        starting = false;
      }
      // A few frames a second; one at a time.
      const tick = async () => {
        if (closed || done) return;
        try {
          if (el.readyState >= 2 && check(await readQr(el, el.videoWidth, el.videoHeight, canvas))) return;
        } catch {
          // A frame that couldn't be read: try the next one.
        }
        timer = setTimeout(tick, 250);
      };
      void tick();
    })();
    return () => {
      closed = true;
      clearTimeout(timer);
      stop();
    };
  });

  async function onFile(ev: Event) {
    const input = ev.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file) return;
    wrong = false;
    try {
      const text = await readQrFile(file, canvas);
      if (!text) failure = t("qr.noneInPicture");
      else if (!check(text)) failure = null;
    } catch {
      failure = t("qr.noneInPicture");
    }
  }

  function close() {
    done = true;
    stop();
    onClose();
  }

  function onKey(ev: KeyboardEvent) {
    if (ev.key === "Escape") close();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="backdrop" role="dialog" aria-modal="true" aria-label={title}>
  <div class="sheet card">
    <h2>{title}</h2>
    <div class="view">
      <!-- svelte-ignore a11y_media_has_caption -->
      <video bind:this={video} muted playsinline autoplay></video>
      {#if !failure}<div class="frame" aria-hidden="true"></div>{/if}
    </div>
    <p class="muted small" aria-live="polite">
      {#if starting}{t("qr.starting")}{:else if failure}<span class="bad">{failure}</span>{:else if wrong}<span class="warn">{t("qr.wrong")}</span>{:else}{t("qr.aim")}{/if}
    </p>
    <div class="actions">
      <label class="button secondary">
        {t("qr.picture")}
        <input type="file" accept="image/*" onchange={onFile} />
      </label>
      <button class="button secondary" type="button" onclick={close}>{t("qr.cancel")}</button>
    </div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: grid;
    place-items: center;
    padding: 16px;
    background: rgb(0 0 0 / 55%);
  }

  .sheet {
    display: grid;
    gap: 12px;
    width: min(100%, 480px);
  }

  h2,
  p {
    margin: 0;
  }

  h2 {
    font-size: 1.05rem;
  }

  .view {
    position: relative;
    aspect-ratio: 1;
    border-radius: 12px;
    overflow: hidden;
    background: #000;
  }

  video {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .frame {
    position: absolute;
    inset: 15%;
    border: 3px solid rgb(255 255 255 / 85%);
    border-radius: 16px;
    box-shadow: 0 0 0 999px rgb(0 0 0 / 25%);
  }

  .actions {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  label.button {
    position: relative;
    overflow: hidden;
  }

  label.button input {
    position: absolute;
    inset: 0;
    opacity: 0;
    cursor: pointer;
  }

  .small {
    font-size: 0.88rem;
  }

  .bad {
    color: var(--danger);
  }

  .warn {
    color: var(--warning);
  }
</style>
