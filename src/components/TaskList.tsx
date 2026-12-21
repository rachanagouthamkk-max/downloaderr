// The download queue. Task order is download priority: drag a task by its
// handle (or use ↑/↓ on the focused handle) to reprioritise it.

import { useCallback, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

import { api, errorMessage } from "../lib/api";
import type { FileView, TaskView } from "../lib/types";
import { moveTask, targetIndexInFull } from "../state/reducers";
import { pushToast, store } from "../state/store";
import { DownloadTaskCard } from "./DownloadTaskCard";

interface Rect {
  id: number;
  top: number;
  bottom: number;
  mid: number;
}

interface Drag {
  id: number;
  startY: number;
  y: number;
  startScroll: number;
  slot: number;
  rects: Rect[];
  listTop: number;
  moved: boolean;
}

interface Props {
  tasks: TaskView[];
  fullOrder: number[];
  onCancelTask: (t: TaskView) => void;
  onCancelFile: (f: FileView) => void;
}

function commitMove(fullOrder: number[], id: number, to: number) {
  const from = fullOrder.indexOf(id);
  if (from === -1 || to === from) return;
  store.set((s) => ({ tasks: moveTask(s.tasks, id, to) }));
  api.moveTask(id, to).catch(async (e) => {
    pushToast({ kind: "error", level: "error", title: "Couldn't reorder", message: errorMessage(e) });
    const snap = await api.snapshot().catch(() => null);
    if (snap) store.set({ tasks: snap.tasks });
  });
}

export function TaskList({ tasks, fullOrder, onCancelTask, onCancelFile }: Props) {
  const listRef = useRef<HTMLDivElement>(null);
  const cardEls = useRef(new Map<number, HTMLDivElement>());
  const dragRef = useRef<Drag | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const tasksRef = useRef(tasks);
  const orderRef = useRef(fullOrder);
  tasksRef.current = tasks;
  orderRef.current = fullOrder;

  const scroller = () => listRef.current?.closest(".downloads-scroll") as HTMLElement | null;

  const onDragStart = useCallback((id: number, e: ReactPointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 || !listRef.current) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    const rects: Rect[] = [];
    for (const t of tasksRef.current) {
      const el = cardEls.current.get(t.id);
      if (!el) continue;
      const r = el.getBoundingClientRect();
      rects.push({ id: t.id, top: r.top, bottom: r.bottom, mid: (r.top + r.bottom) / 2 });
    }
    const index = tasksRef.current.findIndex((t) => t.id === id);
    const d: Drag = {
      id,
      startY: e.clientY,
      y: e.clientY,
      startScroll: scroller()?.scrollTop ?? 0,
      slot: Math.max(0, index),
      rects,
      listTop: listRef.current.getBoundingClientRect().top,
      moved: false,
    };
    dragRef.current = d;
    setDrag(d);
  }, []);

  const onDragMove = useCallback((e: ReactPointerEvent<HTMLButtonElement>) => {
    const d = dragRef.current;
    if (!d) return;
    const sc = scroller();
    if (sc) {
      const r = sc.getBoundingClientRect();
      if (e.clientY < r.top + 48) sc.scrollTop -= 14;
      else if (e.clientY > r.bottom - 48) sc.scrollTop += 14;
    }
    const scrollDelta = (sc?.scrollTop ?? 0) - d.startScroll;
    const self = d.rects.find((r) => r.id === d.id);
    const others = d.rects.filter((r) => r.id !== d.id);
    const center = (self?.mid ?? d.startY) + (e.clientY - d.startY) + scrollDelta;
    const slot = others.filter((r) => r.mid < center).length;
    const next: Drag = { ...d, y: e.clientY, slot, moved: d.moved || Math.abs(e.clientY - d.startY) > 3 };
    dragRef.current = next;
    setDrag(next);
  }, []);

  const onDragEnd = useCallback(() => {
    const d = dragRef.current;
    dragRef.current = null;
    setDrag(null);
    if (!d || !d.moved) return;
    const visibleOthers = tasksRef.current.filter((t) => t.id !== d.id).map((t) => t.id);
    const to = targetIndexInFull(orderRef.current, d.id, visibleOthers, d.slot);
    commitMove(orderRef.current, d.id, to);
  }, []);

  const onMove = useCallback((id: number, delta: -1 | 1) => {
    const visible = tasksRef.current;
    const i = visible.findIndex((t) => t.id === id);
    const visibleOthers = visible.filter((t) => t.id !== id).map((t) => t.id);
    const slot = i + delta;
    if (i === -1 || slot < 0 || slot > visibleOthers.length) return;
    commitMove(orderRef.current, id, targetIndexInFull(orderRef.current, id, visibleOthers, slot));
  }, []);

  // Insertion indicator between cards while dragging.
  let indicatorTop: number | null = null;
  let offset = 0;
  if (drag && drag.moved) {
    const sc = scroller();
    const scrollDelta = (sc?.scrollTop ?? 0) - drag.startScroll;
    offset = drag.y - drag.startY + scrollDelta;
    const others = drag.rects.filter((r) => r.id !== drag.id);
    const index = drag.rects.findIndex((r) => r.id === drag.id);
    if (drag.slot !== index) {
      // Centre of the 12px gap before the target card (or after the last).
      indicatorTop =
        drag.slot < others.length
          ? others[drag.slot].top - drag.listTop - 7
          : (others[others.length - 1]?.bottom ?? drag.listTop) - drag.listTop + 5;
    }
  }

  return (
    <div className="task-list" ref={listRef}>
      {tasks.map((t) => (
        <div
          key={t.id}
          ref={(el) => {
            if (el) cardEls.current.set(t.id, el);
            else cardEls.current.delete(t.id);
          }}
        >
          <DownloadTaskCard
            task={t}
            dragging={drag?.id === t.id && drag.moved}
            dragOffset={drag?.id === t.id ? offset : 0}
            onDragStart={onDragStart}
            onDragMove={onDragMove}
            onDragEnd={onDragEnd}
            onMove={onMove}
            onCancelTask={onCancelTask}
            onCancelFile={onCancelFile}
          />
        </div>
      ))}
      {indicatorTop !== null && <div className="drop-indicator" style={{ top: indicatorTop }} aria-hidden="true" />}
    </div>
  );
}
