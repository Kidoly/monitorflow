import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setActiveLocale } from "@/i18n/locale";
import type { SnmpLookup } from "@/lib/api";
import { As, customerAdmin, single, viewer } from "@/test/admin";
import { stubFetch } from "@/test/fetch";

import { SnmpLibraryPage, entriesOf, entriesText } from "./SnmpLibrary";

vi.mock("next/navigation", () => import("@/test/navigation"));

const builtin: SnmpLookup = {
  id: "builtin:truth_value",
  builtin: true,
  customer_id: null,
  name: "True or false (TruthValue)",
  entries: [
    { value: 1, name: "True", state: "ok" },
    { value: 2, name: "False", state: "critical" },
  ],
  otherwise: "warning",
  used_by: 0,
  updated_at: null,
  can_change: false,
};

const raid: SnmpLookup = {
  ...builtin,
  id: "l1",
  builtin: false,
  customer_id: "c1",
  name: "RAID state",
  entries: [
    { value: 1, name: "Normal", state: "ok" },
    { value: 10, max: 19, name: "Degraded", state: "critical" },
  ],
  used_by: 2,
  can_change: true,
};

const admin = single(customerAdmin);

afterEach(() => setActiveLocale("en"));

describe("SnmpLibraryPage", () => {
  it("lists lookups and MIBs, built-in ones without buttons", async () => {
    stubFetch({
      "GET /api/snmp-lookups": { status: 200, body: { lookups: [builtin, raid] } },
      "GET /api/snmp-mibs": {
        status: 200,
        body: { mibs: [{ id: "m1", customer_id: "c1", module: "TEST-NAS-MIB", file_name: "nas.txt", objects: 14, uploaded_at: "2026-11-19T10:00:00Z", can_change: true }] },
      },
    });
    render(
      <As user={admin}>
        <SnmpLibraryPage />
      </As>,
    );
    const user = userEvent.setup();
    const lookups = await screen.findByRole("region", { name: "Lookups" });
    expect(lookups).toHaveTextContent("Any value missing from a lookup gives a warning.");
    const rows = within(lookups).getAllByRole("listitem");
    // A built-in lookup's MIB type stands apart from its name.
    expect(rows[0]).toHaveTextContent(/^True or false\s*TruthValue\s*Built in/);
    expect(within(rows[0]!).queryByRole("button")).toBeNull();
    expect(within(rows[1]!).getByLabelText("1 = Normal, 10..19 = Degraded")).toHaveTextContent("1 Normal10..19 Degraded");
    expect(rows[1]).toHaveTextContent("2 checks");
    expect(within(rows[1]!).getByRole("button", { name: "Change RAID state" })).toBeInTheDocument();
    expect(await screen.findByRole("tab", { name: "MIB files 1" })).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "MIB files 1" }));
    const mibs = screen.getByRole("region", { name: "MIB files" });
    expect(mibs).toHaveTextContent("TEST-NAS-MIB");
    expect(mibs).toHaveTextContent("14 objects");
  });

  it("uploads files and makes a lookup of what they name", async () => {
    const fetchMock = stubFetch({
      "GET /api/snmp-lookups": { status: 200, body: { lookups: [builtin] } },
      "GET /api/snmp-mibs": { status: 200, body: { mibs: [] } },
      "POST /api/snmp-mibs": {
        status: 201,
        body: {
          mibs: [{ id: "m1", customer_id: "c1", module: "TEST-NAS-MIB", file_name: "nas.txt", objects: 3, uploaded_at: "2026-11-19T10:00:00Z", can_change: true }],
          offered_lookups: [{ name: "raidStatus", module: "TEST-NAS-MIB", entries: [{ value: 1, name: "normal", state: "ok" }, { value: 12, name: "crashed", state: "critical" }] }],
        },
      },
      "POST /api/snmp-lookups": { status: 201, body: raid },
    });
    render(
      <As user={admin}>
        <SnmpLibraryPage />
      </As>,
    );
    fireEvent.click(await screen.findByRole("tab", { name: /MIB files/ }));
    const input = screen.getByLabelText("Upload MIB files");
    const file = new File(["TEST-NAS-MIB DEFINITIONS ::= BEGIN END"], "nas.txt", { type: "text/plain" });
    fireEvent.change(input, { target: { files: [file] } });
    expect(await screen.findByText("Added: TEST-NAS-MIB.")).toBeInTheDocument();
    const upload = fetchMock.mock.calls.find(([url, init]) => url === "/api/snmp-mibs" && init?.method === "POST")!;
    expect(JSON.parse(String(upload[1]?.body))).toEqual({ files: [{ name: "nas.txt", text: "TEST-NAS-MIB DEFINITIONS ::= BEGIN END" }] });

    fireEvent.click(screen.getByRole("button", { name: "Make a lookup of raidStatus" }));
    const form = screen.getByRole("form", { name: "New SNMP lookup" });
    expect(within(form).getByRole("textbox", { name: "Name" })).toHaveValue("raidStatus");
    expect(within(form).getByRole("textbox", { name: "Value 2" })).toHaveValue("12");
    expect(within(form).getByRole("combobox", { name: "State of value 2" })).toHaveValue("critical");
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(fetchMock.mock.calls.some(([url, init]) => url === "/api/snmp-lookups" && init?.method === "POST")).toBe(true));
    const made = fetchMock.mock.calls.find(([url, init]) => url === "/api/snmp-lookups" && init?.method === "POST")!;
    expect(JSON.parse(String(made[1]?.body))).toEqual({
      name: "raidStatus",
      entries: [
        { value: 1, name: "normal", state: "ok" },
        { value: 12, name: "crashed", state: "critical" },
      ],
      otherwise: "warning",
    });
  });

  it("changes a lookup in place of the page, ranges as typed", async () => {
    const fetchMock = stubFetch({
      "GET /api/snmp-lookups": { status: 200, body: { lookups: [builtin, raid] } },
      "GET /api/snmp-mibs": { status: 200, body: { mibs: [] } },
      "PUT /api/snmp-lookups/l1": { status: 200, body: raid },
    });
    const user = userEvent.setup();
    render(
      <As user={admin}>
        <SnmpLibraryPage />
      </As>,
    );
    await user.click(await screen.findByRole("button", { name: "Change RAID state" }));
    const form = screen.getByRole("form", { name: "Change RAID state" });
    expect(screen.queryByRole("tablist")).not.toBeInTheDocument();
    expect(within(form).getByRole("textbox", { name: "Value 2" })).toHaveValue("10..19");
    await user.click(within(form).getByRole("button", { name: "+ Value" }));
    await user.type(within(form).getByRole("textbox", { name: "Value 3" }), "20..1");
    await user.type(within(form).getByRole("textbox", { name: "Name of value 3" }), "Broken");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(within(form).getByRole("alert")).toHaveTextContent("Value 3:");
    await user.click(within(form).getByRole("button", { name: "Remove value 3" }));
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(fetchMock).toHaveBeenCalledWith("/api/snmp-lookups/l1", expect.objectContaining({ method: "PUT" })));
    expect(await screen.findByRole("tablist")).toBeInTheDocument();
  });

  it("is for administrators, and speaks French", async () => {
    stubFetch({ "GET /api/snmp-lookups": { status: 200, body: { lookups: [] } }, "GET /api/snmp-mibs": { status: 200, body: { mibs: [] } } });
    const { unmount } = render(
      <As user={viewer}>
        <SnmpLibraryPage />
      </As>,
    );
    expect(screen.getByText("Lookups and MIBs are for administrators")).toBeInTheDocument();
    unmount();
    setActiveLocale("fr");
    render(
      <As user={admin}>
        <SnmpLibraryPage />
      </As>,
    );
    expect(await screen.findByRole("heading", { name: "SNMP" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /^Tables de correspondance/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "+ Nouvelle table" })).toBeInTheDocument();
  });
});

describe("lookup entries", () => {
  it("read back what the form holds, or the first one that does not", () => {
    const entry = (patch: object) => ({ match: "1", name: "OK", state: "ok" as const, ...patch });
    expect(
      entriesOf([entry({}), entry({ match: "10..19", name: "Degraded" }), entry({ match: "on", name: "On" }), entry({ match: '"7"', name: "Seven" })]),
    ).toEqual([
      { value: 1, name: "OK", state: "ok" },
      { value: 10, max: 19, name: "Degraded", state: "ok" },
      { text: "on", name: "On", state: "ok" },
      { text: "7", name: "Seven", state: "ok" },
    ]);
    expect(entriesOf([entry({}), entry({ match: "1.5" })])).toBe(2);
    expect(entriesOf([entry({ match: "5..1" })])).toBe(1);
    expect(entriesOf([entry({ name: " " })])).toBe(1);
    expect(entriesOf([entry({ match: "" })])).toBe(1);
    expect(entriesText([{ text: "on", name: "On", state: "ok" }])).toBe("“on” = On");
  });
});
