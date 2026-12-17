import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { AttentionBanner, AttentionNote } from "./AttentionBanner";

describe("AttentionBanner", () => {
  it("is a region named by its title, with the fix as a link", () => {
    render(
      <AttentionBanner title="Nobody is notified yet" action={{ href: "/settings/notifications/", label: "Add a channel" }}>
        <AttentionNote>Incidents open, but no channel sends them anywhere.</AttentionNote>
      </AttentionBanner>,
    );
    const banner = screen.getByRole("region", { name: "Nobody is notified yet" });
    expect(within(banner).getByRole("link", { name: "Add a channel" })).toHaveAttribute(
      "href",
      expect.stringMatching(/^\/settings\/notifications\/?$/),
    );
    expect(within(banner).getByText("Incidents open, but no channel sends them anywhere.")).toBeInTheDocument();
  });

  it("shows other buttons when the fix is not a link", () => {
    render(
      <AttentionBanner tone="bad" title="The certificate authority expires in 3 days" actions={<button type="button">Renew</button>} />,
    );
    const banner = screen.getByRole("region", { name: "The certificate authority expires in 3 days" });
    expect(within(banner).getByRole("button", { name: "Renew" })).toBeInTheDocument();
    expect(within(banner).queryByRole("link")).not.toBeInTheDocument();
  });

  it("has no actions without action or actions", () => {
    render(<AttentionBanner title="AI is off" />);
    const banner = screen.getByRole("region", { name: "AI is off" });
    expect(within(banner).queryByRole("link")).not.toBeInTheDocument();
    expect(within(banner).queryByRole("button")).not.toBeInTheDocument();
  });
});

describe("AttentionNote", () => {
  it("is a paragraph of its words", () => {
    render(<AttentionNote>Ask an administrator to add one.</AttentionNote>);
    expect(screen.getByRole("paragraph")).toHaveTextContent("Ask an administrator to add one.");
  });
});
