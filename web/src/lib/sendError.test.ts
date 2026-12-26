import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { sendErrorText } from "./sendError";

/** Sentences the server writes, one of each kind (`crates/server/src/notify/send.rs`). */
const SENTENCES: [string, string][] = [
  ["No answer from hooks.example.com within 10 seconds. Check the URL, and that this server can reach it.", "Aucune réponse de hooks.example.com en 10 secondes"],
  ["No answer from mail.example.com:587 within 30 seconds. Check the server and port, and that this server can reach it.", "Aucune réponse de mail.example.com:587 en 30 secondes"],
  ["Could not connect to hooks.example.com: client error (Connect): dns error: failed to lookup address information", "ce nom est inconnu"],
  ["Could not connect to hooks.example.com: invalid peer certificate: UnknownIssuer", "ne fait pas confiance à son certificat (invalid peer certificate: UnknownIssuer)"],
  ["Could not connect to 192.0.2.7: tcp connect error: No route to host (os error 113)", "pas de route réseau"],
  ["The request to hooks.example.com failed: connection reset by peer", "a coupé la connexion"],
  ["Could not send through mail.example.com:25: Connection error: Connection refused (os error 111)", "Envoi par mail.example.com:25 impossible"],
  ["hooks.example.com answered 302 Found, a redirect, which is not followed: enter the final URL.", "a répondu 302 Found, une redirection"],
  ["hooks.example.com answered 503 Service Unavailable.", "hooks.example.com a répondu 503 Service Unavailable."],
  ["hooks.example.com answered 400 Bad Request: no: text", "a répondu 400 Bad Request\u00a0: no: text"],
  ["intranet.example.com is a private address, which only a global administrator can allow.", "est une adresse privée"],
  ["The secure connection to mail.example.com:587 failed (tls error). Port 465 expects TLS from the start, 587 STARTTLS.", "La connexion sécurisée à mail.example.com:587 a échoué (tls error)"],
  ["mail.example.com:587 refused the username or password (permanent error (535): 5.7.8 Error).", "(permanent error (535): 5.7.8 Error)"],
  ["mail.example.com:587 refused the email (permanent error (550): no).", "a refusé l’e-mail"],
  ["Discord is limiting messages from this webhook; it asked to wait 3 seconds.", "Discord limite les messages"],
  ["Slack no longer knows this webhook: it was removed, or its app was. Create a new one and paste its URL.", "Slack ne connaît plus ce webhook"],
  ["The push service no longer knows this phone. Open MonitorFlow on it and turn notifications on again.", "ne connaît plus ce téléphone"],
];

describe("sendErrorText", () => {
  afterEach(() => setActiveLocale("en"));

  it.each(SENTENCES)("words again: %s", (sentence, french) => {
    setActiveLocale("fr");
    expect(sendErrorText(sentence)).toContain(french);
  });

  it("says what a technical cause means in English too, and keeps it", () => {
    expect(sendErrorText("Could not connect to hooks.example.com: Connection refused (os error 111)")).toBe(
      "Could not connect to hooks.example.com: nothing accepts connections at this address and port. Check them, and that the service runs (Connection refused (os error 111)).",
    );
  });

  it("leaves a sentence it does not know as it is", () => {
    setActiveLocale("fr");
    expect(sendErrorText("Something else.")).toBe("Something else.");
  });
});
