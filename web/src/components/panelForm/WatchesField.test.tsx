import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";

import { WatchesField } from "./WatchesField";

const options = (field: HTMLElement) => [...field.querySelectorAll("option")].map((o) => [o.value, o.textContent]);

describe("WatchesField", () => {
  it("names CPU cores, the total first, and gives back no instance for all of them", async () => {
    setActiveLocale("fr");
    const onChange = vi.fn();
    render(<WatchesField metric="monitorflow_cpu_usage_ratio" instances={["1", "0", "total", "10"]} value="total" onChange={onChange} />);
    const field = screen.getByLabelText("Cœur CPU");
    expect(field).toHaveValue("total");
    expect(options(field)).toEqual([
      ["", "Tous les cœurs"],
      ["total", "Total"],
      ["0", "Cœur 0"],
      ["1", "Cœur 1"],
      ["10", "Cœur 10"],
    ]);
    await userEvent.selectOptions(field, "");
    expect(onChange).toHaveBeenLastCalledWith(undefined);
    await userEvent.selectOptions(field, "0");
    expect(onChange).toHaveBeenLastCalledWith("0");
  });

  it("says mount point for a disk and interface for the network", () => {
    setActiveLocale("fr");
    render(
      <>
        <WatchesField metric="monitorflow_disk_used_ratio" instances={["/var", "/"]} value={undefined} onChange={() => {}} />
        <WatchesField metric="monitorflow_net_receive_bytes_per_second" instances={["eth0", "eth1"]} value={undefined} onChange={() => {}} />
      </>,
    );
    expect(options(screen.getByLabelText("Point de montage"))).toEqual([
      ["", "Tous les points de montage"],
      ["/", "/"],
      ["/var", "/var"],
    ]);
    expect(screen.getByLabelText("Interface")).toHaveValue("");
    expect(options(screen.getByLabelText("Interface"))[0]).toEqual(["", "Toutes les interfaces"]);
  });

  it("keeps the glossary's Watches for the rest", () => {
    setActiveLocale("en");
    render(<WatchesField metric="monitorflow_services_active" instances={["nginx", "postgresql"]} value={undefined} onChange={() => {}} />);
    expect(options(screen.getByLabelText("Watches"))[0]).toEqual(["", "All"]);
  });

  it("stays hidden without a choice, and shows an instance the panel watches though no server reports it", () => {
    setActiveLocale("en");
    const { rerender } = render(<WatchesField metric="monitorflow_memory_available_ratio" instances={[]} value={undefined} onChange={() => {}} />);
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
    rerender(<WatchesField metric="monitorflow_disk_used_ratio" instances={["/"]} value={undefined} onChange={() => {}} />);
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
    rerender(<WatchesField metric="monitorflow_disk_used_ratio" instances={["/"]} value="/data" onChange={() => {}} />);
    expect(screen.getByLabelText("Mount point")).toHaveValue("/data");
  });
});
