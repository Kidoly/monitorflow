import { act, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { LocaleProvider } from "@/i18n/LocaleProvider";
import { applyLocale } from "@/i18n/locale";

import { DocumentTitle } from "./DocumentTitle";

afterEach(() => localStorage.clear());

describe("DocumentTitle", () => {
  it("follows the language, on load, after a navigation and on a switch", async () => {
    localStorage.setItem("monitorflow.locale", "fr");
    document.head.innerHTML = "<title>Fleet · MonitorFlow</title>";
    render(
      <LocaleProvider>
        <DocumentTitle />
      </LocaleProvider>,
    );
    expect(document.title).toBe("Parc · MonitorFlow");

    // Next replaces the element, or its text.
    document.head.innerHTML = "<title>Settings · MonitorFlow</title>";
    await waitFor(() => expect(document.title).toBe("Paramètres · MonitorFlow"));
    document.querySelector("title")!.firstChild!.nodeValue = "Tags · MonitorFlow";
    await waitFor(() => expect(document.title).toBe("Étiquettes · MonitorFlow"));

    act(() => applyLocale("en"));
    expect(document.title).toBe("Tags · MonitorFlow");
  });

  it("leaves a title made from data", async () => {
    localStorage.setItem("monitorflow.locale", "fr");
    document.head.innerHTML = "<title>Server · MonitorFlow</title>";
    render(
      <LocaleProvider>
        <DocumentTitle />
      </LocaleProvider>,
    );
    document.title = "web-1 · MonitorFlow";
    await new Promise((resolve) => setTimeout(resolve));
    expect(document.title).toBe("web-1 · MonitorFlow");
  });
});
