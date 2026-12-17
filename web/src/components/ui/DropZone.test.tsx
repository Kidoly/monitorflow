import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { DropZone } from "./DropZone";

const file = (name: string) => new File(["hosts: []"], name, { type: "application/yaml" });

function renderZone(props: Partial<Parameters<typeof DropZone>[0]> = {}) {
  const onFiles = vi.fn();
  render(
    <DropZone
      title="Drop your export files here"
      hint="or click to choose them, .yaml or .json"
      label="Export files"
      onFiles={onFiles}
      {...props}
    />,
  );
  return onFiles;
}

describe("DropZone", () => {
  it("labels its file input and shows the title and hint", () => {
    renderZone({ accept: ".yaml,.json" });
    const input = screen.getByLabelText("Export files");
    expect(input).toHaveAttribute("type", "file");
    expect(input).toHaveAttribute("accept", ".yaml,.json");
    expect(screen.getByText("Drop your export files here")).toBeInTheDocument();
    expect(screen.getByText("or click to choose them, .yaml or .json")).toBeInTheDocument();
  });

  it("passes the chosen files on", async () => {
    const user = userEvent.setup();
    const onFiles = renderZone({ multiple: true });
    const files = [file("zabbix.yaml"), file("prtg.yaml")];
    await user.upload(screen.getByLabelText("Export files"), files);
    expect(onFiles).toHaveBeenCalledTimes(1);
    expect(onFiles).toHaveBeenCalledWith(files);
  });

  it("lets the same file be chosen again", async () => {
    const user = userEvent.setup();
    const onFiles = renderZone();
    const license = file("license.json");
    await user.upload(screen.getByLabelText("Export files"), license);
    await user.upload(screen.getByLabelText("Export files"), license);
    expect(onFiles).toHaveBeenCalledTimes(2);
    expect(onFiles).toHaveBeenLastCalledWith([license]);
  });

  it("does not call onFiles for an empty selection", () => {
    const onFiles = renderZone();
    fireEvent.change(screen.getByLabelText("Export files"), { target: { files: [] } });
    expect(onFiles).not.toHaveBeenCalled();
  });

  it("takes dropped files, only the first one without multiple", () => {
    const onFiles = renderZone();
    const files = [file("zabbix.yaml"), file("prtg.yaml")];
    fireEvent.drop(screen.getByText("Drop your export files here"), { dataTransfer: { files } });
    expect(onFiles).toHaveBeenCalledWith([files[0]]);
  });

  it("ignores files when disabled", async () => {
    const user = userEvent.setup();
    const onFiles = renderZone({ disabled: true });
    const input = screen.getByLabelText("Export files");
    expect(input).toBeDisabled();
    await user.upload(input, file("zabbix.yaml"));
    fireEvent.drop(screen.getByText("Drop your export files here"), { dataTransfer: { files: [file("prtg.yaml")] } });
    expect(onFiles).not.toHaveBeenCalled();
  });
});
