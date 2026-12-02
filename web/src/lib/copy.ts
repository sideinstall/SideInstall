/**
 * Copies text. The clipboard API needs a secure context (the dev site on a
 * LAN address isn't one): then it selects `field`'s text and copies that.
 */
export async function copyText(text: string, field?: HTMLInputElement | HTMLTextAreaElement | null): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    field?.select();
    document.execCommand("copy");
  }
}
