<script lang="ts">
  // Answers the engine's two-factor prompts during Apple sign-in. Mounted
  // once in App.svelte; shows a dialog only while a prompt is open.
  import { engine } from "../engine-client";
  import type { SecondFactorAnswer, SecondFactorPrompt } from "../engine-client/protocol";
  import { t } from "../lib/i18n";

  let prompt = $state<SecondFactorPrompt | null>(null);
  let code = $state("");
  let resolver: ((a: SecondFactorAnswer) => void) | null = null;
  let dialog = $state<HTMLDialogElement>();

  $effect(() => {
    engine.setPromptHandler(
      (p) =>
        new Promise<SecondFactorAnswer>((resolve) => {
          prompt = p;
          code = "";
          resolver = resolve;
          dialog?.showModal();
        }),
    );
    return () => engine.setPromptHandler(null);
  });

  function finish(a: SecondFactorAnswer) {
    resolver?.(a);
    resolver = null;
    prompt = null;
    dialog?.close();
  }

  const numbers = $derived(prompt?.kind === "trusted_device" || prompt?.kind === "not_sent" ? prompt.numbers : []);
</script>

<dialog bind:this={dialog} class="sheet" oncancel={(e) => { e.preventDefault(); finish({ kind: "cancel" }); }}>
  {#if prompt}
    <form
      method="dialog"
      onsubmit={(e) => {
        e.preventDefault();
        if (/^\d{6}$/.test(code.trim())) finish({ kind: "code", code: code.trim() });
      }}
    >
      <h2>{t("twofa.title")}</h2>
      <p class="muted">
        {#if prompt.kind === "trusted_device"}
          {t("twofa.device")}
        {:else if prompt.kind === "sms"}
          {t("twofa.sms", { number: prompt.number.display })}
        {:else if prompt.kind === "voice"}
          {t("twofa.voice", { number: prompt.number.display })}
        {:else if prompt.kind === "not_sent"}
          {t("twofa.notSent", { message: prompt.message })}
        {:else}
          {t("twofa.wrong")}
        {/if}
      </p>
      <input
        class="code"
        type="text"
        inputmode="numeric"
        autocomplete="one-time-code"
        maxlength="6"
        placeholder="123456"
        bind:value={code}
      />
      <button class="button" type="submit" disabled={!/^\d{6}$/.test(code.trim())}>{t("twofa.submit")}</button>
      {#if numbers.length}
        <p class="muted small">{t("twofa.useSms")}</p>
        {#each numbers as n (n.id)}
          {#if n.calls_only}
            <button class="button secondary" type="button" onclick={() => finish({ kind: "use_voice", number_id: n.id })}>
              {t("twofa.call", { number: n.display })}
            </button>
          {:else}
            <button class="button secondary" type="button" onclick={() => finish({ kind: "use_sms", number_id: n.id })}>
              {n.display}
            </button>
          {/if}
        {/each}
      {/if}
      {#if prompt.kind === "not_sent" && prompt.devices}
        <button class="button secondary" type="button" onclick={() => finish({ kind: "use_devices" })}>{t("twofa.useDevices")}</button>
      {/if}
      {#if prompt.kind === "sms" || prompt.kind === "voice"}
        <button class="button secondary" type="button" onclick={() => finish({ kind: "resend" })}>{t("twofa.resend")}</button>
      {/if}
      <button class="button secondary" type="button" onclick={() => finish({ kind: "cancel" })}>{t("common.cancel")}</button>
    </form>
  {/if}
</dialog>

<style>
  .sheet {
    width: min(420px, calc(100vw - 32px));
    border: 0;
    border-radius: 16px;
    padding: 20px;
    background: var(--card);
    color: var(--text);
  }

  .sheet::backdrop {
    background: rgba(0, 0, 0, 0.4);
  }

  form {
    display: grid;
    gap: 12px;
  }

  h2,
  p {
    margin: 0;
  }

  .code {
    min-height: var(--tap);
    padding: 0 12px;
    border: 1px solid var(--separator);
    border-radius: 10px;
    background: var(--bg);
    font-size: 1.6rem;
    letter-spacing: 0.3em;
    text-align: center;
  }

  .small {
    font-size: 0.85rem;
  }
</style>
