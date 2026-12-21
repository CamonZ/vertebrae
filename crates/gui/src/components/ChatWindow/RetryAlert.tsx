export function RetryAlert({ message, buttonLabel, disabled, onRetry }: { message: string; buttonLabel: string; disabled: boolean; onRetry: () => void }) {
  return (
    <div role="alert" className="hc-mini-history-error">
      {message}
      <button type="button" disabled={disabled} onClick={onRetry}>{buttonLabel}</button>
    </div>
  );
}
