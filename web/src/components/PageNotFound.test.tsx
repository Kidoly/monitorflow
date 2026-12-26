import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import NotFoundPage, { metadata } from "@/app/not-found";
import { setActiveLocale } from "@/i18n/locale";
import { stubFetch } from "@/test/fetch";
import { setUrl } from "@/test/navigation";
import { SHELL_ROUTES } from "@/test/shell";

vi.mock("next/navigation", () => import("@/test/navigation"));

const alice = { id: "u1", username: "alice", roles: [{ role: "viewer", site_id: null }] };

describe("an address without a page", () => {
  beforeEach(() => {
    setUrl("/no/such/page/");
    stubFetch({ ...SHELL_ROUTES, "GET /api/auth/me": { status: 200, body: alice } });
  });

  it("keeps the menu and leads back to the fleet, in the person's language", async () => {
    setActiveLocale("fr");
    render(<NotFoundPage />);
    expect(await screen.findByRole("heading", { name: "Page introuvable" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Retour au parc" })).toHaveAttribute("href", "/");
    expect(screen.getByRole("navigation", { name: "Main" })).toBeInTheDocument();
  });

  it("names its tab", () => {
    expect(metadata.title).toBe("Page not found · MonitorFlow");
  });
});
