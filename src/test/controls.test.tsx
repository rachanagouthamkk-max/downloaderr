import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { CancelConfirmationDialog } from "../components/CancelConfirmationDialog";
import { DownloadTaskCard } from "../components/DownloadTaskCard";
import { GlobalDownloadControls } from "../components/GlobalDownloadControls";
import type { TaskView } from "../lib/types";
import { store } from "../state/store";

function task(extra: Partial<TaskView> = {}): TaskView {
  return {
    id: 7,
    code: "G1",
    name: "Video project",
    provider: "google",
    status: "downloading",
    error: null,
    destination: "/Volumes/SSD/Projects",
    volumeLabel: "SSD",
    createdAt: 0,
    completedAt: null,
    totalBytes: 50_000_000_000,
    downloadedBytes: 32_000_000_000,
    sizeKnown: true,
    totalFiles: 24,
    completedFiles: 15,
    activeFiles: 3,
    failedFiles: 0,
    files: [],
    ...extra,
  };
}

const noop = () => {};
const cardProps = {
  dragging: false,
  dragOffset: 0,
  onDragStart: noop,
  onDragMove: noop,
  onDragEnd: noop,
  onCancelTask: noop,
  onCancelFile: noop,
};

beforeEach(() => {
  store.reset();
  vi.mocked(invoke).mockClear();
});

describe("GlobalDownloadControls", () => {
  it("offers only Pause all and Resume all — never Cancel all", () => {
    store.set({ tasks: [task()] });
    render(<GlobalDownloadControls />);
    expect(screen.getByRole("button", { name: /pause all/i })).toBeEnabled();
    expect(screen.getByRole("button", { name: /resume all/i })).toBeInTheDocument();
    expect(screen.queryByText(/cancel all/i)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /pause all/i }));
    expect(invoke).toHaveBeenCalledWith("pause_all");
  });
});

describe("CancelConfirmationDialog", () => {
  it("explains that only local partial data is deleted (file)", () => {
    render(<CancelConfirmationDialog target={{ kind: "file", id: 1, name: "Clip_001.MOV" }} onKeep={noop} onConfirm={async () => {}} />);
    expect(screen.getByText("Cancel download?")).toBeInTheDocument();
    expect(screen.getByText("The partially downloaded local file will be deleted.")).toBeInTheDocument();
    expect(screen.getByText("The original cloud file will not be affected.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Keep downloading" })).toHaveFocus();
    expect(screen.getByRole("button", { name: "Cancel download" })).toHaveClass("destructive");
  });

  it("uses the task wording", () => {
    const onConfirm = vi.fn(async () => {});
    render(<CancelConfirmationDialog target={{ kind: "task", id: 1, name: "G1 · Video project" }} onKeep={noop} onConfirm={onConfirm} />);
    expect(screen.getByText("Cancel task?")).toBeInTheDocument();
    expect(screen.getByText(/Completed files and original cloud files will not be affected/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel task" }));
    expect(onConfirm).toHaveBeenCalled();
  });
});

describe("DownloadTaskCard", () => {
  it("shows identifier, provider, bytes, file counts and the percentage", () => {
    const { container } = render(<DownloadTaskCard task={task()} onMove={noop} {...cardProps} />);
    expect(screen.getByText("G1")).toBeInTheDocument();
    expect(screen.getByText("Video project")).toBeInTheDocument();
    expect(container.textContent).toContain("Google Drive · 24 files");
    expect(container.textContent).toContain("32 GB / 50 GB");
    expect(container.textContent).toContain("15 of 24 files completed · 3 active");
    expect(container.querySelector(".progress-heading")!.textContent).toBe("64%");
  });

  it("renders hover actions in a reserved, hover-revealed container with only relevant actions", () => {
    const { container, rerender } = render(<DownloadTaskCard task={task()} onMove={noop} {...cardProps} />);
    const actions = container.querySelector(".hover-actions")!;
    expect(actions).toBeInTheDocument();
    expect(screen.getByLabelText("Pause G1")).toBeInTheDocument();
    expect(screen.queryByLabelText("Resume G1")).toBeNull();
    expect(screen.getByLabelText("Cancel G1")).toHaveClass("danger");
    rerender(<DownloadTaskCard task={task({ status: "paused_manual" })} onMove={noop} {...cardProps} />);
    expect(screen.getByLabelText("Resume G1")).toBeInTheDocument();
    expect(screen.queryByLabelText("Pause G1")).toBeNull();
    rerender(<DownloadTaskCard task={task({ status: "completed" })} onMove={noop} {...cardProps} />);
    expect(screen.queryByLabelText("Cancel G1")).toBeNull();
    expect(screen.getByLabelText(/Remove G1/)).toBeInTheDocument();
  });

  it("supports keyboard reordering from the drag handle", () => {
    const onMove = vi.fn();
    render(<DownloadTaskCard task={task()} onMove={onMove} {...cardProps} />);
    const handle = screen.getByLabelText(/Reorder G1/);
    fireEvent.keyDown(handle, { key: "ArrowUp" });
    fireEvent.keyDown(handle, { key: "ArrowDown" });
    expect(onMove).toHaveBeenNthCalledWith(1, 7, -1);
    expect(onMove).toHaveBeenNthCalledWith(2, 7, 1);
  });

  it("renames without changing the identifier", () => {
    render(<DownloadTaskCard task={task()} onMove={noop} {...cardProps} />);
    fireEvent.click(screen.getByLabelText("Rename G1"));
    const input = screen.getByLabelText("Task name");
    fireEvent.change(input, { target: { value: "Final cut" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(invoke).toHaveBeenCalledWith("rename_task", { taskId: 7, name: "Final cut" });
    expect(screen.getByText("G1")).toBeInTheDocument();
  });
});
