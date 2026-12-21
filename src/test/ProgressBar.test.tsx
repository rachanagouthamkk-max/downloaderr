import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { ProgressBar } from "../components/ProgressBar";

describe("ProgressBar", () => {
  it("shows the floored percentage from real bytes, above the bar", () => {
    const { container } = render(<ProgressBar downloadedBytes={32} totalBytes={50} />);
    const heading = container.querySelector(".progress-heading")!;
    expect(heading.textContent).toBe("64%");
    // The percentage is a sibling above the track, not inside the moving fill.
    expect(heading.nextElementSibling).toHaveClass("progress-track");
    expect(container.querySelector(".progress-fill")!.textContent).toBe("");
    const bar = screen.getByRole("progressbar");
    expect(bar).toHaveAttribute("aria-valuenow", "64");
    expect((container.querySelector(".progress-fill") as HTMLElement).style.width).toBe("64%");
  });

  it("clamps to 0–100 and floors", () => {
    const { container, rerender } = render(<ProgressBar downloadedBytes={999} totalBytes={1000} />);
    expect(container.querySelector(".progress-heading")!.textContent).toBe("99%");
    rerender(<ProgressBar downloadedBytes={2000} totalBytes={1000} />);
    expect(container.querySelector(".progress-heading")!.textContent).toBe("100%");
  });

  it("uses an indeterminate state when the size is unknown", () => {
    const { container } = render(<ProgressBar downloadedBytes={10} totalBytes={null} />);
    expect(container.querySelector(".progress-heading")!.textContent).toBe("Downloading…");
    expect(container.querySelector(".progress-fill")).toHaveClass("indeterminate");
    expect(screen.getByRole("progressbar")).not.toHaveAttribute("aria-valuenow");
  });

  it("never animates when an unknown-size file is not transferring", () => {
    const { container } = render(<ProgressBar downloadedBytes={0} totalBytes={null} active={false} />);
    expect(container.querySelector(".progress-fill")).not.toHaveClass("indeterminate");
  });

  it("has a compact variant for clips", () => {
    const { container } = render(<ProgressBar downloadedBytes={6} totalBytes={10} compact />);
    expect(container.querySelector(".download-progress")).toHaveClass("compact");
    expect(container.querySelector(".progress-heading")!.textContent).toBe("60%");
  });
});
