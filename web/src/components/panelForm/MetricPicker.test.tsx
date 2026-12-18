import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import { ALL_METRICS } from "@/lib/demo/series";

import { MetricPicker } from "./MetricPicker";

function picker({ metrics = ALL_METRICS as string[] | null, value = "metric:monitorflow_cpu_usage_ratio", current = "monitorflow_cpu_usage_ratio" } = {}) {
  const onChange = vi.fn();
  render(
    <>
      <label id="show" htmlFor="show-input">
        Afficher
      </label>
      <MetricPicker id="show-input" labelledBy="show" metrics={metrics} current={current} value={value} onChange={onChange} />
    </>,
  );
  return { field: screen.getByRole("combobox", { name: "Afficher" }), onChange };
}

const headings = () => screen.getAllByRole("group").map((g) => g.getAttribute("aria-labelledby")).map((id) => document.getElementById(id!)!.textContent);

describe("MetricPicker", () => {
  it("lists the health sources and the demo's metrics in groups, named and with their unit", async () => {
    setActiveLocale("fr");
    const user = userEvent.setup();
    const { field } = picker();
    expect(field).toHaveValue("Utilisation CPU");
    expect(field).toHaveAccessibleDescription("en %");
    await user.click(field);
    expect(headings()).toEqual(["Santé", "Fréquentes", "Système", "Processeur", "Mémoire", "Disque", "Réseau"]);
    const health = screen.getByRole("group", { name: "Santé" });
    expect(within(health).getAllByRole("option").map((o) => o.textContent?.trim())).toEqual([
      "État des serveurs",
      "Alertes",
      "Notes (texte)",
      "Une carte réseau",
    ]);
    const memory = screen.getByRole("group", { name: "Mémoire" });
    expect(within(memory).getByRole("option", { name: "Mémoire disponible en %" })).toBeInTheDocument();
    expect(within(memory).getByRole("option", { name: "Mémoire disponible en octets" })).toBeInTheDocument();
    // No option shows a technical name but the active one.
    const names = screen.getAllByRole("option").map((o) => o.textContent ?? "");
    expect(names.filter((n) => n.includes("monitorflow_"))).toEqual(["Utilisation CPU monitorflow_cpu_usage_ratio en %"]);
    expect(screen.getAllByRole("option", { name: /Mémoire disponible en octets/ })[0]).toHaveAttribute("title", "monitorflow_memory_available_bytes");
  });

  it("finds a metric by its label without accents, by its group or by its technical name, and chooses it", async () => {
    setActiveLocale("fr");
    const user = userEvent.setup();
    const { field, onChange } = picker();
    await user.click(field);
    await user.keyboard("memoire");
    expect(screen.getAllByRole("option").map((o) => o.textContent?.replace(/monitorflow_\S+/, "").replace(/\s+/g, " ").trim())).toEqual([
      "Mémoire disponible en %",
      "Mémoire disponible en octets",
      "Mémoire totale en octets",
      "Mémoire utilisée en octets",
      "Swap libre en octets",
      "Swap totale en octets",
    ]);
    await user.clear(field);
    await user.keyboard("diskio_queue");
    expect(screen.getAllByRole("option")).toHaveLength(1);
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenCalledWith("metric:monitorflow_diskio_queue_depth");
  });

  it("chooses a health source", async () => {
    setActiveLocale("en");
    const user = userEvent.setup();
    const { field, onChange } = picker();
    await user.click(field);
    await user.click(screen.getByRole("option", { name: "Alerts" }));
    expect(onChange).toHaveBeenCalledWith("alerts");
  });

  it("keeps the panel's metric while the list loads, and says it is loading", async () => {
    setActiveLocale("en");
    const user = userEvent.setup();
    const { field } = picker({ metrics: null, value: "metric:monitorflow_authentik_up", current: "monitorflow_authentik_up" });
    expect(field).toHaveValue("Authentik up");
    await user.click(field);
    expect(screen.getByText("Loading the metrics…")).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Other" })).toBeInTheDocument();
  });
});
