const ACTIONABLE_REFERENCE_SELECTOR = "[data-actionable-reference]";
const MAX_CLICK_MOVEMENT_PX = 6;

interface PendingPress {
  pointerId: number;
  referenceKey: string;
  reference: HTMLElement;
  startX: number;
  startY: number;
  maxMovement: number;
  dragged: boolean;
  recoveryTimer: number | null;
}

const isActionableRef = (el: unknown): el is HTMLElement =>
  el instanceof HTMLElement && el.matches(ACTIONABLE_REFERENCE_SELECTOR);

function referenceFromEvent(event: MouseEvent): HTMLElement | null {
  for (const target of event.composedPath()) {
    if (isActionableRef(target)) return target;
  }
  return document.elementsFromPoint(event.clientX, event.clientY).find(isActionableRef) ?? null;
}

function referenceKey(reference: HTMLElement): string {
  const { actionableReference, fileReferenceId, filePath, fileLine, fileColumn, externalUrl, vtbEntityType, vtbEntityId } =
    reference.dataset;
  if (actionableReference === "file") {
    return fileReferenceId ? `file:${fileReferenceId}` : ["file", filePath ?? "", fileLine ?? "", fileColumn ?? ""].join(":");
  }
  if (actionableReference === "external-url") return `external-url:${externalUrl ?? ""}`;
  return ["entity", vtbEntityType ?? "", vtbEntityId ?? ""].join(":");
}

const movementFromStart = (press: PendingPress, event: MouseEvent): number =>
  Math.hypot(event.clientX - press.startX, event.clientY - press.startY);

const isUnmodifiedPrimary = (event: MouseEvent): boolean =>
  event.button === 0 && !event.metaKey && !event.altKey && !event.ctrlKey && !event.shiftKey;

const canRecoverPress = (press: PendingPress, event: PointerEvent, releasedKey: string): boolean =>
  isUnmodifiedPrimary(event) &&
  !press.dragged &&
  press.maxMovement <= MAX_CLICK_MOVEMENT_PX &&
  releasedKey === press.referenceKey;

export function installActionableReferenceClickRecovery(): () => void {
  let pendingPress: PendingPress | null = null;

  const clearPendingPress = () => {
    if (!pendingPress) return;
    if (pendingPress.recoveryTimer !== null) window.clearTimeout(pendingPress.recoveryTimer);
    pendingPress = null;
  };

  const onPointerDown = (event: PointerEvent) => {
    clearPendingPress();
    if (event.pointerType !== "mouse" || !event.isPrimary || !isUnmodifiedPrimary(event)) return;
    const reference = referenceFromEvent(event);
    if (!reference) return;
    pendingPress = {
      pointerId: event.pointerId,
      referenceKey: referenceKey(reference),
      reference,
      startX: event.clientX,
      startY: event.clientY,
      maxMovement: 0,
      dragged: false,
      recoveryTimer: null,
    };
  };

  const onPointerMove = (event: PointerEvent) => {
    if (!pendingPress || event.pointerId !== pendingPress.pointerId) return;
    pendingPress.maxMovement = Math.max(pendingPress.maxMovement, movementFromStart(pendingPress, event));
  };

  const onDragStart = () => {
    if (pendingPress) pendingPress.dragged = true;
  };

  const onPointerCancel = (event: PointerEvent) => {
    if (pendingPress && event.pointerId === pendingPress.pointerId) clearPendingPress();
  };

  const onPointerUp = (event: PointerEvent) => {
    const press = pendingPress;
    if (!press || event.pointerId !== press.pointerId) return;
    press.maxMovement = Math.max(press.maxMovement, movementFromStart(press, event));
    const released = referenceFromEvent(event);
    if (!canRecoverPress(press, event, released ? referenceKey(released) : "none")) {
      clearPendingPress();
      return;
    }
    const target = released ?? press.reference;
    press.recoveryTimer = window.setTimeout(() => {
      if (pendingPress !== press) return;
      pendingPress = null;
      press.recoveryTimer = null;
      if (target.isConnected) target.click();
    }, 0);
  };

  const onClick = (event: MouseEvent) => {
    if (!pendingPress) return;
    const clicked = referenceFromEvent(event);
    if (clicked && referenceKey(clicked) === pendingPress.referenceKey) clearPendingPress();
  };

  window.addEventListener("pointerdown", onPointerDown, true);
  window.addEventListener("pointermove", onPointerMove, true);
  window.addEventListener("pointerup", onPointerUp, true);
  window.addEventListener("pointercancel", onPointerCancel, true);
  window.addEventListener("dragstart", onDragStart, true);
  window.addEventListener("click", onClick, true);

  return () => {
    clearPendingPress();
    window.removeEventListener("pointerdown", onPointerDown, true);
    window.removeEventListener("pointermove", onPointerMove, true);
    window.removeEventListener("pointerup", onPointerUp, true);
    window.removeEventListener("pointercancel", onPointerCancel, true);
    window.removeEventListener("dragstart", onDragStart, true);
    window.removeEventListener("click", onClick, true);
  };
}
