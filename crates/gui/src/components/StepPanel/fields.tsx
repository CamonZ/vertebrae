import { useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { OWNS_ESCAPE_ATTRIBUTE } from "../../hooks/useGlassPanel";
import { Button } from "../atoms/Button";
import { Chip } from "../atoms/Chip";
import { Input, Textarea } from "../atoms/Input";
import { Select, type SelectOption } from "../atoms/Select";
import { PanelCode, type PanelCodeProps } from "../shared/PanelCode";
import { ErrorText } from "./ErrorText";
import { addTokens } from "./tokens";

interface ControlProps {
  id: string;
  invalid: boolean;
  describedBy: string | undefined;
}

interface FieldProps {
  label: string;
  help?: ReactNode;
  error?: string | undefined;
  errorRole?: "alert" | undefined;
  action?: ReactNode;
  children: (control: ControlProps) => ReactNode;
}

export function Field({ label, help, error, errorRole, action, children }: FieldProps) {
  const id = useId();
  const helpId = help ? `${id}-help` : undefined;
  const errorId = error ? `${id}-error` : undefined;
  const describedBy = [errorId, helpId].filter(Boolean).join(" ") || undefined;

  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={id} className="text-secondary text-[var(--color-fg-mute)]">{label}</label>
        {action}
      </div>
      {children({ id, invalid: Boolean(error), describedBy })}
      {error && <ErrorText id={errorId} {...(errorRole !== undefined && { role: errorRole })}>{error}</ErrorText>}
      {help && <p id={helpId} className="text-meta text-[var(--color-fg-faint)]">{help}</p>}
    </div>
  );
}

interface TextFieldProps {
  label: string;
  value: string;
  onChange: (value: string) => void;
  help?: ReactNode;
  error?: string | undefined;
  errorRole?: "alert" | undefined;
  placeholder?: string;
  multiline?: boolean;
  mono?: boolean;
  inputMode?: "decimal";
  autoFocus?: boolean;
  readOnly?: boolean;
}

export function TextField({ label, value, onChange, help, error, errorRole, placeholder, multiline, mono = false, inputMode, autoFocus, readOnly }: TextFieldProps) {
  return (
    <Field label={label} help={help} error={error} errorRole={errorRole}>
      {({ id, invalid, describedBy }) => {
        const shared = { id, invalid, mono, placeholder, value, autoFocus, readOnly, "aria-describedby": describedBy };

        return multiline
          ? <Textarea {...shared} rows={3} onChange={(event) => { onChange(event.target.value); }} />
          : <Input {...shared} inputMode={inputMode} onChange={(event) => { onChange(event.target.value); }} />;
      }}
    </Field>
  );
}

interface ChoiceFieldProps {
  label: string;
  value: string;
  options: readonly SelectOption[];
  onChange: (value: string) => void;
  help?: ReactNode;
  error?: string | undefined;
  testId?: string;
}

export function ChoiceField({ label, value, options, onChange, help, error, testId }: ChoiceFieldProps) {
  return (
    <Field label={label} help={help} error={error}>
      {({ id, invalid, describedBy }) => (
        <Select
          id={id}
          aria-label={label}
          {...(describedBy !== undefined && { "aria-describedby": describedBy })}
          invalid={invalid}
          value={value}
          options={options}
          onChange={(event) => { onChange(event.target.value); }}
          {...(testId !== undefined && { "data-testid": testId })}
        />
      )}
    </Field>
  );
}

interface CodeFieldProps {
  label: string;
  language: PanelCodeProps["language"];
  value: string;
  onChange: (value: string) => void;
  help?: ReactNode;
  error?: string | undefined;
  lines?: number;
}

export function CodeField({ label, language, value, onChange, help, error, lines = 6 }: CodeFieldProps) {
  const [expanded, setExpanded] = useState(false);
  const expand = useRef<HTMLButtonElement>(null);

  const editor = (document: boolean) => (
    <PanelCode label={label} language={language} source={value} onChange={onChange} error={error ?? null} document={document} minLines={lines} autoFocus={document} />
  );

  const collapse = () => {
    setExpanded(false);
    requestAnimationFrame(() => { expand.current?.focus(); });
  };

  const action = (
    <Button ref={expand} type="button" size="sm" variant="ghost" aria-label={`Expand ${label}`} onClick={() => { setExpanded(true); }}>
      Expand
    </Button>
  );

  return (
    <Field label={label} help={help} error={error} action={action}>
      {() => (
        <>
          {!expanded && editor(false)}
          {expanded && <ExpandedCode label={label} error={error} onClose={collapse}>{editor(true)}</ExpandedCode>}
        </>
      )}
    </Field>
  );
}

interface ExpandedCodeProps {
  label: string;
  error: string | undefined;
  onClose: () => void;
  children: ReactNode;
}

function ExpandedCode({ label, error, onClose, children }: ExpandedCodeProps) {
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Escape") return;

    event.preventDefault();
    event.stopPropagation();
    onClose();
  };

  return (
    <div
      {...{ [OWNS_ESCAPE_ATTRIBUTE]: "" }}
      role="group"
      aria-label={`${label} editor`}
      data-testid="expanded-code"
      className="absolute inset-0 z-10 flex flex-col gap-2 bg-[var(--bg-1)] px-[var(--s-5)] py-3"
      onKeyDown={onKeyDown}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="text-secondary font-medium text-[var(--color-fg-soft)]">{label}</span>
        <span className="flex items-center gap-2">
          <span className="text-meta text-[var(--color-fg-faint)]">Esc to return</span>
          <Button type="button" size="sm" variant="secondary" onClick={onClose}>Done</Button>
        </span>
      </div>
      <div className="min-h-0 flex-1">{children}</div>
      {error && <ErrorText>{error}</ErrorText>}
    </div>
  );
}

interface TokenListProps extends Partial<ControlProps> {
  label: string;
  value: readonly string[];
  onChange: (value: string[]) => void;
  placeholder: string;
}

export function TokenList({ id, invalid = false, describedBy, label, value, onChange, placeholder }: TokenListProps) {
  const [text, setText] = useState("");

  const commit = () => {
    if (text.trim() !== "") onChange(addTokens(value, text));
    setText("");
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" || event.key === ",") {
      event.preventDefault();
      commit();
    } else if (event.key === "Backspace" && text === "" && value.length > 0) {
      onChange(value.slice(0, -1));
    }
  };

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      {value.length > 0 && (
        <ul className="flex flex-wrap gap-1" aria-label={label}>
          {value.map((token) => (
            <li key={token}>
              <Chip variant="input" dismissLabel={`Remove ${token}`} onDismiss={() => { onChange(value.filter((other) => other !== token)); }}>
                {token}
              </Chip>
            </li>
          ))}
        </ul>
      )}
      <Input
        {...(id === undefined ? { "aria-label": label } : { id })}
        invalid={invalid}
        aria-describedby={describedBy}
        value={text}
        placeholder={placeholder}
        onChange={(event) => { setText(event.target.value); }}
        onKeyDown={onKeyDown}
        onBlur={commit}
      />
    </div>
  );
}

interface TokenListFieldProps extends Omit<TokenListProps, keyof ControlProps> {
  help?: ReactNode;
  error?: string | undefined;
}

export function TokenListField({ help, error, ...list }: TokenListFieldProps) {
  return (
    <Field label={list.label} help={help} error={error}>
      {(control) => <TokenList {...control} {...list} />}
    </Field>
  );
}
