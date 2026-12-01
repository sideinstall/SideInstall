// What went wrong opening or locking with a passphrase or a passkey, in the
// user's language.

import { VaultError } from "../state/vault";
import { t } from "./i18n";
import { PasskeyError } from "./passkey";

export function keyErrorText(e: unknown): string {
  if (e instanceof PasskeyError) {
    if (e.code === "cancelled") return t("vault.err.cancelled");
    if (e.code === "unsupported") return t("vault.err.unsupported");
    if (e.code === "again") return t("vault.err.again");
    return t("vault.err.passkey", { message: e.message });
  }
  if (e instanceof VaultError) {
    switch (e.code) {
      case "wrong_passphrase":
        return t("vault.err.wrongPassphrase");
      case "wrong_passkey":
        return t("vault.err.wrongPasskey");
      case "no_passphrase":
        return t("vault.err.noPassphrase");
      case "no_passkey":
        return t("vault.err.noPasskey");
    }
  }
  return e instanceof Error ? e.message : String(e);
}
