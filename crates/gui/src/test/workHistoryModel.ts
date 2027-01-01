import { required } from "./required";

interface RunTab { run: string; step: string | null; trail: (string | null)[]; offset: number | null }
export interface Place { task: string | null; chat: { tab: RunTab; isExpanded: boolean } | null }
interface Entry { id: number; path: string; closesChat: boolean; openedFrom: number | null; left: Place | null }

export const taskOf = (run: string) => `task-of-${run}`;

/** What the user should see. It knows nothing of router keys, effects or stores. */
export class Desk {
  open: Place = { task: null, chat: null };
  tabs = new Map<string, RunTab>();
  #entries: Entry[] = [{ id: 0, path: "/tasks", closesChat: false, openedFrom: null, left: null }];
  #at = 0;
  #nextId = 1;

  get entry() { return required(this.#entries[this.#at]); }
  get canGoBack() { return this.#at > 0; }
  get canGoForward() { return this.#at < this.#entries.length - 1; }
  get isWorkPage() { return this.entry.path.startsWith("/daemons/locations/"); }

  #arrive(from: Entry) {
    const { path, closesChat } = this.entry;
    if (path === from.path) return;

    const { chat } = this.open;
    this.open = { task: null, chat: closesChat || !chat ? null : { ...chat, isExpanded: false } };
  }

  #push(entry: Omit<Entry, "id" | "left">) {
    const from = this.entry;
    this.#entries = [...this.#entries.slice(0, this.#at + 1), { ...entry, id: this.#nextId++, left: null }];
    this.#at += 1;
    this.#arrive(from);
  }

  /** The rail closes the chat itself. Returning to such a page later does not. */
  visit(path: string) {
    this.open = { ...this.open, chat: null };
    this.#push({ path, closesChat: false, openedFrom: null });
  }

  viewWork(location: string, task: string, offset: number | null) {
    const { task: openTask, chat } = this.open;
    this.entry.left = {
      task: openTask,
      chat: chat && { ...chat, tab: { ...chat.tab, offset: offset ?? chat.tab.offset } },
    };
    this.#push({
      path: `/daemons/locations/${location}/projects/project-1/tasks/${task}`,
      closesChat: true,
      openedFrom: this.entry.id,
    });
  }

  move(by: -1 | 1) {
    const from = this.entry;
    this.#at += by;
    this.#arrive(from);

    const { id, left } = this.entry;
    if (from.openedFrom !== id || !left) return;
    if (left.chat) this.tabs.set(left.chat.tab.run, left.chat.tab);
    this.open = { task: left.task ?? this.open.task, chat: left.chat ?? this.open.chat };
  }

  /** Another view of the work page takes the entry's place. */
  replace() {
    this.entry.id = this.#nextId++;
  }

  showRun(run: string, isExpanded: boolean) {
    const tab = { ...(this.tabs.get(run) ?? { run, step: null, trail: [] }), offset: null };
    this.#show(tab, isExpanded);
  }

  showStep(step: string) {
    const { tab, isExpanded } = required(this.open.chat);
    this.#show({ ...tab, step, trail: [...tab.trail, tab.step], offset: null }, isExpanded);
  }

  #show(tab: RunTab, isExpanded: boolean) {
    this.tabs.set(tab.run, tab);
    this.open = { ...this.open, chat: { tab, isExpanded } };
  }

  closeRuns() {
    this.tabs.clear();
    this.open = { ...this.open, chat: null };
  }
}
