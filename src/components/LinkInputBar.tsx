// Pill-shaped "Paste link" bar from reference image 2. The provider is
// detected after submitting; nothing downloads until files are chosen.

import { forwardRef, useImperativeHandle, useRef, useState, type FormEvent, type KeyboardEvent } from "react";

import { AlertIcon, CloseIcon } from "./Icons";

export interface LinkInputBarHandle {
  focus(): void;
  clear(): void;
}

interface Props {
  busy: boolean;
  error: string | null;
  errorAction?: { label: string; onClick: () => void } | null;
  onSubmit: (link: string) => void;
  onChange?: () => void;
}

export const LinkInputBar = forwardRef<LinkInputBarHandle, Props>(function LinkInputBar(
  { busy, error, errorAction, onSubmit, onChange },
  ref,
) {
  const [value, setValue] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  useImperativeHandle(ref, () => ({
    focus: () => inputRef.current?.focus(),
    clear: () => setValue(""),
  }));

  const submit = (e?: FormEvent) => {
    e?.preventDefault();
    const link = value.trim();
    if (!link || busy) return;
    onSubmit(link);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Escape" && value) {
      e.preventDefault();
      setValue("");
      onChange?.();
    }
  };

  return (
    <div className="link-section">
      <form className="link-bar" onSubmit={submit} role="search">
        <input
          ref={inputRef}
          type="text"
          className="link-input"
          placeholder="Paste link"
          aria-label="Paste link"
          value={value}
          spellCheck={false}
          autoCorrect="off"
          autoCapitalize="off"
          autoComplete="off"
          onChange={(e) => {
            setValue(e.target.value);
            onChange?.();
          }}
          onKeyDown={onKeyDown}
        />
        <button
          type="button"
          className={value ? "link-clear visible" : "link-clear"}
          aria-label="Clear link"
          tabIndex={value ? 0 : -1}
          onClick={() => {
            setValue("");
            onChange?.();
            inputRef.current?.focus();
          }}
        >
          <CloseIcon size={16} />
        </button>
        <button className="link-submit" aria-label="Analyse link" type="submit" disabled={busy}>
          {busy ? (
            <span className="spinner" aria-label="Loading" />
          ) : (
            <svg
              width="25"
              height="25"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.8"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <circle cx="10.5" cy="10.5" r="7.5" />
              <path d="m16 16 5 5" />
            </svg>
          )}
        </button>
      </form>
      {error && (
        <div className="link-error" role="alert">
          <AlertIcon size={16} />
          <span>
            {error}
            {errorAction && (
              <button type="button" className="link-error-action" onClick={errorAction.onClick}>
                {errorAction.label}
              </button>
            )}
          </span>
        </div>
      )}
    </div>
  );
});
