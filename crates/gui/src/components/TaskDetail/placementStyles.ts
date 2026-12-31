export const NOTE = "text-secondary text-[var(--color-fg-mute)]";
export const WARNING = "text-secondary text-[var(--color-warn)]";
export const ERROR = "text-secondary text-[var(--color-err)]";
export const SUCCESS = "text-secondary text-[var(--color-ok)]";

export const countTasks = (count: number) => (count === 1 ? "1 task" : `${String(count)} tasks`);
