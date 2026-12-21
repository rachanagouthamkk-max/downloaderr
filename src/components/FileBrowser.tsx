// File browser shown after a link is analysed: browse folders (lazy-loaded,
// paginated), search, sort, pick individual clips or whole folders
// (recursive), check storage and add the selection as one download task.

import { useCallback, useEffect, useMemo, useState } from "react";

import { api, errorMessage } from "../lib/api";
import { extension, typeLabel } from "../lib/fileKind";
import { formatBytes, plural } from "../lib/format";
import type { ConflictPolicy, ConflictView, LinkAnalysis, RemoteItem, TaskView } from "../lib/types";
import { PROVIDER_NAME, ProviderBadge } from "./DownloadTaskCard";
import { Thumb } from "./DownloadFileRow";
import { CheckIcon, ChevronRightIcon, CloseIcon, FolderIcon, MinusIcon, SearchIcon } from "./Icons";
import { StorageSummary, chooseFolder } from "./StorageSelector";

type SortKey = "name" | "size" | "type";
type Check = "none" | "mixed" | "checked";

interface FolderState {
  ids: string[];
  next: string | null;
  loading: boolean;
  loaded: boolean;
  error?: string;
}

type Row =
  | { kind: "item"; item: RemoteItem; depth: number }
  | { kind: "loading"; key: string; depth: number }
  | { kind: "more"; folderId: string; depth: number }
  | { kind: "error"; key: string; message: string; depth: number };

const natural = (a: string, b: string) => a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });

interface Props {
  analysis: LinkAnalysis;
  destination: string | null;
  onDestinationChange: (path: string) => void;
  onClose: () => void;
  onAdded: (task: TaskView) => void;
}

export function FileBrowser({ analysis, destination, onDestinationChange, onClose, onAdded }: Props) {
  const { sessionId, root } = analysis;

  const [items, setItems] = useState<Map<string, RemoteItem>>(() => {
    const m = new Map<string, RemoteItem>([[root.id, root]]);
    analysis.page?.items.forEach((i) => m.set(i.id, i));
    return m;
  });
  const [folders, setFolders] = useState<Map<string, FolderState>>(() => {
    const m = new Map<string, FolderState>();
    if (root.isFolder && analysis.page) {
      m.set(root.id, {
        ids: analysis.page.items.map((i) => i.id),
        next: analysis.page.nextPageToken,
        loading: false,
        loaded: true,
      });
    }
    return m;
  });
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [selected, setSelected] = useState<Set<string>>(() =>
    !root.isFolder && root.downloadable ? new Set([root.id]) : new Set(),
  );
  const [scanned, setScanned] = useState<Map<string, string[]>>(new Map());
  const [scanning, setScanning] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("name");
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [conflicts, setConflicts] = useState<ConflictView[] | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !conflicts) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [conflicts, onClose]);

  const cmp = useCallback(
    (a: RemoteItem, b: RemoteItem) => {
      if (a.isFolder !== b.isFolder) return a.isFolder ? -1 : 1;
      if (sort === "size") return (b.size ?? -1) - (a.size ?? -1) || natural(a.name, b.name);
      if (sort === "type") return natural(extension(a.name), extension(b.name)) || natural(a.name, b.name);
      return natural(a.name, b.name);
    },
    [sort],
  );

  const loadFolder = useCallback(
    async (id: string, token: string | null = null) => {
      setFolders((m) => {
        const prev = m.get(id) ?? { ids: [], next: null, loading: false, loaded: false };
        return new Map(m).set(id, { ...prev, loading: true, error: undefined });
      });
      try {
        const page = await api.listFolder(sessionId, id, token);
        setItems((m) => {
          const next = new Map(m);
          page.items.forEach((i) => next.set(i.id, i));
          return next;
        });
        setFolders((m) => {
          const prev = m.get(id);
          const ids = token && prev ? [...prev.ids, ...page.items.map((i) => i.id)] : page.items.map((i) => i.id);
          return new Map(m).set(id, {
            ids: Array.from(new Set(ids)),
            next: page.nextPageToken,
            loading: false,
            loaded: true,
          });
        });
      } catch (e) {
        setFolders((m) =>
          new Map(m).set(id, {
            ids: m.get(id)?.ids ?? [],
            next: null,
            loading: false,
            loaded: true,
            error: errorMessage(e),
          }),
        );
      }
    },
    [sessionId],
  );

  const toggleExpand = (id: string) => {
    setExpanded((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
    if (!expanded.has(id) && !folders.get(id)?.loaded && !folders.get(id)?.loading) void loadFolder(id);
  };

  /** Downloadable files under a folder that are known so far. */
  const knownDescendants = useCallback(
    (folderId: string): string[] => {
      const full = scanned.get(folderId);
      if (full) return full;
      const out: string[] = [];
      const walk = (fid: string) => {
        for (const id of folders.get(fid)?.ids ?? []) {
          const it = items.get(id);
          if (!it) continue;
          if (it.isFolder) walk(it.id);
          else if (it.downloadable) out.push(it.id);
        }
      };
      walk(folderId);
      return out;
    },
    [folders, items, scanned],
  );

  const folderCheck = (folderId: string): Check => {
    const files = knownDescendants(folderId);
    if (files.length === 0) return "none";
    const n = files.filter((id) => selected.has(id)).length;
    if (n === 0) return "none";
    return n === files.length && scanned.has(folderId) ? "checked" : "mixed";
  };

  /** Loads every item below a folder so it can be selected recursively. */
  const scan = async (folderId: string): Promise<string[] | null> => {
    const done = scanned.get(folderId);
    if (done) return done;
    setScanning((s) => new Set(s).add(folderId));
    try {
      const all = await api.scanFolder(sessionId, folderId);
      const byParent = new Map<string, RemoteItem[]>();
      for (const it of all) {
        const p = it.parentId ?? folderId;
        byParent.set(p, [...(byParent.get(p) ?? []), it]);
      }
      const descendants = new Map<string, string[]>();
      const collect = (fid: string): string[] => {
        const cached = descendants.get(fid);
        if (cached) return cached;
        const out: string[] = [];
        for (const c of byParent.get(fid) ?? []) {
          if (c.isFolder) out.push(...collect(c.id));
          else if (c.downloadable) out.push(c.id);
        }
        descendants.set(fid, out);
        return out;
      };
      collect(folderId);
      for (const it of all) if (it.isFolder) collect(it.id);

      setItems((m) => {
        const next = new Map(m);
        all.forEach((i) => next.set(i.id, i));
        return next;
      });
      setFolders((m) => {
        const next = new Map(m);
        const fids = [folderId, ...all.filter((i) => i.isFolder).map((i) => i.id)];
        for (const fid of fids) {
          next.set(fid, {
            ids: (byParent.get(fid) ?? []).map((i) => i.id),
            next: null,
            loading: false,
            loaded: true,
          });
        }
        return next;
      });
      setScanned((m) => {
        const next = new Map(m);
        descendants.forEach((v, k) => next.set(k, v));
        return next;
      });
      return descendants.get(folderId) ?? [];
    } catch (e) {
      setError(errorMessage(e));
      return null;
    } finally {
      setScanning((s) => {
        const next = new Set(s);
        next.delete(folderId);
        return next;
      });
    }
  };

  const toggleFolder = async (folderId: string) => {
    if (folderCheck(folderId) === "checked") {
      const files = knownDescendants(folderId);
      setSelected((s) => {
        const next = new Set(s);
        files.forEach((id) => next.delete(id));
        return next;
      });
      return;
    }
    const files = await scan(folderId);
    if (!files) return;
    setSelected((s) => {
      const next = new Set(s);
      files.forEach((id) => next.add(id));
      return next;
    });
  };

  const toggleFile = (id: string) =>
    setSelected((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const selectAll = () => {
    if (root.isFolder) void toggleFolderSelectOnly(root.id);
    else if (root.downloadable) setSelected(new Set([root.id]));
  };

  const toggleFolderSelectOnly = async (folderId: string) => {
    const files = await scan(folderId);
    if (files) setSelected(new Set(files));
  };

  // ---- rows ------------------------------------------------------------

  const q = query.trim().toLowerCase();
  const rows: Row[] = useMemo(() => {
    if (q) {
      return Array.from(items.values())
        .filter((i) => i.id !== root.id && i.name.toLowerCase().includes(q))
        .sort(cmp)
        .map((item) => ({ kind: "item" as const, item, depth: 0 }));
    }
    const out: Row[] = [];
    const walk = (folderId: string, depth: number) => {
      const f = folders.get(folderId);
      if (!f) return;
      const children = f.ids
        .map((id) => items.get(id))
        .filter((i): i is RemoteItem => !!i)
        .sort(cmp);
      for (const c of children) {
        out.push({ kind: "item", item: c, depth });
        if (c.isFolder && expanded.has(c.id)) {
          const cf = folders.get(c.id);
          if (!cf || (cf.loading && cf.ids.length === 0)) {
            out.push({ kind: "loading", key: `l-${c.id}`, depth: depth + 1 });
          } else {
            walk(c.id, depth + 1);
          }
        }
      }
      if (f.loading && f.ids.length > 0) out.push({ kind: "loading", key: `l-${folderId}-more`, depth });
      if (f.error) out.push({ kind: "error", key: `e-${folderId}`, message: f.error, depth });
      if (f.next && !f.loading) out.push({ kind: "more", folderId, depth });
    };
    if (root.isFolder) walk(root.id, 0);
    else out.push({ kind: "item", item: root, depth: 0 });
    return out;
  }, [q, items, folders, expanded, cmp, root]);

  const selectedItems = Array.from(selected)
    .map((id) => items.get(id))
    .filter((i): i is RemoteItem => !!i);
  const selectedBytes = selectedItems.reduce((sum, i) => sum + (i.size ?? 0), 0);
  const unknownSizes = selectedItems.filter((i) => i.size === null).length;

  const add = async (policy?: ConflictPolicy) => {
    let dest = destination;
    if (!dest) {
      dest = await chooseFolder(null);
      if (!dest) return;
      onDestinationChange(dest);
    }
    const ids = selectedItems
      .slice()
      .sort((a, b) => natural(a.path.join("/"), b.path.join("/")) || natural(a.name, b.name))
      .map((i) => i.id);
    setAdding(true);
    setError(null);
    try {
      if (!policy) {
        const found = await api.checkConflicts(sessionId, ids, dest);
        if (found.length > 0) {
          setConflicts(found);
          return;
        }
      }
      const task = await api.addTask({
        sessionId,
        fileIds: ids,
        destination: dest,
        conflictPolicy: policy ?? "rename",
        name: null,
      });
      onAdded(task);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setAdding(false);
    }
  };

  const rootCheck: Check = root.isFolder
    ? folderCheck(root.id)
    : selected.has(root.id)
      ? "checked"
      : "none";

  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="sheet" role="dialog" aria-modal="true" aria-labelledby="browser-title">
        <div className="sheet-head">
          <ProviderBadge provider={analysis.provider} />
          <div className="sheet-title">
            <h2 id="browser-title">{root.name}</h2>
            <p>
              {PROVIDER_NAME[analysis.provider]}
              {root.isFolder ? " · Shared folder" : " · Shared file"}
              {analysis.accountEmail ? ` · Signed in as ${analysis.accountEmail}` : " · Public link"}
            </p>
          </div>
          <button type="button" className="icon-button" aria-label="Close" onClick={onClose}>
            <CloseIcon />
          </button>
        </div>

        <div className="toolbar">
          <label className="search-field">
            <SearchIcon size={16} />
            <input
              placeholder="Search files"
              value={query}
              aria-label="Search files"
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          <select className="select" value={sort} aria-label="Sort by" onChange={(e) => setSort(e.target.value as SortKey)}>
            <option value="name">Sort by name</option>
            <option value="size">Sort by size</option>
            <option value="type">Sort by type</option>
          </select>
          <button type="button" className="pill-button" onClick={selectAll} disabled={rootCheck === "checked"}>
            {scanning.has(root.id) && <span className="spinner small" />}
            Select all
          </button>
          <button type="button" className="pill-button" onClick={() => setSelected(new Set())} disabled={selected.size === 0}>
            Deselect all
          </button>
        </div>

        <div className="browser-list" role="grid" aria-label="Files">
          {rows.length === 0 ? (
            <div className="browser-empty">{q ? "No files match your search." : "This folder is empty."}</div>
          ) : (
            rows.map((row) => {
              if (row.kind === "loading") {
                return (
                  <div key={row.key} className="browser-row" style={{ paddingLeft: 10 + row.depth * 22 }}>
                    <span />
                    <span />
                    <span className="spinner small" />
                    <span className="browser-name location">Loading…</span>
                  </div>
                );
              }
              if (row.kind === "error") {
                return (
                  <div key={row.key} className="link-error" style={{ marginLeft: 60 + row.depth * 22 }}>
                    {row.message}
                  </div>
                );
              }
              if (row.kind === "more") {
                return (
                  <button
                    key={`more-${row.folderId}`}
                    type="button"
                    className="pill-button browser-more"
                    style={{ marginLeft: 60 + row.depth * 22 }}
                    onClick={() => void loadFolder(row.folderId, folders.get(row.folderId)?.next ?? null)}
                  >
                    Load more
                  </button>
                );
              }
              const it = row.item;
              const check: Check = it.isFolder ? folderCheck(it.id) : selected.has(it.id) ? "checked" : "none";
              const isScanning = scanning.has(it.id);
              const sizeText = it.isFolder
                ? scanned.has(it.id)
                  ? formatBytes(
                      (scanned.get(it.id) ?? []).reduce((s, id) => s + (items.get(id)?.size ?? 0), 0),
                    )
                  : it.childCount !== null
                    ? plural(it.childCount, "item")
                    : ""
                : formatBytes(it.size);
              const location = it.path.length > 0 ? it.path.join(" / ") : "";
              return (
                <div
                  key={it.id}
                  className={!it.isFolder && !it.downloadable ? "browser-row disabled" : "browser-row"}
                  style={{ paddingLeft: 10 + row.depth * 22 }}
                  role="row"
                  aria-selected={check === "checked"}
                  onDoubleClick={() => it.isFolder && toggleExpand(it.id)}
                >
                  <button
                    type="button"
                    className={`checkbox ${check === "checked" ? "checked" : check === "mixed" ? "mixed" : ""}`}
                    role="checkbox"
                    aria-checked={check === "checked" ? true : check === "mixed" ? "mixed" : false}
                    aria-label={`Select ${it.name}`}
                    disabled={(!it.isFolder && !it.downloadable) || isScanning}
                    onClick={() => (it.isFolder ? void toggleFolder(it.id) : toggleFile(it.id))}
                  >
                    {isScanning ? (
                      <span className="spinner small" style={{ color: "var(--text-secondary)" }} />
                    ) : check === "checked" ? (
                      <CheckIcon size={14} strokeWidth={2.6} />
                    ) : check === "mixed" ? (
                      <MinusIcon size={14} strokeWidth={2.6} />
                    ) : null}
                  </button>
                  {it.isFolder && !q ? (
                    <button
                      type="button"
                      className={expanded.has(it.id) ? "expander open" : "expander"}
                      aria-label={expanded.has(it.id) ? `Collapse ${it.name}` : `Expand ${it.name}`}
                      aria-expanded={expanded.has(it.id)}
                      onClick={() => toggleExpand(it.id)}
                    >
                      <ChevronRightIcon size={14} />
                    </button>
                  ) : (
                    <span />
                  )}
                  {it.isFolder ? (
                    <div className="file-icon">
                      <FolderIcon size={18} />
                    </div>
                  ) : (
                    <Thumb name={it.name} mime={it.mimeType} src={it.thumbnail} />
                  )}
                  <div className="browser-name">
                    <div className="name" title={it.name}>
                      {it.name}
                    </div>
                    {(location || it.note) && (
                      <div className="location">
                        {location}
                        {location && it.note ? " · " : ""}
                        {it.note}
                      </div>
                    )}
                  </div>
                  <div className="browser-col col-type">{typeLabel(it.name, it.mimeType, it.isFolder)}</div>
                  <div className="browser-col">{sizeText}</div>
                </div>
              );
            })
          )}
        </div>

        <div className="sheet-foot">
          <div>
            <div className="selection-summary">
              <strong>{plural(selectedItems.length, "file")}</strong> selected ·{" "}
              <strong>{formatBytes(selectedBytes)}</strong>
              {unknownSizes > 0 && ` + ${unknownSizes} of unknown size`}
            </div>
            <StorageSummary
              destination={destination}
              selectedBytes={selectedBytes}
              unknownSizes={unknownSizes}
              onChange={onDestinationChange}
            />
            {error && (
              <div className="storage-verdict bad" role="alert">
                {error}
              </div>
            )}
          </div>
          <button
            type="button"
            className="pill-button large primary"
            disabled={selectedItems.length === 0 || adding}
            onClick={() => void add()}
          >
            {adding && <span className="spinner small" />}
            Add to Downloads
          </button>
        </div>
      </div>

      {conflicts && (
        <ConflictDialog
          conflicts={conflicts}
          onBack={() => setConflicts(null)}
          onChoose={(p) => {
            setConflicts(null);
            void add(p);
          }}
        />
      )}
    </div>
  );
}

function ConflictDialog({
  conflicts,
  onBack,
  onChoose,
}: {
  conflicts: ConflictView[];
  onBack: () => void;
  onChoose: (p: ConflictPolicy) => void;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onBack();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onBack]);
  return (
    <div className="overlay" onMouseDown={(e) => e.target === e.currentTarget && onBack()}>
      <div className="dialog" role="alertdialog" aria-modal="true" aria-labelledby="conflict-title">
        <h3 id="conflict-title">
          {conflicts.length === 1 ? "A file with this name already exists" : `${conflicts.length} files already exist`}
        </h3>
        <p>Downloaderr never overwrites files without asking. Choose what to do:</p>
        <ul className="dialog-list">
          {conflicts.slice(0, 6).map((c) => (
            <li key={c.fileId} title={c.localPath}>
              {c.name}
            </li>
          ))}
          {conflicts.length > 6 && <li>and {conflicts.length - 6} more…</li>}
        </ul>
        <div className="dialog-actions">
          <button type="button" className="pill-button" onClick={onBack}>
            Back
          </button>
          <button type="button" className="pill-button" onClick={() => onChoose("skip")}>
            Skip existing
          </button>
          <button type="button" className="pill-button destructive" onClick={() => onChoose("replace")}>
            Replace
          </button>
          <button type="button" className="pill-button primary" onClick={() => onChoose("rename")}>
            Keep both
          </button>
        </div>
      </div>
    </div>
  );
}
