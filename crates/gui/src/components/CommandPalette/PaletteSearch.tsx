import type { ComponentPropsWithRef } from "react";

type PaletteSearchProps = Omit<
  ComponentPropsWithRef<"input">,
  "className" | "onChange"
> & {
  command?: string | undefined;
  value: string;
  onQueryChange: (query: string) => void;
};

export function PaletteSearch({
  command,
  value,
  onQueryChange,
  ...inputProps
}: PaletteSearchProps) {
  return (
    <div className="cmdk-search">
      <svg
        aria-hidden="true"
        className="h-4 w-4"
        fill="none"
        stroke="currentColor"
        strokeWidth={1.8}
        viewBox="0 0 24 24"
      >
        <circle cx="11" cy="11" r="6.5" />
        <path d="m16 16 4 4" />
      </svg>
      {command && <span className="cmdk-command">{command}</span>}
      <input
        {...inputProps}
        className="cmdk-input"
        value={value}
        onChange={(event) => {
          onQueryChange(event.target.value);
        }}
        role="combobox"
        aria-expanded="true"
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
      />
      <kbd className="cmdk-kbd">esc</kbd>
    </div>
  );
}
