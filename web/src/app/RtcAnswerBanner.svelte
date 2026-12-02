<script lang="ts">
  // Shown while a WebRTC connection to a relay gets no answer: the relay's
  // host probably lets nothing in (a firewall). The page's answer, as a line
  // to paste into the relay's window and as a QR code for a relay with a
  // camera (the Swift relay on an iPad), lets the relay knock first, which
  // opens its firewall (lib/relay-rtc.ts). Gone once connected or given up.
  import { engine } from "../engine-client";
  import { t } from "../lib/i18n";

  let answers = $state<string[]>([]);
  let qr = $state<string | null>(null);
  let copied = $state(false);

  $effect(() => engine.onRtcAnswers((list) => (answers = list)));

  const answer = $derived(answers.at(-1) ?? null);
  $effect(() => {
    const text = answer;
    qr = null;
    copied = false;
    if (!text) return;
    let live = true;
    void engine
      .call("encodeQr", { text })
      .then((svg) => {
        if (live && svg) qr = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });

  async function copy() {
    if (!answer) return;
    try {
      await navigator.clipboard.writeText(answer);
      copied = true;
    } catch {
      // The field is selectable as well.
    }
  }
</script>

{#if answer}
  <section class="card answer" role="status" aria-live="polite">
    <h2>{t("rtcAnswer.title")}</h2>
    <p class="muted">{t("rtcAnswer.text")}</p>
    <div class="row">
      <input class="mono" type="text" readonly value={answer} aria-label={t("rtcAnswer.title")} onfocus={(e) => e.currentTarget.select()} />
      <button class="button secondary small" type="button" onclick={copy}>{copied ? t("pair.copied") : t("pair.copy")}</button>
    </div>
    {#if qr}<img class="qr" src={qr} alt={t("rtcAnswer.qr")} width="220" height="220" />{/if}
    <small class="muted">{t("rtcAnswer.hint")}</small>
  </section>
{/if}

<style>
  .answer {
    display: grid;
    gap: 10px;
    margin-bottom: 16px;
    border: 1px solid var(--warning);
  }
  h2,
  p {
    margin: 0;
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .row input {
    flex: 1;
    min-width: 0;
    min-height: var(--tap);
    padding: 0 10px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
  }
  .mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.85rem;
  }
  .qr {
    width: min(220px, 100%);
    height: auto;
    image-rendering: pixelated;
    background: #fff;
    border-radius: 8px;
  }
</style>
