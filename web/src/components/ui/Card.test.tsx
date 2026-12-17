import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { Card, ListRow, RowList } from "./Card";
import styles from "./Card.module.css";

describe("Card", () => {
  it("is a region named by its title, with the meta, actions and description", () => {
    render(
      <Card
        title="Notification channels"
        meta="· 3"
        actions={<button type="button">Add a channel</button>}
        description="Where alerts are sent when an incident opens."
      >
        <p>Body</p>
      </Card>,
    );
    const region = screen.getByRole("region", { name: /^Notification channels/ });
    const heading = within(region).getByRole("heading", { level: 2, name: /^Notification channels/ });
    expect(heading).toHaveTextContent("Notification channels · 3");
    expect(within(region).getByRole("button", { name: "Add a channel" })).toBeInTheDocument();
    expect(within(region).getByText("Where alerts are sent when an incident opens.")).toBeInTheDocument();
    expect(within(region).getByText("Body")).toBeInTheDocument();
  });

  it("gives an h3 at level 3", () => {
    render(<Card title="Sessions" level={3} />);
    expect(screen.getByRole("heading", { level: 3, name: "Sessions" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 2 })).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Sessions" })).toBeInTheDocument();
  });

  it("draws the title in small capitals with caps", () => {
    render(<Card title="Account" caps />);
    expect(screen.getByRole("heading", { name: "Account" })).toHaveClass(styles.caps!);
  });

  it("is no named region without a title", () => {
    render(
      <Card actions={<button type="button">Refresh</button>}>
        <p>Only content</p>
      </Card>,
    );
    expect(screen.queryByRole("region")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh" })).toBeInTheDocument();
  });
});

describe("RowList and ListRow", () => {
  it("makes a row with href a link reading title, description, status, then the chevron", () => {
    render(
      <RowList>
        <ListRow
          title="relay-paris"
          description="192.0.2.10, 14 agents"
          status="Online"
          href="/relays/view/?id=relay-paris"
          actions={<button type="button">Restart</button>}
        />
      </RowList>,
    );
    const list = screen.getByRole("list");
    expect(within(list).getAllByRole("listitem")).toHaveLength(1);
    const link = within(list).getByRole("link", { name: /^relay-paris/ });
    expect(link).toHaveAttribute("href", expect.stringMatching(/^\/relays\/view\/?\?id=relay-paris$/));
    expect(link).toHaveTextContent("relay-paris192.0.2.10, 14 agentsOnline›");
    // The chevron is drawn, not read.
    expect(within(link).getByText("›")).toHaveAttribute("aria-hidden", "true");
    // With href the row is the link: no actions inside it.
    expect(screen.queryByRole("button", { name: "Restart" })).not.toBeInTheDocument();
  });

  it("shows the actions of a row without href, and no chevron", () => {
    render(
      <RowList>
        <ListRow title="Slack #ops" description="Webhook" status="Failing" actions={<button type="button">Test</button>} />
        <ListRow title="E-mail" />
      </RowList>,
    );
    const items = screen.getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(within(items[0]!).getByRole("button", { name: "Test" })).toBeInTheDocument();
    expect(items[0]).toHaveTextContent("Slack #opsWebhookFailingTest");
    expect(items[0]).not.toHaveTextContent("›");
    expect(items[1]).toHaveTextContent(/^E-mail$/);
  });
});
