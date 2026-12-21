export function PickerKeyHints({ action }: { action: string }) {
  return (
    <>
      <span aria-hidden="true">
        <kbd className="cmdk-kbd">↑</kbd>
        <kbd className="cmdk-kbd">↓</kbd> navigate
      </span>
      <span aria-hidden="true">
        <kbd className="cmdk-kbd">↵</kbd> {action}
      </span>
      <span aria-hidden="true">
        <kbd className="cmdk-kbd">esc</kbd> close
      </span>
    </>
  );
}
