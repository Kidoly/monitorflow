import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { type SummaryTile, SummaryTiles } from "./SummaryTiles";

const TILES: SummaryTile[] = [
  { key: "version", label: "Server version", value: "0.15.0, up to date", tone: "ok", href: "/settings/updates/" },
  { key: "ca", label: "Certificate authority", value: "Expires in 3 days", tone: "warn", href: "/settings/certificates/" },
  { key: "ai", label: "AI", value: "Off" },
];

describe("SummaryTiles", () => {
  it("is a region named by its label, the tiles with href links to their page", () => {
    render(<SummaryTiles label="Where things stand" tiles={TILES} />);
    const region = screen.getByRole("region", { name: "Where things stand" });
    const links = within(region).getAllByRole("link");
    expect(links).toHaveLength(2);
    expect(within(region).getByRole("link", { name: /^Server version/ })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/updates\/?$/),
    );
    expect(links[0]).toHaveTextContent("Server version0.15.0, up to date");
    // Without href the tile is a fact, not a link.
    expect(within(region).getByText("AI")).not.toHaveAttribute("href");
    expect(within(region).getByText("Off")).toBeInTheDocument();
  });

  it("hides the values while loading, keeping the labels", () => {
    render(<SummaryTiles label="Where things stand" tiles={TILES} loading />);
    const region = screen.getByRole("region", { name: "Where things stand" });
    expect(within(region).getByText("Server version")).toBeInTheDocument();
    expect(within(region).getByText("AI")).toBeInTheDocument();
    expect(within(region).queryByText("0.15.0, up to date")).not.toBeInTheDocument();
    expect(within(region).queryByText("Off")).not.toBeInTheDocument();
    expect(within(region).getByRole("link", { name: "Server version" })).toBeInTheDocument();
  });
});
