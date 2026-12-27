import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { Advanced, BackLink, Field, FieldGroup, FormActions, FormCard, FormCell } from "./Form";

describe("Field", () => {
  it("is the label of its control: a click on the words focuses it", async () => {
    const user = userEvent.setup();
    render(
      <Field label="Site name" hint="As it shows in the fleet.">
        <input />
      </Field>,
    );
    const input = screen.getByRole("textbox", { name: "Site name" });
    expect(input).toHaveAccessibleDescription("As it shows in the fleet.");
    expect(input).not.toHaveFocus();
    await user.click(screen.getByText("Site name"));
    expect(input).toHaveFocus();
    expect(screen.getByText("As it shows in the fleet.")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows the error in place of the hint, as an alert", () => {
    render(
      <Field label="Port" hint="587 for STARTTLS." error="Enter a port between 1 and 65535.">
        <input />
      </Field>,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Enter a port between 1 and 65535.");
    expect(screen.queryByText("587 for STARTTLS.")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Port" })).toHaveAccessibleDescription("Enter a port between 1 and 65535.");
  });

  it("marks an optional field after its label", () => {
    render(
      <Field label="Description" optional="(optional)">
        <input />
      </Field>,
    );
    expect(screen.getByRole("textbox", { name: /^Description/ })).toBeInTheDocument();
    expect(screen.getByText("Description").closest("label")).toHaveTextContent("Description (optional)");
  });
});

describe("FieldGroup", () => {
  it("is a fieldset named by its legend, with the hint under the controls", () => {
    render(
      <FieldGroup label="Scope" hint="Who the rule applies to.">
        <label>
          <input type="radio" name="scope" /> A whole site
        </label>
        <label>
          <input type="radio" name="scope" /> Chosen servers
        </label>
      </FieldGroup>,
    );
    const group = screen.getByRole("group", { name: "Scope" });
    expect(group.tagName).toBe("FIELDSET");
    expect(within(group).getAllByRole("radio")).toHaveLength(2);
    expect(within(group).getByText("Who the rule applies to.")).toBeInTheDocument();
  });
});

describe("FormCard", () => {
  it("is a form named by its title, with the description and actions", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn((e: { preventDefault: () => void }) => e.preventDefault());
    render(
      <FormCard title="New site" description="A site groups the servers of one place." onSubmit={onSubmit}>
        <Field label="Name">
          <input />
        </Field>
        <FormActions>
          <button type="submit">Create the site</button>
        </FormActions>
      </FormCard>,
    );
    const form = screen.getByRole("form", { name: "New site" });
    expect(within(form).getByRole("heading", { level: 2, name: "New site" })).toBeInTheDocument();
    expect(within(form).getByText("A site groups the servers of one place.")).toBeInTheDocument();
    await user.click(within(form).getByRole("button", { name: "Create the site" }));
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
});

describe("FormCell", () => {
  it("keeps a control and what goes with it in one place of the form", () => {
    render(
      <FormCard title="Channel">
        <FormCell>
          <Field label="Webhook URL">
            <input />
          </Field>
          <button type="button">Where to find it?</button>
        </FormCell>
      </FormCard>,
    );
    const cell = screen.getByRole("button", { name: "Where to find it?" }).parentElement!;
    expect(cell).toContainElement(screen.getByRole("textbox", { name: "Webhook URL" }));
    expect(cell.parentElement).toBe(screen.getByRole("form", { name: "Channel" }));
  });
});

describe("Advanced", () => {
  it("folds its fields under a summary that opens them", async () => {
    const user = userEvent.setup();
    render(
      <Advanced summary="Advanced" note="optional">
        <Field label="Timeout">
          <input />
        </Field>
      </Advanced>,
    );
    const summary = screen.getByText("Advanced").closest("summary")!;
    expect(summary).toHaveTextContent("▸ Advanced · optional");
    expect(screen.getByRole("textbox", { name: "Timeout" })).not.toBeVisible();
    await user.click(summary);
    expect(screen.getByRole("textbox", { name: "Timeout" })).toBeVisible();
  });

  it("starts open with open", () => {
    render(
      <Advanced summary="Advanced" open>
        <Field label="Timeout">
          <input />
        </Field>
      </Advanced>,
    );
    expect(screen.getByRole("textbox", { name: "Timeout" })).toBeVisible();
  });
});

describe("BackLink", () => {
  it("is a link named by its words, the arrow hidden", () => {
    render(<BackLink href="/sites/">Sites</BackLink>);
    const link = screen.getByRole("link", { name: "Sites" });
    expect(link).toHaveAttribute("href", expect.stringMatching(/^\/sites\/?$/));
    expect(link).toHaveTextContent("← Sites");
  });
});
