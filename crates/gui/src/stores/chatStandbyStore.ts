import { create } from "zustand";

/** The backend session id a standby was asked for under, and for what. */
export interface StandbyReservation {
  backendSessionId: string;
  /** The launch it was asked for; another launch gets another id. */
  launch: string;
}

/**
 * What each chat's standby was asked for, by chat session id. The backend owns the standby itself (whether one runs, for
 * which launch, and when it is given up); this only lets the first send
 * create the chat's session under the same id. Not persisted; cleared with
 * the project-scoped stores, since a project switch closes every backend
 * session.
 */
interface ChatStandbyState {
  reserved: Record<string, StandbyReservation>;
  reserve: (chatSessionId: string, reservation: StandbyReservation) => void;
  /** Hands the chat's reserved id over, once. */
  take: (chatSessionId: string) => string | undefined;
  reset: () => void;
}

export const useChatStandbyStore = create<ChatStandbyState>((set, get) => ({
  reserved: {},
  reserve: (chatSessionId, reservation) =>
    set((state) => ({
      reserved: { ...state.reserved, [chatSessionId]: reservation },
    })),
  take: (chatSessionId) => {
    const { [chatSessionId]: taken, ...reserved } = get().reserved;
    if (taken !== undefined) set({ reserved });
    return taken?.backendSessionId;
  },
  reset: () => set({ reserved: {} }),
}));
