import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { LinkInputBar } from "../components/LinkInputBar";

describe("LinkInputBar", () => {
  it("says only 'Paste link' and shows no provider names", () => {
    const { container } = render(<LinkInputBar busy={false} error={null} onSubmit={() => {}} />);
    const input = screen.getByLabelText("Paste link") as HTMLInputElement;
    expect(input.placeholder).toBe("Paste link");
    expect(container.textContent).not.toMatch(/google|onedrive/i);
    expect(container.querySelector(".link-bar")).toBeInTheDocument();
    expect(container.querySelector(".link-submit")).toBeInTheDocument();
  });

  it("submits on Enter and on the circular button, without auto-starting", () => {
    const onSubmit = vi.fn();
    render(<LinkInputBar busy={false} error={null} onSubmit={onSubmit} />);
    const input = screen.getByLabelText("Paste link");
    fireEvent.change(input, { target: { value: "  https://drive.google.com/file/d/abcdefghijkl/view  " } });
    expect(onSubmit).not.toHaveBeenCalled();
    fireEvent.submit(input.closest("form")!);
    expect(onSubmit).toHaveBeenCalledWith("https://drive.google.com/file/d/abcdefghijkl/view");
    fireEvent.click(screen.getByLabelText("Analyse link"));
    expect(onSubmit).toHaveBeenCalledTimes(2);
  });

  it("shows a clear button only when there is text", () => {
    const { container } = render(<LinkInputBar busy={false} error={null} onSubmit={() => {}} />);
    const clear = container.querySelector(".link-clear")!;
    expect(clear).not.toHaveClass("visible");
    fireEvent.change(screen.getByLabelText("Paste link"), { target: { value: "x" } });
    expect(clear).toHaveClass("visible");
    fireEvent.click(clear);
    expect((screen.getByLabelText("Paste link") as HTMLInputElement).value).toBe("");
  });

  it("shows a loading indicator and inline errors", () => {
    const { rerender } = render(<LinkInputBar busy error={null} onSubmit={() => {}} />);
    expect(screen.getByLabelText("Loading")).toBeInTheDocument();
    expect(screen.getByLabelText("Analyse link")).toBeDisabled();
    rerender(<LinkInputBar busy={false} error="Only Google Drive and OneDrive links are supported." onSubmit={() => {}} />);
    expect(screen.getByRole("alert")).toHaveTextContent("Only Google Drive");
  });
});
