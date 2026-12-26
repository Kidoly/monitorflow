import { afterEach, describe, expect, it } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { evidenceText, reasonText, recommendationTitle } from "./serverWords";

afterEach(() => setActiveLocale("en"));

describe("the server's English sentences", () => {
  it("read the same in English", () => {
    for (const reason of ["No data yet", "No data for 1 second", "No data for 5 minutes", "No data for over 2 days", "Was silent for 3 hours", "Closed, expected open"]) {
      expect(reasonText(reason)).toBe(reason);
    }
    for (const seen of ["nginx.service is running", "port 80 is listening", "/run/docker.sock exists but the agent may not use it", "/run/docker.sock exists", "pvesh succeeded", "/mnt is mounted from nas (nfs)"]) {
      expect(evidenceText(seen)).toBe(seen);
    }
    expect(recommendationTitle({ title: "/mnt is a share on nas" })).toBe("/mnt is a share on nas");
  });

  it("read in French, with the software's French name", () => {
    setActiveLocale("fr");
    expect(reasonText("No data yet")).toBe("Pas encore de données");
    expect(reasonText("No data for 5 minutes")).toBe("Aucune donnée depuis 5 minutes");
    expect(evidenceText("port 80 is listening")).toBe("le port 80 est à l’écoute");
    expect(recommendationTitle({ title: "A web server is running", name: { en: "A web server", fr: "Un serveur web" } })).toBe("Un serveur web fonctionne");
    // An older server gives no name.
    expect(recommendationTitle({ title: "nginx is running" })).toBe("nginx fonctionne");
  });
});
