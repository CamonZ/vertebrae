/** WebKit opens six connections to the daemon; long lists must leave some free. */
const AT_ONCE = 2;

let running = 0;
const waiting: (() => void)[] = [];

/** Run `work` when fewer than two others run, unless `signal` aborts first. */
export async function inTurn<T>(signal: AbortSignal, work: () => Promise<T>): Promise<T> {
  if (running < AT_ONCE) running += 1;
  else await new Promise<void>((resolve) => { waiting.push(resolve); });

  try {
    signal.throwIfAborted();
    return await work();
  } finally {
    const next = waiting.shift();
    if (next) next();
    else running -= 1;
  }
}
